//! Running commands and verification (spec 04 — `run_command` /
//! `run_verification`).
//!
//! `run_command` returns the raw exit code + (truncated) output; the agent loop
//! truncates further for the window. `run_verification` runs the project's
//! configured test command and returns a structured [`TestReport`] by parsing the
//! output — the spine of the TDD loop (spec 11).

use std::path::Path;
use std::process::Command;
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::parse::parse;
use crate::report::TestReport;

/// Where a command runs: on the host, or inside a per-run ephemeral Docker container.
///
/// Docker mode is the reproducible build sandbox (spec 12): the workspace is mounted
/// into a fresh `--rm` container built from a pinned Python image, so generated code +
/// its tests run against a known toolkit and a known layout — never polluting or
/// depending on the host. The model backends stay on the host; only the *generated
/// app* runs here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Sandbox {
    /// Run directly on the host (the historical default; cmd/sh).
    #[default]
    Host,
    /// Run inside `docker run --rm` against `image`, with the workspace mounted at
    /// `/workspace`. A FRESH ephemeral container per command (clean isolation; the
    /// CLI/headless default). No state persists between commands.
    Docker { image: String },
    /// `docker exec` into an already-running [`SessionContainer`] — the SAME long-lived
    /// per-workspace container the GUI terminal uses, so working-directory changes, env, and
    /// built dependencies persist across the agent's commands, and you can inspect what the
    /// agent did from the terminal. The container must be started by its owner (the GUI)
    /// before the agent runs; this variant only `exec`s.
    Session(SessionContainer),
}

/// A **long-lived** per-workspace sandbox container: started once, then commands
/// `docker exec` into it so working-directory changes, environment, and installed
/// dependencies persist across commands — a real interactive shell, not a fresh
/// container per command (the [`Sandbox::Docker`] verify model).
///
/// It backs the IDE's integrated terminal (and, later, the agent's own command
/// execution): every command runs on the container's Linux userland, never the
/// Windows host, and — being Linux — it cannot even produce a runnable host `.exe`.
///
/// Every method here is **pure** (returns a [`Command`] to spawn, does no I/O), so the
/// docker argument construction is host-testable without Docker installed, matching the
/// rest of this module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionContainer {
    /// The `docker --name` for this workspace's container (stable across restarts of
    /// the app for the same workspace path, so a leftover container is reused/cleaned).
    name: String,
    /// The image to run.
    image: String,
}

impl SessionContainer {
    /// A session container for `workspace` using `image`. The container name is derived
    /// from the workspace path so it's stable (same project → same name) and unique
    /// (different projects don't collide), keeping leftover-container cleanup simple.
    pub fn new(workspace: &Path, image: impl Into<String>) -> Self {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        workspace.hash(&mut h);
        Self {
            name: format!("sc-ws-{:016x}", h.finish()),
            image: image.into(),
        }
    }

    /// The container's docker name (also the handle used by [`Self::stop_command`]).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The image this container runs.
    pub fn image(&self) -> &str {
        &self.image
    }

    /// Build the command that **starts** the detached, long-lived container: it mounts
    /// `workspace` at `/workspace` and idles on `sleep infinity` so it stays alive for
    /// `exec`s until explicitly removed. `--rm` so it self-cleans when force-removed or
    /// the daemon restarts. (Network/cap hardening is a deliberate follow-up — builds
    /// currently need network to fetch dependencies.)
    pub fn start_command(&self, workspace: &Path) -> Command {
        let mount = format!("{}:/workspace", workspace.display());
        let mut c = Command::new("docker");
        c.arg("run")
            .arg("-d")
            .arg("--rm")
            .arg("--name")
            .arg(&self.name)
            .arg("-v")
            .arg(mount)
            .arg("-w")
            .arg("/workspace")
            .arg("--entrypoint")
            .arg("sh")
            .arg(&self.image)
            .arg("-c")
            .arg("sleep infinity");
        c
    }

    /// Build the command that runs `command` **inside** the running container via
    /// `docker exec`, from `/workspace`. `sh -c "<command>"` so shell built-ins, pipes,
    /// and operators work — a real terminal line. This is the streaming entry point the
    /// terminal spawns with piped stdio.
    pub fn exec_command(&self, command: &str) -> Command {
        let mut c = Command::new("docker");
        c.arg("exec")
            .arg("-w")
            .arg("/workspace")
            .arg(&self.name)
            .arg("sh")
            .arg("-c")
            .arg(command);
        c
    }

    /// Build the command that **force-removes** the container (stop + delete). Used on
    /// project switch / app close, and to clear a stale container before a fresh start.
    pub fn stop_command(&self) -> Command {
        let mut c = Command::new("docker");
        c.arg("rm").arg("-f").arg(&self.name);
        c
    }
}

/// The captured result of running a shell command.
#[derive(Debug, Clone)]
pub struct CommandResult {
    pub ok: bool,
    pub code: Option<i32>,
    /// Combined stdout+stderr.
    pub output: String,
}

/// The shell the harness runs host commands through, as `(program, flag)`.
///
/// Public because every caller must make the SAME choice: the eval runner
/// duplicated this logic once and the two drifted, leaving the agent's own
/// `run_command` on `cmd` after the verifier had been fixed.
pub fn host_shell() -> (&'static str, &'static str) {
    if !cfg!(windows) {
        return ("sh", "-c");
    }
    match windows_sh() {
        Some(sh) => (sh, "-c"),
        None => ("cmd", "/C"),
    }
}

/// Whether [`host_shell`] chose a POSIX shell -- `sh` itself or Git for Windows' launcher.
pub fn shell_is_posix() -> bool {
    host_shell().0 != "cmd"
}

/// The POSIX shell to use on Windows: `sh` on PATH, else Git for Windows' own launcher.
///
/// **A GUI does not inherit Git Bash's PATH.** Git for Windows puts only `Git\cmd` on the
/// system PATH, so the desktop app found no `sh` and ran the agent's `run_command` through
/// `cmd`: `grep` was "not recognized", `find` was the Windows one, and a model that searched
/// the code the POSIX way it was taught fell back to `findstr` and `dir /s`. Measured on one
/// phone run: four of its first five calls were spent on that. `Git\bin\sh.exe` (not
/// `usr\bin\sh.exe`) is the launcher that puts `/usr/bin` on PATH, so `grep` and `find`
/// resolve to the POSIX tools inside it.
fn windows_sh() -> Option<&'static str> {
    use std::sync::OnceLock;
    static SH: OnceLock<Option<String>> = OnceLock::new();
    SH.get_or_init(|| {
        if posix_sh_available() {
            return Some("sh".to_string());
        }
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .filter(|dir| dir.join("git.exe").is_file())
            .filter_map(|dir| git_launcher_sh(&dir))
            .find(|sh| sh.is_file())
            .map(|sh| sh.to_string_lossy().into_owned())
    })
    .as_deref()
}

/// `Git\cmd` or `Git\bin` (the dirs `git.exe` lives in) -> `Git\bin\sh.exe`.
fn git_launcher_sh(git_dir: &Path) -> Option<std::path::PathBuf> {
    let name = git_dir.file_name()?.to_string_lossy().to_ascii_lowercase();
    (name == "cmd" || name == "bin")
        .then(|| git_dir.parent().map(|root| root.join("bin").join("sh.exe")))?
}

/// Is a POSIX shell on PATH? Probed once; the answer cannot change mid-process.
pub fn posix_sh_available() -> bool {
    use std::sync::OnceLock;
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        Command::new("sh")
            .arg("-c")
            .arg("exit 0")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

/// Rewrite a workspace path into a form the chosen shell will actually accept.
///
/// **The model should never have to get this right.** It knows the workspace by an
/// absolute host path, and on Windows that path is full of backslashes -- which
/// `sh -c` eats as escape characters: `C:\Users\mail` arrives as `C:Usersmail`, the
/// command fails with "No such file or directory", and a model that now believes it
/// is lost starts INVENTING plausible directories. Measured on one run: six
/// consecutive `cd /c/Users/mail/Projects/...` attempts at a path that never
/// existed. That reads as a hallucinating model; it begins as an escaping bug.
///
/// Converts `C:\Users\mail\ws` to `/c/Users/mail/ws` for a POSIX shell (the MSYS
/// convention Git Bash understands), and leaves the path alone for `cmd` and on
/// POSIX hosts, where it is already correct.
pub fn shell_path(path: &Path) -> String {
    let raw = path.to_string_lossy().into_owned();
    if !shell_is_posix() || !raw.contains('\\') {
        return raw;
    }
    // `C:\a\b` -> `/c/a/b`. Anything without a drive letter just gets its
    // separators flipped, which is what a POSIX shell wants either way.
    let unix = raw.replace('\\', "/");
    let bytes = unix.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && (bytes[0] as char).is_ascii_alphabetic() {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        format!("/{drive}{}", &unix[2..])
    } else {
        unix
    }
}

/// Strip a leading `cd <somewhere> &&` from a model-authored command.
///
/// The harness already runs every command with the workspace as its working
/// directory, so a `cd` is at best redundant and at worst -- see [`shell_path`] --
/// the start of a spiral. Rather than telling the model not to do it and hoping,
/// remove the class of error: drop the `cd`, keep the rest, and let it run where it
/// was always going to run.
///
/// Only strips a `cd` in the FIRST position, and only when followed by `&&` or `;`.
/// A `cd` deeper in a pipeline is deliberate -- `(cd sub && make)` is a real thing a
/// command might want -- and is left alone.
pub fn strip_leading_cd(command: &str) -> &str {
    let t = command.trim_start();
    let rest = match t.strip_prefix("cd ") {
        Some(r) => r,
        None => return command,
    };
    // Find the first `&&` or `;` at the top level; everything before it is the cd.
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i] as char;
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '\'' | '"' => quote = Some(c),
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                ';' if depth == 0 => return rest[i + 1..].trim_start(),
                '&' if depth == 0 && bytes.get(i + 1) == Some(&b'&') => {
                    return rest[i + 2..].trim_start()
                }
                _ => {}
            },
        }
        i += 1;
    }
    // A bare `cd <path>` with nothing after it: there is no command left to run, so
    // keep it as-is and let the shell report whatever it reports. Rewriting it to
    // empty would turn a visible mistake into a silent success.
    command
}

/// Build the OS command that runs `command` in `workspace` under `sandbox`. Pure (no
/// I/O) so the Docker argument construction is host-testable without Docker present.
fn build_command(sandbox: &Sandbox, workspace: &Path, command: &str) -> Command {
    match sandbox {
        Sandbox::Host => {
            // Prefer a POSIX shell, on every platform.
            //
            // Models write POSIX. Measured on the `rust-two-stage` rung, four runs:
            // the FIRST command of every run was POSIX (`ls && cat test.rs
            // 2>/dev/null | head -100`) and every one exited 255 under `cmd` with
            // "The system cannot find the path specified" -- because `2>/dev/null`
            // is not a `cmd` construct. The model then spent its budget probing the
            // shell (`echo $OS`, `ls -la`, `which rustc`, `./t.exe`) instead of the
            // bug, tripped the stall detector three times, and the rung came out
            // 50/50 across runs depending on whether it happened to land the fix
            // before the budget went. The score looked like model flakiness; it was
            // the harness handing it a shell it does not write for.
            //
            // `cmd` also cannot run a local binary at all: it has no `.` on PATH, so
            // both `./t.exe` and bare `t.exe` fail. Every "compile then run the test"
            // command -- the normal shape of verifying your own work -- was broken.
            //
            // This repo already requires a POSIX `sh` on Windows (`scripts/check.ps1`
            // prepends Git's `usr\bin` when it is absent), so preferring it follows
            // the established convention. `cmd` stays as the fallback so a machine
            // without `sh` still runs something.
            let (shell, flag) = host_shell();
            let mut c = Command::new(shell);
            c.arg(flag).arg(command).current_dir(workspace);
            c
        }
        Sandbox::Docker { image } => {
            // Per-run ephemeral container: `docker run --rm -v <ws>:/workspace
            // -w /workspace <image> sh -c "<command>"`. Docker handles the host→
            // container path translation for `-v` (including Windows paths), so we pass
            // the workspace verbatim. `sh -c` runs the verify command as one string.
            let mount = format!("{}:/workspace", workspace.display());
            let mut c = Command::new("docker");
            c.arg("run")
                .arg("--rm")
                .arg("-v")
                .arg(mount)
                .arg("-w")
                .arg("/workspace")
                .arg(image)
                .arg("sh")
                .arg("-c")
                .arg(command);
            c
        }
        Sandbox::Session(container) => {
            // `docker exec` into the already-running per-workspace container — persistent
            // state, shared with the terminal. The workspace is the container's mounted
            // `/workspace` (set at start), so the host `workspace` path isn't used here.
            let _ = workspace;
            container.exec_command(command)
        }
    }
}

/// Run `command` via the system shell inside `workspace` (host). Captures combined
/// stdout/stderr. A spawn failure is returned as a non-ok result with the error
/// as output, never a panic. The historical host-only entry point.
pub fn run_command(workspace: &Path, command: &str) -> CommandResult {
    run_command_in(&Sandbox::Host, workspace, command)
}

/// Run `command` in `workspace` under `sandbox`. Combined stdout/stderr captured; a
/// spawn failure (e.g. Docker not installed) is a non-ok result, never a panic.
pub fn run_command_in(sandbox: &Sandbox, workspace: &Path, command: &str) -> CommandResult {
    run_command_bounded(sandbox, workspace, command, command_timeout())
}

/// [`COMMAND_TIMEOUT`], or a shorter bound a test environment asked for.
///
/// **Four minutes is right for a real build and far too long for a test suite.**
/// The tests that drive the agent loop run two-line shell scripts, so anything
/// past a few seconds is a stall — but a stalled command still held the default,
/// and several of them consumed a 30-minute CI job while looking like a hang.
/// `sc-eval`'s own verify timeout had exactly this problem and is bounded the
/// same way; this is the other half, on the path the agent's shell tool takes.
///
/// Read from `SC_COMMAND_TIMEOUT_SECS`. Unset everywhere but CI, so what a real
/// eval or a real build is allowed is unchanged.
fn command_timeout() -> Duration {
    std::env::var("SC_COMMAND_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .map(Duration::from_secs)
        .unwrap_or(COMMAND_TIMEOUT)
}

/// How long any harness-spawned command may run before it is killed.
///
/// **The code being run was written by a model, so non-termination is a routine
/// outcome, not an exotic one.** Measured: a model wrote a change that compiled
/// and then looped forever; `.output()` blocked, and the eval sat wedged for 34
/// minutes before anyone looked -- the model idle, one `t_two_stage.exe` spinning,
/// and nothing in the logs saying so.
///
/// Generous, because a real build on a cold cache is slow. The point is only to
/// bound something that never finishes.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(240);

/// The most bytes of command output a [`CommandResult`] carries to the model.
///
/// The agent loop already caps LINES, but one line can be a megabyte -- a minified
/// bundle, a JSON dump, a progress bar that never newlines -- and that walks straight
/// past a line cap into the prompt. Bytes bound what lines cannot. The head and the
/// tail are kept (a build's first error and its final summary), the middle is cut, and
/// one marker line says so.
pub const OUTPUT_BYTE_CAP: usize = 16 * 1024;

/// [`run_command_in`] with an explicit deadline. Output is capped at
/// [`OUTPUT_BYTE_CAP`].
///
/// A timeout is a FAILED command, not a crash: the caller gets `ok: false` and an
/// output that says what happened, so the model can read it and try something
/// else. Silently returning success would be far worse than hanging.
pub fn run_command_bounded(
    sandbox: &Sandbox,
    workspace: &Path,
    command: &str,
    timeout: Duration,
) -> CommandResult {
    let mut result = run_raw(sandbox, workspace, command, timeout);
    result.output = cap_output(&result.output);
    result
}

/// [`run_command_in`] WITHOUT the byte cap, for a caller that parses the output
/// rather than showing it: a test parser handed the head and tail of a long suite
/// would miss every failure in the middle and report the survivors as the whole
/// story. Still bounded by [`COMMAND_TIMEOUT`].
pub fn run_command_full(sandbox: &Sandbox, workspace: &Path, command: &str) -> CommandResult {
    // Same bound as `run_command_in`, and for the same reason — this is the path a
    // test parser takes, and a stalled test suite is exactly what it must not wait
    // four minutes for.
    run_raw(sandbox, workspace, command, command_timeout())
}

/// Spawn, drain, and bound `command`; the uncapped output in write order.
fn run_raw(sandbox: &Sandbox, workspace: &Path, command: &str, timeout: Duration) -> CommandResult {
    let mut cmd = build_command(sandbox, workspace, command);

    // ONE pipe for both streams, so the model reads the output in the order it was
    // written. Two pipes gave stdout then stderr, and a compiler's diagnostics landed
    // after the test lines they explained; the model then chased the last thing it
    // saw. Redirecting inside the shell (`2>&1`) would work only on the shell path,
    // and this must hold for Docker too.
    let spawn_failure = |e: std::io::Error| CommandResult {
        ok: false,
        code: None,
        output: format!("failed to spawn {command:?}: {e}"),
    };
    let (mut reader, writer) = match std::io::pipe() {
        Ok(p) => p,
        Err(e) => return spawn_failure(e),
    };
    let err_writer = match writer.try_clone() {
        Ok(w) => w,
        Err(e) => return spawn_failure(e),
    };
    cmd.stdout(Stdio::from(writer))
        .stderr(Stdio::from(err_writer));

    // **Its own process group, so `kill_tree` can actually reach the tree.**
    //
    // `kill_tree` signals the negated pid — a process GROUP id — under a comment
    // claiming it "reaches the children". It did not: `spawn` leaves a child in
    // the parent's group, so the signal named a group that did not exist and
    // every descendant survived. Verified on Linux, where the child's pgid came
    // back equal to the harness's own.
    //
    // On this path that is not merely untidy, it is the hang. The drain thread
    // below reads to EOF, and EOF arrives only when the last writer closes — so
    // one surviving grandchild holding the pipe means `drain.join()` waits
    // forever, *after* the timeout has already fired. A bounded command that
    // never returns is exactly what CI kept showing.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return spawn_failure(e),
    };
    // The parent's ends of the write side live in `cmd`; the reader only sees EOF once
    // every writer is gone, so drop them now that the child holds its own.
    drop(cmd);

    // Drain the pipe on its own thread. A child that fills the pipe buffer blocks on
    // the write, so polling `try_wait` without reading would deadlock on exactly the
    // chatty command most likely to be slow.
    //
    // The result comes back over a channel rather than from `join`, so the caller
    // can stop waiting on a thread it cannot kill. See `join_bounded`.
    let (tx, drain) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::Read::read_to_end(&mut reader, &mut buf);
        let _ = tx.send(buf);
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {}
            Err(_) => break None,
        }
        if Instant::now() >= deadline {
            kill_tree(&mut child);
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };

    // **The drain is joined with a deadline, because `join` has no timeout.**
    //
    // The thread reads to EOF, and EOF needs every writer closed. If one ever
    // survives — a descendant the kill missed, a grandchild holding the
    // inherited handle — this join blocks forever, *after* the timeout has
    // fired and the child is dead. That is a bounded command that never
    // returns, and no amount of shortening the timeout above can help.
    //
    // `process_group(0)` on the spawn is what should make that impossible. This
    // is the belt to that braces: the failure mode is a wedged CI job with no
    // output, which is expensive enough to be worth refusing structurally
    // rather than trusting one platform call to be right everywhere.
    //
    // A detached thread leaks its pipe, which is a few kilobytes on a path that
    // is already giving up on this command — much the better trade against a
    // process that never exits.
    let mut output = String::from_utf8_lossy(&join_bounded(drain, DRAIN_GRACE)).into_owned();

    match status {
        Some(st) => CommandResult {
            ok: st.success(),
            code: st.code(),
            output,
        },
        None => {
            // Say so in the output: the model reads this, and "timed out" is
            // actionable where a silent empty result is not.
            if !output.is_empty() {
                output.push('\n');
            }
            output.push_str(&format!(
                "[harness] command exceeded its {}s limit and was killed",
                timeout.as_secs()
            ));
            CommandResult {
                ok: false,
                code: None,
                output,
            }
        }
    }
}

/// Bound `output` to [`OUTPUT_BYTE_CAP`]: the first half and the last half, on line
/// boundaries where there are any, with one marker line between saying what was cut.
fn cap_output(output: &str) -> String {
    if output.len() <= OUTPUT_BYTE_CAP {
        return output.to_string();
    }
    let half = OUTPUT_BYTE_CAP / 2;
    // Head: up to the last newline inside the first half, else a char boundary.
    let head_end = output[..half].rfind('\n').unwrap_or_else(|| {
        (0..=half)
            .rev()
            .find(|&i| output.is_char_boundary(i))
            .unwrap_or(0)
    });
    // Tail: from the first newline inside the last half, else a char boundary.
    let tail_from = output.len() - half;
    let tail_start = output[tail_from..]
        .find('\n')
        .map(|i| tail_from + i + 1)
        .unwrap_or_else(|| {
            (tail_from..=output.len())
                .find(|&i| output.is_char_boundary(i))
                .unwrap_or(output.len())
        });
    format!(
        "{}\n[harness] output truncated: {} bytes total, {} cut from the middle; the first and \
         last {} KB are shown\n{}",
        &output[..head_end],
        output.len(),
        tail_start - head_end,
        half / 1024,
        &output[tail_start..]
    )
}

/// Kill a timed-out command *and everything it spawned*.
///
/// `Child::kill` reaches only the shell. Its children survive, and because they
/// hold the inherited handles the follow-up `wait()` then blocks on them -- so the
/// naive kill-then-wait pair hangs on exactly the input it exists to handle. A
/// harness command is usually a shell that spawned a compiler that spawned a test
/// binary, so killing the tree is the normal case here, not an edge case.
/// How long to wait for the drain thread after the child is gone.
///
/// Generous against the microseconds a closed pipe actually needs, and tiny
/// against the job it protects. Reached only when a writer outlived the kill,
/// which `process_group(0)` is there to prevent.
const DRAIN_GRACE: Duration = Duration::from_secs(5);

/// Take the drained output, or give up after `grace`.
///
/// **`JoinHandle::join` has no timeout and a thread cannot be killed**, so a
/// reader blocked on a pipe that never sees EOF would wedge the caller
/// permanently — after the command it was reading has already been killed. This
/// waits on a channel instead, and returns what it has when the grace expires.
///
/// Losing the tail of a timed-out command's output is not a real cost: the
/// command has failed, and the caller says so. A harness that never returns is.
fn join_bounded(rx: std::sync::mpsc::Receiver<Vec<u8>>, grace: Duration) -> Vec<u8> {
    rx.recv_timeout(grace).unwrap_or_default()
}

fn kill_tree(child: &mut std::process::Child) {
    let pid = child.id();

    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    #[cfg(unix)]
    {
        // **The syscall, not `/usr/bin/kill`.** Spawning a helper to deliver the
        // signal means `fork`/`exec` while the thing being killed is misbehaving
        // -- typically a busy loop pinning the CPU -- so the kill waits on the
        // spin it exists to end. `libc::kill` cannot block.
        //
        // Negating the pid signals the process GROUP, which reaches the children
        // because `run_raw` asks for a group with `process_group(0)`.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }

    let _ = child.kill();
    let _ = child.wait();
}

/// Run the verification `command` on the host and parse it into a [`TestReport`].
pub fn run_verification(workspace: &Path, command: &str) -> TestReport {
    run_verification_in(&Sandbox::Host, workspace, command)
}

/// Run the verification `command` under `sandbox` and parse it into a [`TestReport`]
/// — the TDD gate, runnable inside the Docker build sandbox.
///
/// Parses the FULL output (the byte cap is for what the model reads, and a parser
/// handed only the head and tail of a long suite would miss the failures in the
/// middle), and fills in [`TestReport::delta`] against the previous run of the same
/// command on this thread.
pub fn run_verification_in(sandbox: &Sandbox, workspace: &Path, command: &str) -> TestReport {
    let result = run_command_full(sandbox, workspace, command);
    let mut report = parse(command, &result.output, result.ok);
    report.delta = crate::delta::note_run(command, &report);
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "sc-verify-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn docker_sandbox_builds_an_ephemeral_run_command() {
        // The Docker arg construction is pure, so we can assert it without Docker.
        let ws = std::path::Path::new("/tmp/ws");
        let sandbox = Sandbox::Docker {
            image: "smart-coder-pyenv".to_string(),
        };
        let cmd = build_command(&sandbox, ws, "pytest -q");
        let prog = cmd.get_program().to_string_lossy().into_owned();
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(prog, "docker");
        assert_eq!(args[0], "run");
        assert!(args.contains(&"--rm".to_string()), "per-run ephemeral");
        assert!(
            args.contains(&"/tmp/ws:/workspace".to_string()),
            "workspace mounted: {args:?}"
        );
        assert!(args.contains(&"-w".to_string()) && args.contains(&"/workspace".to_string()));
        assert!(args.contains(&"smart-coder-pyenv".to_string()), "the image");
        assert_eq!(args.last().unwrap(), "pytest -q", "the verify command");
    }

    #[test]
    fn session_sandbox_execs_into_the_running_container() {
        // The agent's command routes through `docker exec` into the shared session container,
        // NOT a fresh `docker run` — so state persists across commands.
        let container = SessionContainer::new(Path::new("/tmp/ws"), "img");
        let sandbox = Sandbox::Session(container.clone());
        let cmd = build_command(&sandbox, Path::new("/tmp/ws"), "cargo test");
        let prog = cmd.get_program().to_string_lossy().into_owned();
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(prog, "docker");
        assert_eq!(args[0], "exec", "exec into the container, not a fresh run");
        assert!(
            args.contains(&container.name().to_string()),
            "targets our container"
        );
        assert_eq!(args.last().unwrap(), "cargo test");
    }

    #[test]
    fn host_sandbox_uses_the_system_shell() {
        let ws = std::path::Path::new(".");
        let cmd = build_command(&Sandbox::Host, ws, "echo hi");
        let prog = cmd.get_program().to_string_lossy().into_owned();
        assert!(
            prog == "cmd" || prog == "sh" || prog.ends_with("sh.exe"),
            "host uses the shell: {prog}"
        );
    }

    /// Collect a `Command`'s program + args as owned strings, for pure assertions.
    fn parts(cmd: &Command) -> (String, Vec<String>) {
        (
            cmd.get_program().to_string_lossy().into_owned(),
            cmd.get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect(),
        )
    }

    #[test]
    fn session_name_is_stable_per_workspace_and_distinct_across() {
        let a1 = SessionContainer::new(Path::new("/tmp/proj-a"), "img");
        let a2 = SessionContainer::new(Path::new("/tmp/proj-a"), "img");
        let b = SessionContainer::new(Path::new("/tmp/proj-b"), "img");
        assert_eq!(a1.name(), a2.name(), "same workspace → same container name");
        assert_ne!(a1.name(), b.name(), "different workspace → different name");
        assert!(a1.name().starts_with("sc-ws-"), "name: {}", a1.name());
    }

    #[test]
    fn session_start_is_a_detached_long_lived_mount() {
        let sc = SessionContainer::new(Path::new("/tmp/ws"), "smart-coder-pyenv");
        let (prog, args) = parts(&sc.start_command(Path::new("/tmp/ws")));
        assert_eq!(prog, "docker");
        assert_eq!(args[0], "run");
        assert!(args.contains(&"-d".to_string()), "detached: {args:?}");
        assert!(args.contains(&"--name".to_string()));
        assert!(args.contains(&sc.name().to_string()), "named: {args:?}");
        assert!(
            args.contains(&"/tmp/ws:/workspace".to_string()),
            "workspace mounted: {args:?}"
        );
        assert!(args.contains(&"smart-coder-pyenv".to_string()), "the image");
        // Idles alive so exec's can attach.
        assert!(
            args.contains(&"sleep infinity".to_string()),
            "kept alive: {args:?}"
        );
    }

    #[test]
    fn session_exec_targets_the_container_via_shell() {
        let sc = SessionContainer::new(Path::new("/tmp/ws"), "img");
        let (prog, args) = parts(&sc.exec_command("ls -la | wc -l"));
        assert_eq!(prog, "docker");
        assert_eq!(args[0], "exec");
        assert!(args.contains(&sc.name().to_string()), "into our container");
        assert!(args.contains(&"-w".to_string()) && args.contains(&"/workspace".to_string()));
        // The whole line is one shell argument, so pipes/operators survive.
        assert_eq!(args.last().unwrap(), "ls -la | wc -l");
        let sh = args.iter().position(|a| a == "sh").unwrap();
        assert_eq!(args[sh + 1], "-c", "runs via sh -c");
    }

    #[test]
    fn session_stop_force_removes_by_name() {
        let sc = SessionContainer::new(Path::new("/tmp/ws"), "img");
        let (prog, args) = parts(&sc.stop_command());
        assert_eq!(prog, "docker");
        assert_eq!(args, vec!["rm", "-f", sc.name()]);
    }

    #[test]
    fn run_command_captures_exit_and_output() {
        let ws = temp_dir("cmd");
        // `exit 3` is portable across sh and cmd.
        let r = run_command(&ws, "exit 3");
        assert!(!r.ok);
        assert_eq!(r.code, Some(3));
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn run_command_reports_success() {
        let ws = temp_dir("cmd-ok");
        let r = run_command(&ws, "exit 0");
        assert!(r.ok);
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn run_verification_generic_pass_fail() {
        let ws = temp_dir("verify");
        // A non-framework command -> generic report keyed off exit code.
        let red = run_verification(&ws, "exit 1");
        assert!(red.generic);
        assert!(!red.all_green());

        let green = run_verification(&ws, "exit 0");
        assert!(green.all_green());
        let _ = std::fs::remove_dir_all(&ws);
    }

    /// **The shell the agent gets must understand what models write.**
    ///
    /// Models write POSIX. On the `rust-two-stage` rung the FIRST command of every
    /// run was `ls && cat test.rs 2>/dev/null | head -100`, and under `cmd` every
    /// one exited 255 -- `2>/dev/null` is not a `cmd` construct. The model then
    /// spent its budget probing the shell instead of the bug and the rung scored
    /// 50/50 across runs, which read as model flakiness.
    ///
    /// This is the third time this bug has been fixed. It came back because the
    /// choice was duplicated; `host_shell` is now the only place it is made.
    #[test]
    fn the_host_shell_runs_posix_redirection() {
        let ws = std::env::temp_dir().join(format!("sc-verify-posix-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();

        // The exact shape that was failing: a redirection `cmd` cannot parse.
        let r = run_command(&ws, "echo hello 2>/dev/null");
        assert!(r.ok, "POSIX redirection must run, got {:?}", r);
        assert!(r.output.contains("hello"), "got {:?}", r.output);

        let _ = std::fs::remove_dir_all(&ws);
    }

    /// A local binary must be runnable by the path a model writes.
    ///
    /// `cmd` has no `.` on PATH, so BOTH `./t.exe` and bare `t.exe` fail there --
    /// which broke every "compile, then run the test binary" command, the normal
    /// shape of an agent verifying its own work.
    #[test]
    fn the_host_shell_can_run_a_local_script_by_relative_path() {
        let ws = std::env::temp_dir().join(format!("sc-verify-relpath-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("hi.sh"), "#!/bin/sh\necho ran\n").unwrap();

        let r = run_command(&ws, "sh ./hi.sh");
        assert!(r.ok, "a relative-path invocation must work, got {:?}", r);
        assert!(r.output.contains("ran"), "got {:?}", r.output);

        let _ = std::fs::remove_dir_all(&ws);
    }

    /// Both callers must make the same choice, or they drift -- which is exactly
    /// how the agent's `run_command` stayed on `cmd` after the verifier was fixed.
    #[test]
    fn git_on_path_leads_to_its_launcher_sh() {
        let root = Path::new("C:\\Program Files\\Git");
        let want = Some(root.join("bin").join("sh.exe"));
        assert_eq!(git_launcher_sh(&root.join("cmd")), want);
        assert_eq!(git_launcher_sh(&root.join("bin")), want);
        assert_eq!(git_launcher_sh(&root.join("mingw64")), None);
    }

    /// The agent searches code with `grep`; under `cmd` it is "not recognized".
    #[test]
    fn the_host_shell_has_grep_when_it_is_posix() {
        let git_sh_on_path = std::env::var_os("PATH").is_some_and(|p| {
            std::env::split_paths(&p)
                .filter(|d| d.join("git.exe").is_file())
                .any(|d| git_launcher_sh(&d).is_some_and(|sh| sh.is_file()))
        });
        if cfg!(windows) && git_sh_on_path {
            assert!(
                shell_is_posix(),
                "Git for Windows is installed, yet the shell is cmd"
            );
        }
        if !shell_is_posix() {
            return;
        }
        let r = run_command(Path::new("."), "echo needle | grep -c needle");
        assert_eq!(r.output.trim(), "1", "grep ran: {}", r.output);
    }

    #[test]
    fn host_shell_is_the_single_source_of_truth() {
        let (shell, flag) = host_shell();
        assert!(
            (shell_is_posix() && flag == "-c") || (shell == "cmd" && flag == "/C"),
            "unexpected shell pair: {shell} {flag}"
        );
        // On a machine with a POSIX sh -- which this repo requires on Windows too --
        // it must be the one chosen.
        if posix_sh_available() {
            assert_eq!(
                shell, "sh",
                "a POSIX shell is present and must be preferred"
            );
        }
    }

    /// A model-authored `cd` into the workspace must not reach the shell.
    ///
    /// The command already runs there. On Windows the absolute path it names is full
    /// of backslashes that `sh -c` eats as escapes, so the cd fails with "No such
    /// file or directory" and the model -- now believing it is lost -- starts
    /// inventing directories. Six consecutive invented paths in one measured run.
    #[test]
    fn a_leading_cd_is_stripped_so_the_command_runs_where_it_already_is() {
        let win = "cd C:\\ws\\sub && cargo test";
        assert_eq!(strip_leading_cd(win), "cargo test");

        assert_eq!(strip_leading_cd("cd /tmp/whatever && ls -la"), "ls -la");
        // `;` separates too.
        assert_eq!(strip_leading_cd("cd /tmp; echo hi"), "echo hi");
        // Leading whitespace is not a hiding place.
        assert_eq!(strip_leading_cd("   cd /tmp && pwd"), "pwd");
    }

    /// Only a LEADING cd is removed. A cd inside a subshell is deliberate.
    #[test]
    fn a_deliberate_cd_inside_the_command_is_left_alone() {
        // Building in a subdirectory is a real thing a command may want to do.
        let sub = "(cd vendor && make) && cargo test";
        assert_eq!(strip_leading_cd(sub), sub);

        // Not a cd at all.
        assert_eq!(strip_leading_cd("cargo test"), "cargo test");
        // `cdr` is not `cd`.
        assert_eq!(strip_leading_cd("cdr foo && bar"), "cdr foo && bar");
        // A bare cd with nothing after it is left as-is: rewriting it to empty would
        // turn a visible mistake into a silent success.
        assert_eq!(strip_leading_cd("cd /tmp"), "cd /tmp");
    }

    /// A workspace path handed to a POSIX shell must survive it.
    ///
    /// This is the deterministic half: the harness converts the path, so the model
    /// never has to know which shell it got or how to escape for it.
    #[test]
    fn a_windows_path_is_converted_for_a_posix_shell() {
        let converted = shell_path(Path::new("C:\\Users\\mail\\ws"));
        if shell_is_posix() {
            assert_eq!(converted, "/c/Users/mail/ws");
            assert!(
                !converted.contains('\\'),
                "no backslash may survive: {converted}"
            );
        } else {
            // Under `cmd` the native form is already correct.
            assert!(converted.contains('\\'), "cmd keeps the native form");
        }
    }

    /// A path that is already POSIX is returned untouched, on any host.
    #[test]
    fn a_posix_path_is_left_alone() {
        assert_eq!(shell_path(Path::new("/tmp/ws")), "/tmp/ws");
    }

    /// **A command that never ends must not hang the harness.**
    ///
    /// The code a harness runs was written by a model, so non-termination is a
    /// routine outcome. Measured before this existed: a model wrote a change that
    /// compiled and then looped forever, `.output()` blocked, and an eval sat
    /// wedged for 34 minutes -- the model idle, one test binary spinning, and
    /// nothing anywhere saying so.
    #[test]
    fn a_command_that_never_ends_is_killed_and_reported() {
        let ws = std::env::temp_dir().join(format!("sc-verify-forever-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();

        let forever = if cfg!(windows) {
            "ping -t 127.0.0.1"
        } else {
            "while :; do :; done"
        };

        let start = Instant::now();
        let r = run_command_bounded(&Sandbox::Host, &ws, forever, Duration::from_millis(400));
        let elapsed = start.elapsed();

        assert!(!r.ok, "a killed command has not succeeded");
        assert!(
            elapsed < Duration::from_secs(20),
            "must be killed at the deadline, took {elapsed:?}"
        );
        // The model reads this output; "timed out" is actionable, silence is not.
        assert!(
            r.output.contains("exceeded its"),
            "must say what happened, got: {:?}",
            r.output
        );

        let _ = std::fs::remove_dir_all(&ws);
    }

    /// **A timed-out command whose GRANDCHILD holds the pipe must still return.**
    ///
    /// This is the case the test above cannot see, and the one that wedged CI for
    /// four runs. The chain:
    ///
    /// 1. the deadline fires and `kill_tree` runs;
    /// 2. its group kill reached nothing, because `spawn` left the child in the
    ///    parent's group — so a grandchild survived;
    /// 3. the survivor still holds the write end of the output pipe, so the drain
    ///    thread never sees EOF;
    /// 4. `join` has no timeout, so the harness blocked **after** the timeout had
    ///    already fired and the child was dead.
    ///
    /// A bounded command that never returns. `process_group(0)` fixes (2), and
    /// `join_bounded` makes (4) impossible even if a writer somehow survives —
    /// which is why this asserts the wall clock rather than the exit code.
    ///
    /// Unix only: the Windows path kills by handle with `taskkill /T` and never
    /// depended on the process group.
    #[cfg(unix)]
    #[test]
    fn a_timed_out_command_returns_even_when_a_grandchild_holds_the_pipe() {
        let ws = std::env::temp_dir().join(format!("sc-verify-gc-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();

        // The shell backgrounds a child that outlives it and inherits the pipe,
        // then waits. Killing only the shell leaves the grandchild holding the
        // write end open.
        let cmd = "sh -c 'while :; do sleep 1; done' & wait";

        let start = Instant::now();
        let r = run_command_bounded(&Sandbox::Host, &ws, cmd, Duration::from_millis(400));
        let elapsed = start.elapsed();

        assert!(!r.ok, "a killed command has not succeeded");
        assert!(
            elapsed < Duration::from_secs(20),
            "the harness blocked on a pipe no one will close: took {elapsed:?}"
        );

        let _ = std::fs::remove_dir_all(&ws);
    }
    /// The deadline must not cost output. A command that finishes normally keeps
    /// its stdout, which the threaded pipe drain is there to guarantee.
    #[test]
    fn a_normal_command_still_returns_its_output() {
        let ws = std::env::temp_dir().join(format!("sc-verify-normal-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();

        let r = run_command_bounded(&Sandbox::Host, &ws, "echo hello", Duration::from_secs(30));
        assert!(r.ok, "got {r:?}");
        assert!(r.output.contains("hello"), "got {:?}", r.output);
        assert_eq!(r.code, Some(0));

        let _ = std::fs::remove_dir_all(&ws);
    }

    /// A chatty command must not deadlock on a full pipe buffer.
    ///
    /// Polling `try_wait` while nothing reads the pipes would hang the moment the
    /// child fills one -- and the chattiest commands are exactly the slow builds
    /// this timeout exists for.
    #[test]
    fn a_command_with_a_lot_of_output_does_not_deadlock() {
        let ws = std::env::temp_dir().join(format!("sc-verify-chatty-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();

        // Well past a typical 64KB pipe buffer. Branch on the shell we ACTUALLY
        // get, not on the platform: `host_shell` prefers `sh` wherever one exists,
        // including on Windows, so a `cfg!(windows)` branch here would hand cmd
        // syntax to sh and silently measure nothing.
        let cmd = if host_shell().0 == "cmd" {
            "for /L %i in (1,1,4000) do @echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        } else {
            "i=0; while [ $i -lt 4000 ]; do echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; i=$((i+1)); done"
        };

        let start = Instant::now();
        let r = run_command_bounded(&Sandbox::Host, &ws, cmd, Duration::from_secs(60));
        assert!(
            start.elapsed() < Duration::from_secs(55),
            "should finish well inside the deadline, not be killed by it"
        );
        // Everything was drained (the marker reports the true total) and then capped
        // for the model.
        assert!(
            r.output.contains("[harness] output truncated: 1"),
            "the marker names the total, got: {}",
            &r.output[r.output.len().saturating_sub(300)..]
        );
        assert!(
            r.output.len() < OUTPUT_BYTE_CAP + 256,
            "capped near {OUTPUT_BYTE_CAP}, got {} bytes",
            r.output.len()
        );
        // The uncapped runner keeps it all, which is what a parser needs.
        let full = run_command_full(&Sandbox::Host, &ws, cmd);
        assert!(
            full.output.len() > 64_000,
            "got {} bytes",
            full.output.len()
        );

        let _ = std::fs::remove_dir_all(&ws);
    }

    /// **stderr lands where it was written, not after everything else.**
    ///
    /// Two pipes gave stdout then stderr, so a compiler's diagnostics arrived after
    /// the test lines they explained and the model chased the last thing it saw.
    #[test]
    fn stderr_is_interleaved_with_stdout_in_write_order() {
        let ws = std::env::temp_dir().join(format!("sc-verify-order-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();

        let cmd = if host_shell().0 == "cmd" {
            "echo one& echo two 1>&2& echo three"
        } else {
            "echo one; echo two 1>&2; echo three"
        };
        let r = run_command(&ws, cmd);
        let one = r.output.find("one").expect("stdout line");
        let two = r.output.find("two").expect("stderr line");
        let three = r.output.find("three").expect("second stdout line");
        assert!(one < two && two < three, "out of order: {:?}", r.output);

        let _ = std::fs::remove_dir_all(&ws);
    }

    /// The cap keeps the head and the tail, cuts on line boundaries, and says so once.
    #[test]
    fn cap_output_keeps_head_and_tail_with_one_marker() {
        let line = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde\n"; // 64 B
        let big: String = (0..1000).map(|i| format!("{i:04}{}", &line[4..])).collect(); // 64 KB
        let capped = cap_output(&big);
        assert!(
            capped.len() <= OUTPUT_BYTE_CAP + 200,
            "got {}",
            capped.len()
        );
        assert!(capped.starts_with("0000"), "head kept: {}", &capped[..80]);
        assert!(
            capped.ends_with(&format!("0999{}", &line[4..])),
            "tail kept"
        );
        assert_eq!(capped.matches("[harness] output truncated").count(), 1);
        assert!(capped.contains("64000 bytes total"), "{capped}");
        // Whole lines either side of the marker.
        let marker_at = capped.find("[harness]").unwrap();
        assert_eq!(&capped[marker_at - 1..marker_at], "\n");
        // Small output is untouched.
        assert_eq!(cap_output("hi\n"), "hi\n");
    }

    /// **A second run of the same command reports what changed.**
    ///
    /// A small model reads each verification on its own; "2 failed" after "2 failed"
    /// looks like no news even when it fixed one and broke another. The delta names it.
    #[test]
    fn run_verification_reports_the_delta_against_the_previous_run() {
        let ws = temp_dir("verify-delta");
        // A generic failing command: the signature is the placeholder, so a repeat is
        // "same".
        let cmd = "echo boom 1>&2; exit 1";
        let first = run_verification(&ws, cmd);
        assert_eq!(first.delta, None, "nothing to compare on the first run");
        let second = run_verification(&ws, cmd);
        assert_eq!(second.delta.as_deref(), Some("same 1 failure as last run"));
        // The delta prefixes the red status line, which still says "failed".
        let obs = second.observation();
        let first_line = obs.lines().next().unwrap();
        assert!(
            first_line.starts_with("same 1 failure as last run -- run_verification:"),
            "{obs}"
        );
        assert!(first_line.contains("failed"), "{obs}");
        let _ = std::fs::remove_dir_all(&ws);
    }
}

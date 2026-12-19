//! Child-process spawning that never flashes a console window.
//!
//! On Windows, spawning a console subprocess (git, cargo, …) from a GUI app pops a
//! transient `conhost` window for each call. `sc-win` shells out to `git` many
//! times per refresh (see [`crate::gitdiff`]), which otherwise flickers hundreds of
//! black terminals. Every spawn in this crate goes through [`command`] /
//! [`git`], which set `CREATE_NO_WINDOW` on Windows and are a plain
//! `Command::new` everywhere else.

use std::ffi::OsStr;
use std::process::Command;

/// `CreationFlags` bit that suppresses the console window (winbase.h).
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A [`Command`] for `program` that won't spawn a visible console window.
pub fn command<S: AsRef<OsStr>>(program: S) -> Command {
    // `mut` is used only on the Windows branch below; on other targets `c` is
    // returned untouched, so the binding is intentionally-mutable there.
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// Shorthand for the most common case: a windowless `git` invocation.
pub fn git() -> Command {
    command("git")
}

/// Kill a process **and everything it spawned**.
///
/// `Child::kill` terminates only the process you hold a handle to. That is the wrong tool for
/// anything that shells out: `samply record -- cargo run` is three processes deep, and killing
/// the middle one leaves the profiled binary running with nobody watching it. Windows has no
/// process-group signal, so the tree walk is `taskkill /T`; elsewhere the negative pid signals
/// the process group.
///
/// **The child must have been spawned through [`own_process_group`].** A group signal names
/// a group, and `spawn` leaves the child in the parent's group, so without it the signal
/// reaches no one and the whole tree survives.
///
/// **The syscall, not `/usr/bin/kill`.** procps-ng 4.0.4 (Ubuntu 24.04) parses
/// `kill -TERM -<pid>` as `kill(-1, SIGTERM)` -- every process the user owns, the editor and
/// the login session included. Verified with strace. (`kill -s TERM -- -<pid>` parses
/// correctly, but the syscall cannot be misparsed at all.)
///
/// Best-effort and non-blocking: the child is already being waited on by its caller, and the
/// resulting stream close delivers the normal exit path.
pub fn kill_tree(pid: u32) {
    #[cfg(windows)]
    {
        let _ = command("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    #[cfg(unix)]
    {
        // pid 0 or 1 would negate to "my own group" or "everyone"; a real child is neither.
        let Ok(pid) = i32::try_from(pid) else { return };
        if pid > 1 {
            // SAFETY: `kill` has no memory-safety preconditions.
            unsafe {
                libc::kill(-pid, libc::SIGTERM);
            }
        }
    }
}

/// Put the child about to be spawned in a process group of its own, led by itself, so
/// [`kill_tree`] can reach everything it spawns. A no-op on Windows, where `taskkill /T`
/// walks the tree instead.
pub fn own_process_group(cmd: &mut Command) -> &mut Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

/// Open a local file in the user's default application (the browser, for HTML).
///
/// Windows has no `xdg-open`; the shell verb lives in `explorer.exe`, which takes
/// the path directly and hands it to the registered handler. Deliberately NOT
/// `cmd /C start`, which would treat a path containing `&` as a command
/// separator — a real hazard for a path the user chose.
///
/// Best-effort: a failure to launch a viewer is not a reason to fail the work
/// that produced the file, so this reports the error and the caller carries on.
pub fn open_path(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        // `explorer.exe` returns a non-zero exit code even on success, so spawn
        // and detach rather than checking status.
        Command::new("explorer").arg(path).spawn()?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        command("xdg-open").arg(path).spawn()?;
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    /// Gone, or a zombie nobody has reaped yet: either way, no longer running.
    fn is_running(pid: u32) -> bool {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            // The state follows the parenthesised command name.
            Ok(stat) => !stat
                .rsplit_once(") ")
                .is_some_and(|(_, rest)| rest.starts_with('Z')),
            Err(_) => false,
        }
    }

    /// `kill_tree` reaches a grandchild, and the caller (this test) survives it.
    ///
    /// Both halves are the regression: before `own_process_group`, the group signal named
    /// a group that did not exist and the grandchild survived; before the syscall,
    /// `/usr/bin/kill -TERM -<pid>` was parsed by procps-ng 4.0.4 as kill(-1, SIGTERM)
    /// and the test binary died with everything else the user owned.
    #[test]
    fn kill_tree_reaches_the_grandchild_and_nothing_else() {
        let mut cmd = command("sh");
        cmd.args(["-c", "sleep 30 & echo $!; wait"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        own_process_group(&mut cmd);
        let mut child = cmd.spawn().expect("spawn sh");

        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let grandchild: u32 = line.trim().parse().expect("grandchild pid");
        assert!(is_running(grandchild));

        kill_tree(child.id());
        let _ = child.wait();

        let deadline = Instant::now() + Duration::from_secs(5);
        while is_running(grandchild) {
            assert!(
                Instant::now() < deadline,
                "the grandchild (pid {grandchild}) survived kill_tree"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn kill_tree_refuses_the_pids_that_mean_everyone() {
        // kill(-1) is every process the user owns and kill(-0) is our own group. Reaching
        // the end of this test is the assertion.
        kill_tree(0);
        kill_tree(1);
    }
}

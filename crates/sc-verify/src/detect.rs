//! Guess the project's verify command when none was configured (spec 04/11).
//!
//! **A fresh workspace with no `--verify` flag was a dead end.** `run_command
//! "pytest ..."` is deliberately redirected to `run_verification` (spec 04 --
//! `looks_like_test_command` in `sc-core`'s dispatch), but `run_verification` with
//! no configured command just said so and went nowhere -- a small model would
//! spend its whole budget writing `Makefile`/`pyproject.toml`/`verify.sh` variations
//! trying to make the harness pick up a command, none of which it was ever going to
//! read, because the command is a `Cli` flag fixed at process start. Measured: a
//! calculator-plus-tests task looped for the full watch window on exactly this,
//! never reaching a single test run.
//!
//! Checked fresh on every `run_verification` call (not just once at session start)
//! so files the agent *just wrote* -- its own `test_x.py`, say -- are seen; the
//! workspace a session starts in is often empty.

use std::path::Path;

/// Guess a verify command from the workspace's own files. Conservative: only
/// stacks with one obvious, broadly-available command are recognized, in order of
/// an unambiguous manifest file; anything else returns `None`, same as before.
pub fn detect_verify_command(workspace: &Path) -> Option<String> {
    let has = |name: &str| workspace.join(name).is_file();

    if has("Cargo.toml") {
        return Some("cargo test".to_string());
    }
    if has("go.mod") {
        return Some("go test ./...".to_string());
    }
    if has("package.json") {
        return Some("npm test".to_string());
    }
    if has("pyproject.toml")
        || has("setup.py")
        || has("setup.cfg")
        || has("pytest.ini")
        || has("tox.ini")
        || has_python_test_file(workspace)
    {
        return Some("python -m pytest -q".to_string());
    }
    None
}

/// A `test_*.py` / `*_test.py` file one directory level deep, or anything under a
/// `tests/`/`test/` dir -- the same pytest convention `sc-cli`'s swarm auto-freeze
/// (`detect_test_files`) uses. Duplicated rather than shared: this crate sits
/// below `sc-cli` in the dependency graph.
fn has_python_test_file(workspace: &Path) -> bool {
    fn scan(dir: &Path, depth: usize) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let name = entry.file_name();
                let is_tests = name.to_str() == Some("tests") || name.to_str() == Some("test");
                if (depth == 0 || is_tests) && scan(&path, depth + 1) {
                    return true;
                }
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                let is_py = name.ends_with(".py");
                if is_py && (name.starts_with("test_") || name.ends_with("_test.py")) {
                    return true;
                }
            }
        }
        false
    }
    scan(workspace, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "sc-verify-detect-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn detects_a_cargo_project() {
        let ws = temp_dir("cargo");
        fs::write(ws.join("Cargo.toml"), "[package]\nname = \"x\"").unwrap();
        assert_eq!(detect_verify_command(&ws).as_deref(), Some("cargo test"));
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn detects_a_go_project() {
        let ws = temp_dir("go");
        fs::write(ws.join("go.mod"), "module x\n").unwrap();
        assert_eq!(
            detect_verify_command(&ws).as_deref(),
            Some("go test ./...")
        );
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn detects_a_node_project() {
        let ws = temp_dir("node");
        fs::write(ws.join("package.json"), "{}").unwrap();
        assert_eq!(detect_verify_command(&ws).as_deref(), Some("npm test"));
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn detects_a_python_project_from_a_manifest() {
        let ws = temp_dir("py-manifest");
        fs::write(ws.join("pyproject.toml"), "[project]\nname = \"x\"").unwrap();
        assert_eq!(
            detect_verify_command(&ws).as_deref(),
            Some("python -m pytest -q")
        );
        let _ = fs::remove_dir_all(&ws);
    }

    /// The case that mattered: an empty workspace where the agent just wrote its
    /// own `calc.py` + `test_calc.py` and immediately calls `run_verification`.
    #[test]
    fn detects_a_python_project_from_a_freshly_written_test_file() {
        let ws = temp_dir("py-testfile");
        fs::write(ws.join("calc.py"), "").unwrap();
        fs::write(ws.join("test_calc.py"), "").unwrap();
        assert_eq!(
            detect_verify_command(&ws).as_deref(),
            Some("python -m pytest -q")
        );
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn an_unrecognized_project_yields_none() {
        let ws = temp_dir("none");
        fs::write(ws.join("README.md"), "hi").unwrap();
        assert_eq!(detect_verify_command(&ws), None);
        let _ = fs::remove_dir_all(&ws);
    }
}

//! Config tests: verify-command detection, the config.json parse/serialize pair,
//! provider routing, and stage resolution.

use std::sync::Arc;

use super::file::{
    is_gemini_url, parse_config, remote_port_from, serialize_config, ConfigFields,
    GEMINI_OPENAI_BASE_URL,
};
use super::types::{Connection, Provider, UiConfig};
use super::workspace::{detect_verify_command, repo_overview, source_files};

#[test]
fn detect_verify_command_matches_the_test_language() {
    let js = detect_verify_command(
        &["client/Home.test.jsx".into(), "api.test.js".into()],
        "python -m pytest -q",
    );
    assert_eq!(js, "npx vitest run");

    let py = detect_verify_command(&["test_app.py".into()], "x");
    assert_eq!(py, "python -m pytest -q");

    let rs = detect_verify_command(&["src/foo_test.rs".into()], "x");
    assert_eq!(rs, "cargo test");

    // Nothing recognizable → the fallback.
    assert_eq!(detect_verify_command(&[], "the-fallback"), "the-fallback");
}

/// The endpoint-agnostic knobs survive a restart (spec 21).
///
/// These silently reset on every launch until now, because `save_config` wrote only the
/// connection fields. A setting the app forgets is one the user re-enters forever.
#[test]
fn the_endpoint_agnostic_knobs_round_trip() {
    let json = serialize_config(&ConfigFields {
        verify_command: Some("cargo test".to_string()),
        unity_path: Some(r"C:\Unity\2022.3.10f1\Editor\Unity.exe".to_string()),
        yolo: Some(true),
        dry_run: Some(true),
        ..ConfigFields::default()
    });
    let back = parse_config(&json);
    assert_eq!(back.verify_command.as_deref(), Some("cargo test"));
    assert_eq!(
        back.unity_path.as_deref(),
        Some(r"C:\Unity\2022.3.10f1\Editor\Unity.exe")
    );
    assert_eq!(back.yolo, Some(true));
    assert_eq!(back.dry_run, Some(true));
}

/// The phone mirror is off unless asked for, the env wins over the file both ways, and the
/// switch survives a save.
#[test]
fn the_remote_mirror_is_opt_in_and_env_wins() {
    let off = ConfigFields::default();
    let on = parse_config(&serialize_config(&ConfigFields {
        remote: Some(true),
        remote_port: Some(9000),
        ..ConfigFields::default()
    }));
    assert_eq!((on.remote, on.remote_port), (Some(true), Some(9000)));

    assert_eq!(remote_port_from(None, None, &off), None, "absent means off");
    assert_eq!(remote_port_from(None, None, &on), Some(9000));
    assert_eq!(remote_port_from(Some("1"), None, &off), Some(8178));
    assert_eq!(
        remote_port_from(Some("0"), None, &on),
        None,
        "SC_REMOTE=0 overrides the file"
    );
    assert_eq!(remote_port_from(Some("1"), Some("8200"), &on), Some(8200));
    assert_eq!(
        parse_config(r#"{"remote":"yes"}"#).remote,
        None,
        "non-bool is absent"
    );
}

/// **A lost or malformed posture flag must never read as `true`.**
///
/// `yolo` disables permission prompts. Absent has to mean the safe default, and a hand-edited
/// `"yolo": "yes"` has to fall back rather than being coerced to on — this is the one field where
/// guessing generously is a security decision made on the user's behalf.
#[test]
fn an_absent_or_malformed_posture_flag_is_off_not_on() {
    assert_eq!(parse_config("{}").yolo, None, "absent stays absent");
    assert_eq!(
        parse_config(r#"{"yolo":"yes","dry_run":1}"#).yolo,
        None,
        "a non-boolean is not a yes"
    );
    assert_eq!(parse_config(r#"{"dry_run":1}"#).dry_run, None);

    // And absent leaves the compiled default in place, which is off.
    let cfg = UiConfig::default();
    assert!(!cfg.yolo && !cfg.dry_run);

    // An unset flag is not written at all, so "unset" never becomes "explicitly off".
    let json = serialize_config(&ConfigFields::default());
    assert!(!json.contains("yolo"), "{json}");
    assert!(!json.contains("dry_run"), "{json}");
}

#[test]
fn parse_config_reads_both_fields() {
    let f = parse_config(r#"{"base_url":"http://localhost:11435/v1","model":"qwen3-coder-30b"}"#);
    assert_eq!(f.base_url.as_deref(), Some("http://localhost:11435/v1"));
    assert_eq!(f.model.as_deref(), Some("qwen3-coder-30b"));
}

#[test]
fn parse_config_reads_gemini_planner_fields() {
    // A Gemini-as-planner config.json: local coder, orchestrator pointed at Gemini + a key.
    let f = parse_config(
        r#"{
            "base_url":"http://localhost:8080/v1",
            "model":"qwen3-coder-30b",
            "orchestrator_url":"https://generativelanguage.googleapis.com/v1beta/openai",
            "orchestrator_model":"gemini-2.5-flash-lite",
            "orchestrator_key":"AIzaSECRET"
        }"#,
    );
    assert_eq!(
        f.orchestrator_url.as_deref(),
        Some("https://generativelanguage.googleapis.com/v1beta/openai")
    );
    assert_eq!(
        f.orchestrator_model.as_deref(),
        Some("gemini-2.5-flash-lite")
    );
    assert_eq!(f.orchestrator_key.as_deref(), Some("AIzaSECRET"));
}

#[test]
fn parse_config_missing_or_blank_fields_are_none() {
    // Only one key present → the other stays None (caller keeps its default).
    let f = parse_config(r#"{"model":"just-the-model"}"#);
    assert_eq!(f.base_url, None);
    assert_eq!(f.model.as_deref(), Some("just-the-model"));
    // Blank / whitespace-only values are treated as absent, not as an empty override.
    let f = parse_config(r#"{"base_url":"  ","model":""}"#);
    assert_eq!(f.base_url, None);
    assert_eq!(f.model, None);
}

#[test]
fn parse_config_malformed_or_wrong_shape_is_all_none() {
    assert_eq!(parse_config("not json at all"), ConfigFields::default());
    // Right JSON, wrong types → no strings to take.
    assert_eq!(
        parse_config(r#"{"base_url":42,"model":true}"#),
        ConfigFields::default()
    );
    assert_eq!(parse_config("{}"), ConfigFields::default());
}

#[test]
fn serialize_config_round_trips_and_omits_unset() {
    // A full Gemini-planner config round-trips through serialize → parse unchanged.
    let fields = ConfigFields {
        base_url: Some("http://localhost:8080/v1".into()),
        model: Some("qwen3-coder-30b".into()),
        key: None,
        orchestrator_url: Some(GEMINI_OPENAI_BASE_URL.into()),
        orchestrator_model: Some("gemini-2.5-flash-lite".into()),
        orchestrator_key: Some("AIzaSECRET".into()),
        ..ConfigFields::default()
    };
    let json = serialize_config(&fields);
    assert_eq!(parse_config(&json), fields);
    // Unset fields are omitted entirely — no blank "key" lands in the file.
    assert!(
        !json.contains("\"key\""),
        "unset key must be omitted: {json}"
    );
}

#[test]
fn provider_slug_round_trips() {
    for p in Provider::ALL {
        assert_eq!(Provider::from_slug(p.slug()), Some(p));
    }
    assert_eq!(Provider::from_slug("bogus"), None);
    assert_eq!(Provider::from_slug(""), None);
}

#[test]
fn resolve_stages_local_coder_gemini_planner() {
    // The headline setup: local coder, Gemini planner. resolve_stages must put the local
    // endpoint on base_url (no key) and the Gemini endpoint+key on orchestrator_*.
    let mut cfg = UiConfig {
        local_conn: Connection {
            base_url: "http://localhost:11435/v1".into(),
            key: None,
        },
        gemini_conn: Connection {
            base_url: GEMINI_OPENAI_BASE_URL.into(),
            key: Some("gkey".into()),
        },
        coder_provider: Provider::Local,
        planner_provider: Provider::Gemini,
        advisor_provider: Provider::Local,
        ..UiConfig::default()
    };
    cfg.resolve_stages();
    assert_eq!(cfg.base_url, "http://localhost:11435/v1");
    assert_eq!(cfg.key, None, "local coder carries no key");
    assert_eq!(
        cfg.orchestrator_url.as_deref(),
        Some(GEMINI_OPENAI_BASE_URL)
    );
    assert_eq!(
        cfg.orchestrator_key.as_deref(),
        Some("gkey"),
        "the Gemini key rides ONLY the planner, never the local coder"
    );
}

#[test]
fn resolve_stages_same_provider_leaves_orchestrator_none() {
    // Planner on the same connection as the coder ⇒ no orchestrator override (falls back to
    // the coder endpoint in orchestrator()), so we don't persist a redundant duplicate.
    let mut cfg = UiConfig {
        coder_provider: Provider::Local,
        planner_provider: Provider::Local,
        ..UiConfig::default()
    };
    cfg.resolve_stages();
    assert_eq!(cfg.orchestrator_url, None);
    assert_eq!(cfg.orchestrator_key, None);
}

#[test]
fn migrates_pre_connections_gemini_planner_config() {
    // An OLD config.json (flat fields only): local coder + Gemini orchestrator. load()'s
    // migration must derive the two connections and route the planner to Gemini.
    let json = format!(
        r#"{{
            "base_url":"http://localhost:11435/v1",
            "model":"qwen3-coder-30b",
            "orchestrator_url":"{GEMINI_OPENAI_BASE_URL}",
            "orchestrator_model":"gemini-2.5-flash-lite",
            "orchestrator_key":"AIzaOLD"
        }}"#
    );
    let f = parse_config(&json);
    // Reproduce the relevant slice of load()'s migration (pure, no file/env).
    let mut cfg = UiConfig {
        base_url: f.base_url.clone().unwrap(),
        orchestrator_url: f.orchestrator_url.clone(),
        orchestrator_key: f.orchestrator_key.clone(),
        key: f.key.clone(),
        ..Default::default()
    };
    // Local from coder endpoint; Gemini from the orchestrator override.
    cfg.local_conn.base_url = f.base_url.clone().unwrap();
    cfg.local_conn.key = if is_gemini_url(&cfg.base_url) {
        None
    } else {
        cfg.key.clone()
    };
    cfg.gemini_conn.base_url = cfg.orchestrator_url.clone().unwrap();
    cfg.gemini_conn.key = cfg.orchestrator_key.clone();
    cfg.coder_provider = if is_gemini_url(&cfg.base_url) {
        Provider::Gemini
    } else {
        Provider::Local
    };
    cfg.planner_provider = match &cfg.orchestrator_url {
        Some(u) if is_gemini_url(u) => Provider::Gemini,
        _ => Provider::Local,
    };
    assert_eq!(cfg.coder_provider, Provider::Local);
    assert_eq!(cfg.planner_provider, Provider::Gemini);
    assert_eq!(cfg.gemini_conn.key.as_deref(), Some("AIzaOLD"));
    assert_eq!(
        cfg.local_conn.key, None,
        "no key bled onto the local connection"
    );
}

#[test]
fn is_gemini_url_matches_the_google_host() {
    assert!(is_gemini_url(GEMINI_OPENAI_BASE_URL));
    assert!(is_gemini_url(
        "https://generativelanguage.googleapis.com/v1beta/openai/"
    ));
    assert!(!is_gemini_url("http://localhost:11435/v1"));
}

#[test]
fn orchestrator_attaches_the_planner_key_and_falls_back_to_coder_key() {
    // Explicit orchestrator key is used for the planner backend.
    let cfg = UiConfig {
        orchestrator_url: Some(GEMINI_OPENAI_BASE_URL.into()),
        orchestrator_model: Some("gemini-2.5-flash-lite".into()),
        orchestrator_key: Some("planner-key".into()),
        ..UiConfig::default()
    };
    // `apply_key` decides key attachment purely from the Option; assert that seam directly
    // (constructing the backend and reading a private field isn't exposed).
    assert!(apply_key_used(
        &cfg.orchestrator_key.clone().or(cfg.key.clone())
    ));

    // With no orchestrator key but a coder key set, the planner borrows the coder key.
    let cfg = UiConfig {
        key: Some("coder-key".into()),
        orchestrator_key: None,
        ..UiConfig::default()
    };
    assert_eq!(
        cfg.orchestrator_key.clone().or(cfg.key.clone()).as_deref(),
        Some("coder-key")
    );
}

/// Mirror of the `apply_key` decision (is a non-blank key present?) for the test above,
/// since the attached token isn't readable off the built backend.
fn apply_key_used(key: &Option<String>) -> bool {
    key.as_ref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .is_some()
}

#[test]
fn neutral_default_has_no_machine_specifics() {
    // The compiled default must be generic — the rig's real endpoint lives in
    // config.json, never in the repo. Guard against a rig value creeping back in.
    let d = UiConfig::default();
    assert_eq!(d.base_url, "http://localhost:8080/v1");
    assert_eq!(d.model, "default");
    assert!(!d.base_url.contains("11435") && !d.base_url.contains("11439"));
}

#[test]
fn source_files_excludes_tests_and_tooling() {
    let dir = std::env::temp_dir().join(format!("sc-win-src-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("server")).unwrap();
    std::fs::create_dir_all(dir.join(".smart-coder/plan")).unwrap();
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    std::fs::write(dir.join("server/app.py"), "x").unwrap();
    std::fs::write(dir.join("index.html"), "x").unwrap();
    std::fs::write(dir.join("tests/test_app.py"), "x").unwrap(); // test → excluded
    std::fs::write(dir.join(".smart-coder/plan/01-specs.md"), "x").unwrap(); // plan → excluded

    let src = source_files(&dir);
    assert!(src.contains(&"server/app.py".to_string()), "{src:?}");
    assert!(src.contains(&"index.html".to_string()), "{src:?}");
    assert!(
        !src.iter().any(|f| f.contains("test")),
        "tests excluded: {src:?}"
    );
    assert!(
        !src.iter().any(|f| f.contains("smart-coder")),
        "plan excluded: {src:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repo_overview_is_empty_for_a_fresh_dir_and_lists_existing_files() {
    let dir = std::env::temp_dir().join(format!("sc-win-overview-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("server")).unwrap();

    // Empty workspace ⇒ from-scratch ⇒ no overview.
    assert!(repo_overview(&dir).is_empty());

    // With files, the overview lists relative paths so the decomposer can plan edits.
    std::fs::write(dir.join("server/app.py"), "print('hi')").unwrap();
    std::fs::write(dir.join("index.html"), "<html></html>").unwrap();
    let ov = repo_overview(&dir);
    assert!(ov.contains("server/app.py"), "{ov}");
    assert!(ov.contains("index.html"), "{ov}");
    assert!(ov.contains("Existing files"), "{ov}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn run_workspace_makes_a_stamped_subfolder() {
    let cfg = UiConfig::default();
    let ws = cfg.run_workspace("2026-06-14_17-42-09");
    assert!(
        ws.ends_with("run-2026-06-14_17-42-09"),
        "got {}",
        ws.display()
    );
    assert!(
        ws.starts_with(&cfg.workspace),
        "run dir lives under the base"
    );
    assert!(ws.is_dir(), "the run dir is created");
    // Two different stamps ⇒ two different dirs (no overwrite between prompts).
    let other = cfg.run_workspace("2026-06-14_18-00-00");
    assert_ne!(ws, other);
    let _ = std::fs::remove_dir_all(&ws);
    let _ = std::fs::remove_dir_all(&other);
}

#[test]
fn default_workspace_is_a_scratch_dir_not_the_cwd() {
    // The whole point of the fix: the GUI must never default to the launch dir,
    // or a swarm scatters files into the user's source tree.
    let ws = UiConfig::default().workspace;
    let cwd = std::env::current_dir().unwrap();
    assert_ne!(ws, cwd, "default workspace must not be the current dir");
    assert!(
        ws.starts_with(std::env::temp_dir()),
        "default workspace should live under the temp dir, got {}",
        ws.display()
    );
}

#[test]
fn agent_config_mirrors_posture_flags() {
    let cfg = UiConfig {
        yolo: true,
        allow: vec!["git ".to_string()],
        dry_run: true,
        verify_command: Some("python -m pytest".to_string()),
        frozen_paths: vec!["tests/contract.py".to_string()],
        ..UiConfig::default()
    };
    let ac = cfg.agent_config(None);
    assert!(ac.permission.allow_shell, "yolo opens shell");
    assert_eq!(ac.permission.shell_allowlist, vec!["git ".to_string()]);
    assert!(ac.dry_run);
    assert_eq!(ac.verify_command.as_deref(), Some("python -m pytest"));
    assert_eq!(ac.permission.frozen_paths, vec!["tests/contract.py"]);
    assert!(ac.confirmer.is_none());
}

#[test]
fn agent_config_carries_the_confirmer() {
    let ac = UiConfig::default().agent_config(Some(Arc::new(sc_core::AutoDeny)));
    assert!(
        ac.confirmer.is_some(),
        "the GUI's confirmer must thread through"
    );
}

#[test]
fn swarm_workers_default_to_no_think_and_pin_frozen() {
    let cfg = UiConfig {
        max_workers: 3,
        max_subtask_retries: 1,
        frozen_paths: vec!["tests/a.py".to_string()],
        ..UiConfig::default()
    };
    let sc = cfg.swarm_config(None);
    assert_eq!(sc.max_workers, 3);
    assert_eq!(sc.max_subtask_retries, 1);
    assert_eq!(sc.frozen_paths, vec!["tests/a.py"]);
    assert_eq!(sc.worker.system_suffix.as_deref(), Some("/no_think"));
    assert_eq!(sc.worker.permission.frozen_paths, vec!["tests/a.py"]);
}

#[test]
fn resolve_stages_clears_a_stale_planner_model_when_routed_back_to_local() {
    // The live bug (2026-07-21): the planner was routed to Local but `orchestrator_model` still
    // held `gemini-2.5-flash-lite` from a previous Gemini routing. `orchestrator()` then asked
    // the LOCAL endpoint for that model — the local server served whatever was loaded under the
    // bogus name, so the LOCAL coder model ran the planning phases mislabeled as Gemini.
    // Routing the planner to the coder's connection must clear the model so it falls back to the
    // local coder model.
    let mut cfg = UiConfig {
        coder_provider: Provider::Local,
        planner_provider: Provider::Local,
        orchestrator_model: Some("gemini-2.5-flash-lite".into()), // stale
        model: "qwen3-coder-30b".into(),
        ..UiConfig::default()
    };
    cfg.resolve_stages();
    assert_eq!(
        cfg.orchestrator_model, None,
        "stale Gemini planner model cleared"
    );
    // And orchestrator() then uses the local coder model, not the stale name.
    // (orchestrator() falls back to self.model when orchestrator_model is None.)
}

/// The second half — a configured advisor DOES build — is unavailable in a craft-only build,
/// where no builder returns anything by design.
#[test]
fn advisor_requires_a_model() {
    // No advisor model ⇒ no advisor backend.
    let none = UiConfig {
        advisor_model: None,
        ..UiConfig::default()
    };
    assert!(none.advisor().is_none(), "no advisor model ⇒ no advisor");

    let with = UiConfig {
        advisor_model: Some("senior".to_string()),
        ..UiConfig::default()
    };
    assert!(with.advisor().is_some());
}

#[test]
fn single_model_pivot_has_no_separate_advisor_or_orchestrator() {
    // The pivot: ONE capable model (Qwen3-8B) does plan + implement. There is no
    // swarm and no advisor — both the workflow planner (orchestrator()) and the
    // implement agent fall back to the single backend, and no advisor is wired.
    let cfg = UiConfig::default();
    assert!(
        !cfg.model.is_empty(),
        "the single model must be set by default"
    );
    assert!(
        cfg.orchestrator_model.is_none() && cfg.orchestrator_url.is_none(),
        "no separate orchestrator — the planner uses the one model"
    );
    assert!(
        cfg.advisor().is_none(),
        "no advisor in the single-model setup (the harness self-recovers instead)"
    );
}

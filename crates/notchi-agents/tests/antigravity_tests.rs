#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use notchi_agents::{
    check_antigravity_health, format_hook_command, format_hook_response, install_antigravity_hooks,
    load_metadata, map_antigravity_tool, parse_antigravity_event, parse_antigravity_event_detailed,
    resolve_antigravity_paths_from, uninstall_antigravity_hooks, validate_hook_exe_path,
    validate_transcript_path, workspace_hooks_path, AntigravityHealth, AntigravityInstallError,
    HookPlatform, InstallOutcome, TranscriptError, TranscriptTailer, FORBIDDEN_HOOK_PATH_CHARS,
    MAX_TRANSCRIPT_LINE_BYTES, NOTCHI_HOOK_KEY,
};
use notchi_protocol::{AgentProvider, EventKind, SubagentStatus, ToolCategory};
use serde_json::Value;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "notchi-agents-ag-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn path_resolution_prefers_userprofile_over_home() {
    let vars: HashMap<&str, &str> = HashMap::from([
        ("USERPROFILE", "/fake/winprofile"),
        ("HOME", "/fake/msys_home"),
        ("LOCALAPPDATA", "/fake/localappdata"),
    ]);
    let paths = resolve_antigravity_paths_from(|k| vars.get(k).map(|v| (*v).to_string())).unwrap();
    assert_eq!(
        paths.global_hooks_path,
        PathBuf::from("/fake/winprofile/.gemini/config/hooks.json")
    );
    assert_eq!(
        paths.cli_hooks_path,
        PathBuf::from("/fake/winprofile/.gemini/antigravity-cli/hooks.json")
    );
    assert_eq!(
        paths.metadata_path,
        PathBuf::from("/fake/localappdata/NotchiWin/installed_hooks.json")
    );
}

#[test]
fn path_resolution_respects_override_env_and_workspace_path() {
    let vars: HashMap<&str, &str> = HashMap::from([
        ("HOME", "/tmp/u"),
        ("NOTCHI_ANTIGRAVITY_HOOKS_PATH", "/custom/hooks.json"),
    ]);
    let paths = resolve_antigravity_paths_from(|k| vars.get(k).map(|v| (*v).to_string())).unwrap();
    assert_eq!(paths.global_hooks_path, PathBuf::from("/custom/hooks.json"));
    assert_eq!(
        workspace_hooks_path(Path::new("/repo")),
        PathBuf::from("/repo/.agents/hooks.json")
    );
}

#[test]
fn forbidden_chars_rejected_including_percent_and_parens() {
    for &ch in FORBIDDEN_HOOK_PATH_CHARS {
        let bad = format!("C:\\Apps\\bad{ch}dir\\notchi-hook.exe");
        let err = validate_hook_exe_path(Path::new(&bad)).unwrap_err();
        assert!(
            matches!(err, AntigravityInstallError::ForbiddenPathChar { ch: found, .. } if found == ch),
            "expected ForbiddenPathChar({ch:?}), got {err:?}"
        );
    }
    assert!(matches!(
        validate_hook_exe_path(Path::new("")),
        Err(AntigravityInstallError::EmptyExePath)
    ));
    // Spaces remain safe inside quotes.
    let spaced = "C:\\Users\\Nguyen Van A\\AppData\\Local\\Programs\\NotchiWin\\notchi-hook.exe";
    assert_eq!(validate_hook_exe_path(Path::new(spaced)).unwrap(), spaced);
}

#[test]
fn windows_and_unix_command_formats_use_if_exist_orphan_guard() {
    let win_exe = Path::new(r"C:\Users\Nguyen Van A\NotchiWin\notchi-hook.exe");
    let pre = format_hook_command(win_exe, "PreToolUse", HookPlatform::Windows).unwrap();
    assert!(pre.starts_with("if exist \"C:\\Users\\Nguyen Van A\\NotchiWin\\notchi-hook.exe\""));
    assert!(pre.contains("else (echo {})"));
    assert!(!pre.contains("%%"));

    let stop = format_hook_command(win_exe, "Stop", HookPlatform::Windows).unwrap();
    assert!(stop.contains("--stop"));
    assert!(stop.contains("else (echo {\"decision\":\"stop\"})"));

    let unix_exe = Path::new("/opt/notchi/notchi-hook");
    let upre = format_hook_command(unix_exe, "PreToolUse", HookPlatform::Unix).unwrap();
    assert!(upre.contains("if [ -x '/opt/notchi/notchi-hook' ]"));
    assert!(upre.contains("printf '{}'"));
    let ustop = format_hook_command(unix_exe, "Stop", HookPlatform::Unix).unwrap();
    assert!(ustop.contains("printf '{\"decision\":\"stop\"}'"));
}

#[test]
fn install_merges_surgically_preserving_user_hooks_and_flat_vs_grouped_schema() {
    let tmp = TempDir::new("merge");
    let hooks_path = tmp.path().join("hooks.json");
    let meta_path = tmp.path().join("installed_hooks.json");
    let stage_dir = tmp.path().join("bin");
    let exe_path = tmp.path().join("notchi-hook");
    fs::write(&exe_path, b"dummy-hook-binary").unwrap();

    let existing = r#"{
  "lint-checker": {
    "PostToolUse": [
      { "matcher": "run_command", "hooks": [{ "type": "command", "command": "./lint.sh", "timeout": 10 }] }
    ]
  },
  "safety-gate": {
    "enabled": false,
    "PreToolUse": [
      { "matcher": "run_command", "hooks": [{ "command": "./safety.sh" }] }
    ]
  }
}"#;
    fs::write(&hooks_path, existing).unwrap();

    let out = install_antigravity_hooks(
        &hooks_path,
        &exe_path,
        &meta_path,
        &stage_dir,
        HookPlatform::Windows,
        false,
    )
    .unwrap();
    assert!(matches!(
        out,
        InstallOutcome::Updated {
            staged: false,
            backup_path: Some(_),
            ..
        }
    ));

    let parsed: Value = serde_json::from_str(&fs::read_to_string(&hooks_path).unwrap()).unwrap();
    let obj = parsed.as_object().unwrap();
    assert!(obj.contains_key("lint-checker"));
    assert!(obj.contains_key("safety-gate"));
    assert_eq!(obj["safety-gate"]["enabled"], Value::Bool(false));

    let notchi = obj[NOTCHI_HOOK_KEY].as_object().unwrap();
    assert_eq!(notchi["enabled"], Value::Bool(true));

    // Flat arrays for SessionStart, PreInvocation, PostInvocation, Stop.
    for flat_ev in ["SessionStart", "PreInvocation", "PostInvocation", "Stop"] {
        let arr = notchi[flat_ev].as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["type"], "command");
        assert_eq!(arr[0]["timeout"], 5);
        assert!(arr[0].get("matcher").is_none());
    }
    // Grouped arrays with matcher "*" for PreToolUse, PostToolUse.
    for grp_ev in ["PreToolUse", "PostToolUse"] {
        let arr = notchi[grp_ev].as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["matcher"], "*");
        assert_eq!(arr[0]["hooks"].as_array().unwrap().len(), 1);
        assert_eq!(arr[0]["hooks"][0]["timeout"], 5);
    }
}

#[test]
fn install_idempotent_no_change_and_backup_created_once() {
    let tmp = TempDir::new("idem");
    let hooks_path = tmp.path().join("hooks.json");
    let meta_path = tmp.path().join("installed_hooks.json");
    let stage_dir = tmp.path().join("bin");
    let exe_path = tmp.path().join("notchi-hook");
    fs::write(&exe_path, b"bin-v1").unwrap();
    fs::write(&hooks_path, r#"{"user-hook":{}}"#).unwrap();

    let first = install_antigravity_hooks(
        &hooks_path,
        &exe_path,
        &meta_path,
        &stage_dir,
        HookPlatform::Unix,
        false,
    )
    .unwrap();
    assert!(matches!(first, InstallOutcome::Updated { .. }));

    let backup = tmp.path().join("hooks.json.notchi-win.bak");
    assert_eq!(fs::read_to_string(&backup).unwrap(), r#"{"user-hook":{}}"#);

    let second = install_antigravity_hooks(
        &hooks_path,
        &exe_path,
        &meta_path,
        &stage_dir,
        HookPlatform::Unix,
        false,
    )
    .unwrap();
    assert!(matches!(second, InstallOutcome::NoChange { .. }));
    assert_eq!(fs::read_to_string(&backup).unwrap(), r#"{"user-hook":{}}"#);
}

#[test]
fn install_preserves_disabled_flag_when_requested() {
    let tmp = TempDir::new("disabled");
    let hooks_path = tmp.path().join("hooks.json");
    let meta_path = tmp.path().join("installed_hooks.json");
    let stage_dir = tmp.path().join("bin");
    let exe_path = tmp.path().join("notchi-hook");
    fs::write(&exe_path, b"bin").unwrap();
    fs::write(&hooks_path, r#"{"notchi-win":{"enabled":false}}"#).unwrap();

    install_antigravity_hooks(
        &hooks_path,
        &exe_path,
        &meta_path,
        &stage_dir,
        HookPlatform::Unix,
        true,
    )
    .unwrap();
    let parsed: Value = serde_json::from_str(&fs::read_to_string(&hooks_path).unwrap()).unwrap();
    assert_eq!(parsed["notchi-win"]["enabled"], Value::Bool(false));
}

#[test]
fn install_refuses_corrupt_or_non_object_hooks_json_without_clobbering() {
    let tmp = TempDir::new("corrupt");
    let hooks_path = tmp.path().join("hooks.json");
    let meta_path = tmp.path().join("installed_hooks.json");
    let stage_dir = tmp.path().join("bin");
    let exe_path = tmp.path().join("notchi-hook");
    fs::write(&exe_path, b"bin").unwrap();

    fs::write(&hooks_path, "{broken json").unwrap();
    let err = install_antigravity_hooks(
        &hooks_path,
        &exe_path,
        &meta_path,
        &stage_dir,
        HookPlatform::Unix,
        false,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        AntigravityInstallError::UnparseableHooksJson { .. }
    ));
    assert_eq!(fs::read_to_string(&hooks_path).unwrap(), "{broken json");

    fs::write(&hooks_path, "[1, 2, 3]").unwrap();
    let err = install_antigravity_hooks(
        &hooks_path,
        &exe_path,
        &meta_path,
        &stage_dir,
        HookPlatform::Unix,
        false,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        AntigravityInstallError::UnparseableHooksJson { .. }
    ));
    assert_eq!(fs::read_to_string(&hooks_path).unwrap(), "[1, 2, 3]");
}

#[test]
fn install_stages_binary_when_source_path_has_parens_and_tracks_sha256() {
    let tmp = TempDir::new("stage");
    let bad_dir = tmp.path().join("Program Files (x86)").join("NotchiWin");
    fs::create_dir_all(&bad_dir).unwrap();
    let source_exe = bad_dir.join("notchi-hook.exe");
    fs::write(&source_exe, b"binary-bytes-123").unwrap();

    let hooks_path = tmp.path().join("hooks.json");
    let meta_path = tmp.path().join("installed_hooks.json");
    let stage_dir = tmp.path().join("clean_bin");

    let out = install_antigravity_hooks(
        &hooks_path,
        &source_exe,
        &meta_path,
        &stage_dir,
        HookPlatform::Windows,
        false,
    )
    .unwrap();

    let staged_exe = match out {
        InstallOutcome::Updated {
            staged,
            command_exe,
            ..
        } => {
            assert!(staged);
            command_exe
        }
        other => panic!("expected Updated staged outcome, got {other:?}"),
    };
    assert_eq!(staged_exe, stage_dir.join("notchi-hook.exe"));
    assert_eq!(fs::read(&staged_exe).unwrap(), b"binary-bytes-123");

    let meta = load_metadata(&meta_path).unwrap().unwrap();
    assert!(meta.staged);
    assert_eq!(meta.installed_exe, staged_exe);
    assert_eq!(meta.sha256.len(), 64);

    let hooks_raw = fs::read_to_string(&hooks_path).unwrap();
    assert!(!hooks_raw.contains("(x86)"));
}

#[test]
fn uninstall_removes_only_notchi_win_and_staged_binary_leaving_user_hooks() {
    let tmp = TempDir::new("uninstall");
    let bad_dir = tmp.path().join("dir(1)");
    fs::create_dir_all(&bad_dir).unwrap();
    let source_exe = bad_dir.join("notchi-hook.exe");
    fs::write(&source_exe, b"hook").unwrap();

    let hooks_path = tmp.path().join("hooks.json");
    let meta_path = tmp.path().join("installed_hooks.json");
    let stage_dir = tmp.path().join("clean_bin");
    fs::write(&hooks_path, r#"{"keep-me":{"enabled":true}}"#).unwrap();

    install_antigravity_hooks(
        &hooks_path,
        &source_exe,
        &meta_path,
        &stage_dir,
        HookPlatform::Unix,
        false,
    )
    .unwrap();
    let staged_exe = stage_dir.join("notchi-hook.exe");
    assert!(staged_exe.is_file());

    let out = uninstall_antigravity_hooks(&hooks_path, Some(&meta_path)).unwrap();
    assert!(matches!(out, InstallOutcome::Updated { .. }));
    assert!(!staged_exe.exists());
    assert!(!meta_path.exists());
    // Original source executable outside staging is untouched.
    assert!(source_exe.is_file());

    let parsed: Value = serde_json::from_str(&fs::read_to_string(&hooks_path).unwrap()).unwrap();
    assert!(parsed.get(NOTCHI_HOOK_KEY).is_none());
    assert_eq!(parsed["keep-me"]["enabled"], Value::Bool(true));
}

#[test]
fn health_check_covers_missing_healthy_stale_hash_corrupt_and_cli_shadow_warning() {
    let tmp = TempDir::new("health");
    let hooks_path = tmp.path().join("config").join("hooks.json");
    let cli_hooks_path = tmp.path().join("antigravity-cli").join("hooks.json");
    let meta_path = tmp.path().join("installed_hooks.json");
    let stage_dir = tmp.path().join("bin");
    let exe_path = tmp.path().join("notchi-hook");
    fs::write(&exe_path, b"v1").unwrap();

    assert!(matches!(
        check_antigravity_health(&hooks_path, &cli_hooks_path, &meta_path),
        AntigravityHealth::Missing { .. }
    ));

    install_antigravity_hooks(
        &hooks_path,
        &exe_path,
        &meta_path,
        &stage_dir,
        HookPlatform::Unix,
        false,
    )
    .unwrap();
    assert!(matches!(
        check_antigravity_health(&hooks_path, &cli_hooks_path, &meta_path),
        AntigravityHealth::Healthy { enabled: true, .. }
    ));

    // Create stale shadow in antigravity-cli/hooks.json.
    fs::create_dir_all(cli_hooks_path.parent().unwrap()).unwrap();
    fs::write(&cli_hooks_path, r#"{"notchi-win":{"enabled":true}}"#).unwrap();
    assert!(matches!(
        check_antigravity_health(&hooks_path, &cli_hooks_path, &meta_path),
        AntigravityHealth::CliShadowWarning { .. }
    ));

    // Modify binary to trigger StaleBinaryHash.
    fs::write(&exe_path, b"v2-modified").unwrap();
    assert!(matches!(
        check_antigravity_health(&hooks_path, &cli_hooks_path, &meta_path),
        AntigravityHealth::StaleBinaryHash { .. }
    ));

    // Corrupt hooks.json.
    fs::write(&hooks_path, "not-json").unwrap();
    assert!(matches!(
        check_antigravity_health(&hooks_path, &cli_hooks_path, &meta_path),
        AntigravityHealth::CorruptJson { .. }
    ));
}

#[test]
fn parser_maps_all_six_events_tools_and_enforces_exact_stdout_responses() {
    for ev in [
        "SessionStart",
        "PreInvocation",
        "PostInvocation",
        "PreToolUse",
        "PostToolUse",
    ] {
        let resp = format_hook_response(ev);
        assert_eq!(resp, "{}");
        assert!(!resp.contains("allow"));
    }
    assert_eq!(format_hook_response("Stop"), "{\"decision\":\"stop\"}");

    for read_tool in [
        "view_file",
        "grep_search",
        "find_by_name",
        "list_dir",
        "view_code_item",
    ] {
        assert_eq!(map_antigravity_tool(read_tool), ToolCategory::Read);
    }
    for write_tool in [
        "write_to_file",
        "replace_file_content",
        "multi_replace_file_content",
    ] {
        assert_eq!(map_antigravity_tool(write_tool), ToolCategory::Write);
    }
    assert_eq!(map_antigravity_tool("run_command"), ToolCategory::Exec);
    assert_eq!(
        map_antigravity_tool("ask_question"),
        ToolCategory::AskQuestion
    );
    assert_eq!(
        map_antigravity_tool("invoke_subagent"),
        ToolCategory::Subagent
    );
    assert_eq!(map_antigravity_tool("swarm"), ToolCategory::Subagent);

    let ask_json = r#"{
        "conversationId": "conv-1",
        "hookEventName": "PreToolUse",
        "cwd": "/repo",
        "toolCall": { "id": "tc_1", "name": "ask_question", "args": { "questions": [] } },
        "stepIdx": 7
    }"#;
    let ask_env = parse_antigravity_event(ask_json, Some(1234), None).unwrap();
    assert_eq!(ask_env.provider, AgentProvider::Antigravity);
    assert_eq!(ask_env.event, EventKind::QuestionAsked);
    assert_eq!(ask_env.tool_category, Some(ToolCategory::AskQuestion));
    assert_eq!(ask_env.tool_call_id.as_deref(), Some("tc_1"));
    assert_eq!(ask_env.hook_pid, None);

    let ans_json = r#"{
        "conversationId": "conv-1",
        "hookEventName": "PostToolUse",
        "toolCall": { "id": "tc_1", "name": "ask_question" },
        "stepIdx": 7
    }"#;
    let ans_env = parse_antigravity_event(ans_json, None, None).unwrap();
    assert_eq!(ans_env.event, EventKind::QuestionAnswered);
}

#[test]
fn parser_pre_invocation_head_tail_vietnamese_truncation_and_omits_prompt_on_followup() {
    let head = "ệ".repeat(1500);
    let mid = "x".repeat(400);
    let tail = "đẹp".repeat(170); // 510 chars
    let full = format!("{head}{mid}{tail}");

    let payload = serde_json::json!({
        "conversationId": "conv-vi",
        "hookEventName": "PreInvocation",
        "invocationNum": 0,
        "lastUserInput": full,
        "modelName": "gemini-neon"
    })
    .to_string();

    let env = parse_antigravity_event(&payload, None, None).unwrap();
    assert_eq!(env.event, EventKind::PromptSubmit);
    let snippet = env.prompt_snippet.unwrap();
    assert!(snippet.contains("\n…\n"));
    assert!(snippet.ends_with("đẹp"));
    assert_eq!(snippet.chars().count(), 1500 + 3 + 500);

    let followup = serde_json::json!({
        "conversationId": "conv-vi",
        "hookEventName": "PreInvocation",
        "invocationNum": 2,
        "lastUserInput": full
    })
    .to_string();
    let fenv = parse_antigravity_event(&followup, None, None).unwrap();
    assert_eq!(fenv.event, EventKind::Thinking);
    assert!(fenv.prompt_snippet.is_none());
}

#[test]
fn parser_tracks_invoke_subagent_and_swarm_fanout_kill_and_stop_reap() {
    let swarm_add = r#"{
        "conversationId": "parent-1",
        "hookEventName": "PreToolUse",
        "toolCall": {
            "id": "call-sw",
            "name": "swarm",
            "args": { "action": "add", "name": "worker", "tasks": ["a", "b", "c"] }
        }
    }"#;
    let parsed = parse_antigravity_event_detailed(swarm_add, 500, None, None).unwrap();
    assert_eq!(parsed.subagents.len(), 3);
    assert_eq!(parsed.subagents[0].id, "call-sw:1");
    assert_eq!(parsed.subagents[2].role, "worker-3");
    assert_eq!(parsed.subagents[0].status, SubagentStatus::Running);

    let invoke_post = r#"{
        "conversationId": "parent-1",
        "hookEventName": "PostToolUse",
        "toolCall": { "id": "call-sub", "name": "invoke_subagent", "args": { "Role": "auditor" } },
        "error": "timed out"
    }"#;
    let post = parse_antigravity_event_detailed(invoke_post, 900, None, None).unwrap();
    assert_eq!(post.subagents[0].id, "call-sub");
    assert_eq!(post.subagents[0].status, SubagentStatus::Failed);
    assert_eq!(post.envelope.error.as_deref(), Some("timed out"));

    let stop_json = r#"{
        "conversationId": "parent-1",
        "hookEventName": "Stop",
        "terminationReason": "NO_TOOL_CALL",
        "fullyIdle": true,
        "continuationActive": false
    }"#;
    let stop = parse_antigravity_event_detailed(stop_json, 1000, None, None).unwrap();
    assert_eq!(stop.envelope.event, EventKind::Stop);
    assert!(stop.reap_subagents);
    assert_eq!(stop.termination_reason.as_deref(), Some("NO_TOOL_CALL"));
    assert_eq!(stop.continuation_active, Some(false));
}

#[test]
fn parser_captures_pid_on_session_start_or_daemon_rotation_only() {
    let start = r#"{"conversationId":"c1","hookEventName":"SessionStart"}"#;
    assert_eq!(
        parse_antigravity_event(start, Some(4242), None)
            .unwrap()
            .hook_pid,
        Some(4242)
    );

    let post_no_rot = r#"{"conversationId":"c1","hookEventName":"PostInvocation"}"#;
    assert_eq!(
        parse_antigravity_event(post_no_rot, Some(4242), None)
            .unwrap()
            .hook_pid,
        None
    );
    assert_eq!(
        parse_antigravity_event(post_no_rot, Some(4242), Some(99999))
            .unwrap()
            .hook_pid,
        Some(4242)
    );
}

#[test]
fn transcript_validates_allowed_products_rejects_traversal_symlink_and_outside_root() {
    let tmp = TempDir::new("tr-sec");
    let home = tmp.path();
    let ag_dir = home.join(".gemini").join("antigravity").join("brain");
    let evil_dir = home.join(".gemini").join("antigravity-evil");
    fs::create_dir_all(&ag_dir).unwrap();
    fs::create_dir_all(&evil_dir).unwrap();

    let valid = ag_dir.join("transcript.jsonl");
    fs::write(&valid, "{}\n").unwrap();
    assert!(validate_transcript_path(&valid, home).is_ok());

    // Prefix collision directory must be rejected.
    let evil = evil_dir.join("transcript.jsonl");
    fs::write(&evil, "{}\n").unwrap();
    assert!(matches!(
        validate_transcript_path(&evil, home),
        Err(TranscriptError::OutsideAllowedRoot(_))
    ));

    // Parent traversal rejected.
    let traversal = ag_dir
        .join("..")
        .join("antigravity")
        .join("brain")
        .join("transcript.jsonl");
    assert!(matches!(
        validate_transcript_path(&traversal, home),
        Err(TranscriptError::TraversalRejected(_))
    ));

    // Non-.jsonl extension rejected.
    let wrong_ext = ag_dir.join("notes.txt");
    fs::write(&wrong_ext, "hi").unwrap();
    assert!(matches!(
        validate_transcript_path(&wrong_ext, home),
        Err(TranscriptError::InvalidExtension(_))
    ));

    // Outside .gemini rejected.
    let outside = home.join("transcript.jsonl");
    fs::write(&outside, "{}\n").unwrap();
    assert!(matches!(
        validate_transcript_path(&outside, home),
        Err(TranscriptError::OutsideAllowedRoot(_))
    ));

    #[cfg(unix)]
    {
        let link = ag_dir.join("link.jsonl");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(matches!(
            validate_transcript_path(&link, home),
            Err(TranscriptError::SymlinkOrReparseRejected(_))
        ));
    }
}

#[test]
fn transcript_incremental_tailing_partial_line_truncation_rotation_and_1mib_cap() {
    let tmp = TempDir::new("tr-tail");
    let home = tmp.path();
    let dir = home.join(".gemini").join("jetski").join("logs");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("transcript.jsonl");

    // First write: 1 complete line + 1 partial line without trailing newline.
    let line1 = r#"{"stepIdx":0,"modelName":"gemini-neon","lastUserInput":"Xin chào bạn"}"#;
    let partial = r#"{"stepIdx":1,"role":"assistant","content":"working"#;
    fs::write(&file, format!("{line1}\n{partial}")).unwrap();

    let mut tailer = TranscriptTailer::new();
    let d1 = tailer.poll_with_home(&file, home).unwrap();
    assert_eq!(d1.new_lines, 1);
    assert_eq!(d1.total_steps, 1);
    assert_eq!(d1.model_name.as_deref(), Some("gemini-neon"));
    assert_eq!(d1.user_inputs, vec!["Xin chào bạn"]);
    assert!(!d1.reset_occurred);

    // Finish partial line + append a subagent marker + oversized line > 1 MiB.
    let line2_end = "\"}\n";
    let subagent_line = r#"{"stepIdx":2,"toolCall":{"id":"tc9","name":"invoke_subagent","args":{"Role":"tester"}}}"#;
    let huge = format!(
        "{{\"stepIdx\":3,\"content\":\"{}\"}}\n",
        "a".repeat(MAX_TRANSCRIPT_LINE_BYTES + 128)
    );
    let mut existing = fs::read_to_string(&file).unwrap();
    existing.push_str(line2_end);
    existing.push_str(subagent_line);
    existing.push('\n');
    existing.push_str(&huge);
    fs::write(&file, existing).unwrap();

    let d2 = tailer.poll_with_home(&file, home).unwrap();
    assert_eq!(d2.new_lines, 2);
    assert_eq!(d2.total_steps, 3);
    assert_eq!(d2.latest_assistant_snippet.as_deref(), Some("working"));
    assert_eq!(d2.subagent_markers.len(), 1);
    assert_eq!(d2.subagent_markers[0].id.as_deref(), Some("tc9"));
    assert_eq!(d2.oversized_lines_skipped, 1);

    // Truncate file to simulate reset.
    fs::write(
        &file,
        r#"{"stepIdx":0,"modelName":"gemini-carbon"}"#.to_string() + "\n",
    )
    .unwrap();
    let d3 = tailer.poll_with_home(&file, home).unwrap();
    assert!(d3.reset_occurred);
    assert_eq!(d3.new_lines, 1);
    assert_eq!(d3.model_name.as_deref(), Some("gemini-carbon"));
    assert_eq!(d3.total_steps, 1);

    // Multi-chunk (> 16 KiB) line followed by another line must advance cursor accurately.
    let big_content = "z".repeat(20_000);
    let multi_chunk = format!(
        "{{\"stepIdx\":1,\"role\":\"assistant\",\"content\":\"{big_content}\"}}\n{{\"stepIdx\":2,\"modelName\":\"gemini-argon\"}}\n"
    );
    let mut after_reset = fs::read_to_string(&file).unwrap();
    after_reset.push_str(&multi_chunk);
    fs::write(&file, &after_reset).unwrap();
    let d4 = tailer.poll_with_home(&file, home).unwrap();
    assert!(!d4.reset_occurred);
    assert_eq!(d4.new_lines, 2);
    assert_eq!(d4.total_steps, 3);
    assert_eq!(d4.model_name.as_deref(), Some("gemini-argon"));
}

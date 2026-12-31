use std::fs;
use std::path::Path;

use cortex_core::integrations::{
    INSTRUCTIONS_END, INSTRUCTIONS_START, IntegrationPaths, SKILL_MD, integration_apply,
    integration_infos, integration_preview, integration_revoke, integration_revoke_opencode,
    managed_instruction_block, merge_instruction_text, remove_instruction_text,
};
use serde_json::Value;

fn test_paths(dir: &Path) -> IntegrationPaths {
    let mut paths = IntegrationPaths::custom(dir.join("config"), dir.join("home"));
    paths.command = "/nonexistent/cortex-integration-test".to_string();
    paths
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// `~/.claude.json` serves every project, so naming one there made the tools
/// answer about that project in all the others.
#[test]
fn claude_code_entry_follows_the_open_folder() {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = test_paths(dir.path());
    fs::create_dir_all(&paths.home).unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    paths.project_root = Some(ws);
    let pinned = r#"{"mcpServers":{"cortex":{"command":"/nonexistent/cortex-integration-test","args":["mcp","--project-dir","/old"]}}}"#;
    fs::write(paths.claude_config(), pinned).unwrap();
    let info = |p: &IntegrationPaths| {
        integration_infos(p)
            .into_iter()
            .find(|i| i.target == "claude-code")
            .unwrap()
    };
    assert!(
        !info(&paths).configured,
        "an old pinned entry needs an update"
    );
    integration_apply(&paths, "claude-code").unwrap();
    let entry = &read_json(&paths.claude_config())["mcpServers"]["cortex"];
    assert_eq!(entry["args"], serde_json::json!(["mcp"]));
    assert!(info(&paths).configured);
    assert!(!info(&paths).snippet.contains("--project-dir"));

    // Codex starts the server in the folder of the session as well.
    integration_apply(&paths, "codex").unwrap();
    let toml = fs::read_to_string(paths.codex_config()).unwrap();
    assert!(!toml.contains("--project-dir"), "{toml}");
}

/// Cursor runs a server of the user-wide file once for all windows, so every
/// project gets its own file.
#[test]
fn cursor_projects_keep_their_own_entry() {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = test_paths(dir.path());
    let user = paths.cursor_user_config();
    fs::create_dir_all(user.parent().unwrap()).unwrap();
    let old = r#"{"mcpServers":{"cortex":{"command":"cortex","args":["mcp","--project-dir","/old"]},"other":{"command":"o"}}}"#;
    fs::write(&user, old).unwrap();

    let mut files = Vec::new();
    for name in ["a", "b"] {
        let ws = dir.path().join(name);
        fs::create_dir_all(&ws).unwrap();
        paths.project_root = Some(ws.clone());
        let done = integration_apply(&paths, "cursor").unwrap();
        let note = done.diff_summary.join("\n");
        assert!(note.contains("older entry"), "{note}");
        let file = ws.join(".cursor/mcp.json");
        let entry = &read_json(&file)["mcpServers"]["cortex"];
        assert_eq!(entry["args"][2].as_str(), ws.to_str());
        files.push(file);
    }
    assert_eq!(fs::read_to_string(&user).unwrap(), old);

    // Revoking also takes the older entry away, and nothing else.
    assert!(integration_revoke(&paths, "cursor").unwrap().changed);
    let left = &read_json(&user)["mcpServers"];
    assert!(
        left["cortex"].is_null() && left["other"].is_object(),
        "{left}"
    );
    assert!(read_json(&files[1])["mcpServers"]["cortex"].is_null());
    assert!(read_json(&files[0])["mcpServers"]["cortex"].is_object());
}

#[test]
fn claude_code_apply_idempotent_revoke_and_skill_handling() {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = test_paths(dir.path());
    paths.cortex_home_env = Some(dir.path().join("cortex data").display().to_string());
    fs::create_dir_all(&paths.home).unwrap();
    let cfg_path = paths.claude_config();
    let original = "{\n  \"numStartups\": 5,\n  \"mcpServers\": {\n    \"other\": { \"command\": \"other\", \"args\": [] }\n  }\n}\n";
    fs::write(&cfg_path, original).unwrap();

    let preview = integration_preview(&paths, "claude-code").unwrap();
    assert!(preview.config_exists);
    assert!(!preview.already_configured);
    assert!(preview.backup_will_be_created);
    assert!(
        preview
            .diff_preview
            .as_deref()
            .unwrap_or("")
            .contains("\"cortex\"")
    );
    assert!(
        preview
            .diff_summary
            .iter()
            .any(|s| s.contains("Install cortex skill"))
    );
    assert!(preview.skill_path.is_some());

    let outcome = integration_apply(&paths, "claude-code").unwrap();
    assert!(outcome.applied);
    assert!(outcome.changed);
    assert_eq!(outcome.target, "claude-code");
    let backup = outcome.backup_path.expect("backup path");
    assert_eq!(fs::read_to_string(&backup).unwrap(), original);
    #[cfg(unix)]
    {
        assert_eq!(mode(Path::new(&backup)), 0o600);
        assert_eq!(mode(&cfg_path), 0o600);
    }

    let configured = read_json(&cfg_path);
    assert_eq!(configured["numStartups"], 5);
    assert_eq!(configured["mcpServers"]["other"]["command"], "other");
    let entry = &configured["mcpServers"]["cortex"];
    assert_eq!(entry["command"], "/nonexistent/cortex-integration-test");
    assert_eq!(entry["args"], serde_json::json!(["mcp"]));
    assert_eq!(
        entry["env"]["CORTEX_HOME"],
        paths.cortex_home_env.clone().unwrap()
    );
    let skill_path = paths.claude_skill_path();
    assert_eq!(fs::read_to_string(&skill_path).unwrap(), SKILL_MD);
    #[cfg(unix)]
    assert_eq!(mode(&skill_path), 0o600);

    let infos = integration_infos(&paths);
    let info = infos.iter().find(|i| i.target == "claude-code").unwrap();
    assert!(info.can_apply);
    assert!(info.configured);
    assert!(info.skill_installed);

    let after_preview = integration_preview(&paths, "claude").unwrap();
    assert!(after_preview.already_configured);
    assert!(!after_preview.backup_will_be_created);

    // Idempotent second apply: no rewrite, no new backup.
    let before_second = fs::read_to_string(&cfg_path).unwrap();
    let again = integration_apply(&paths, "claude-code").unwrap();
    assert!(!again.changed);
    assert!(again.backup_path.is_none());
    assert!(again.message.contains("already connected"));
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), before_second);

    // A user-modified skill survives revoke and is reported.
    fs::write(&skill_path, "my custom skill\n").unwrap();
    let revoked = integration_revoke(&paths, "claude-code").unwrap();
    assert!(revoked.changed);
    assert!(revoked.backup_path.is_some());
    let after_revoke = fs::read_to_string(&cfg_path).unwrap();
    let parsed = read_json(&cfg_path);
    assert!(parsed["mcpServers"].get("cortex").is_none());
    assert_eq!(parsed["mcpServers"]["other"]["command"], "other");
    assert_eq!(parsed["numStartups"], 5);
    assert!(after_revoke.contains("\"other\""));
    assert_eq!(
        fs::read_to_string(&skill_path).unwrap(),
        "my custom skill\n"
    );
    assert!(
        revoked
            .diff_summary
            .iter()
            .any(|s| s.contains("user-modified"))
    );

    // Second revoke is a no-op.
    let before_noop = fs::read_to_string(&cfg_path).unwrap();
    let noop = integration_revoke(&paths, "claude-code").unwrap();
    assert!(!noop.changed);
    assert!(noop.backup_path.is_none());
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), before_noop);

    // An unmodified skill is removed on revoke.
    fs::write(&skill_path, SKILL_MD).unwrap();
    let removed = integration_revoke(&paths, "claude-code").unwrap();
    assert!(removed.changed);
    assert!(!skill_path.exists());
}

#[cfg(unix)]
#[test]
fn claude_symlink_config_and_skill_refused_untouched() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    fs::create_dir_all(&paths.home).unwrap();
    let real = dir.path().join("real-config.json");
    let original = "{\n  \"keep\": true\n}\n";
    fs::write(&real, original).unwrap();
    let link = paths.claude_config();
    symlink(&real, &link).unwrap();

    let err = integration_apply(&paths, "claude-code").unwrap_err();
    assert!(err.to_string().contains("symlink"), "{err}");
    assert_eq!(fs::read_to_string(&real).unwrap(), original);
    assert!(!paths.claude_skill_path().exists());
    let err = integration_revoke(&paths, "claude-code").unwrap_err();
    assert!(err.to_string().contains("symlink"), "{err}");
    assert_eq!(fs::read_to_string(&real).unwrap(), original);

    // Symlinked skill path is refused and the config is not written.
    let paths2 = test_paths(&dir.path().join("second"));
    fs::create_dir_all(&paths2.home).unwrap();
    let skill_dir = paths2.home.join(".claude").join("skills");
    fs::create_dir_all(&skill_dir).unwrap();
    let real_skill_dir = dir.path().join("real-skill-dir");
    fs::create_dir_all(&real_skill_dir).unwrap();
    symlink(
        &real_skill_dir,
        paths2.home.join(".claude").join("skills").join("cortex"),
    )
    .unwrap();
    let err = integration_apply(&paths2, "claude-code").unwrap_err();
    assert!(err.to_string().contains("symlink"), "{err}");
    assert!(!paths2.claude_config().exists());
}

#[test]
fn malformed_json_refused_untouched_for_claude_and_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    fs::create_dir_all(&paths.home).unwrap();
    let claude_cfg = paths.claude_config();
    let malformed = "{\n  \"mcpServers\": {\n";
    fs::write(&claude_cfg, malformed).unwrap();
    let err = integration_apply(&paths, "claude-code").unwrap_err();
    assert!(
        err.to_string().contains("malformed JSONC"),
        "unexpected error: {err}"
    );
    assert_eq!(fs::read_to_string(&claude_cfg).unwrap(), malformed);
    assert!(!paths.claude_skill_path().exists());
    assert!(integration_preview(&paths, "claude-code").is_err());

    let cursor_cfg = paths.cursor_config();
    fs::create_dir_all(cursor_cfg.parent().unwrap()).unwrap();
    fs::write(&cursor_cfg, "[1, 2, 3]\n").unwrap();
    let err = integration_apply(&paths, "cursor").unwrap_err();
    assert!(err.to_string().contains("JSON object"), "{err}");
    assert_eq!(fs::read_to_string(&cursor_cfg).unwrap(), "[1, 2, 3]\n");

    fs::write(&cursor_cfg, "{\n  // unterminated block\n  /* x\n").unwrap();
    let before = fs::read_to_string(&cursor_cfg).unwrap();
    assert!(integration_apply(&paths, "cursor").is_err());
    assert_eq!(fs::read_to_string(&cursor_cfg).unwrap(), before);

    // Conflicting non-object mcpServers is refused.
    fs::write(&cursor_cfg, "{\"mcpServers\": \"bad\"}\n").unwrap();
    let err = integration_apply(&paths, "cursor").unwrap_err();
    assert!(err.to_string().contains("not an object"), "{err}");
    assert_eq!(
        fs::read_to_string(&cursor_cfg).unwrap(),
        "{\"mcpServers\": \"bad\"}\n"
    );
}

#[cfg(unix)]
#[test]
fn cursor_symlink_config_refused_untouched() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let cfg = paths.cursor_config();
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    let real = dir.path().join("real-mcp.json");
    fs::write(&real, "{\"mcpServers\": {}}\n").unwrap();
    symlink(&real, &cfg).unwrap();
    let err = integration_apply(&paths, "cursor").unwrap_err();
    assert!(err.to_string().contains("symlink"), "{err}");
    assert_eq!(fs::read_to_string(&real).unwrap(), "{\"mcpServers\": {}}\n");
}

#[test]
fn cursor_jsonc_comments_trailing_commas_update_and_revoke() {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = test_paths(dir.path());
    paths.cortex_home_env = Some("/tmp/cortex home".to_string());
    let cfg = paths.cursor_config();
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    let original = "{\n  // top comment\n  \"url\": \"https://example.com/a//b/*c*/\", /* block comment */\n  \"mcpServers\": {\n    // existing server\n    \"github\": { \"command\": \"gh\", \"args\": [\"mcp\"], },\n  },\n}\n";
    fs::write(&cfg, original).unwrap();

    let preview = integration_preview(&paths, "cursor").unwrap();
    assert!(preview.config_exists);
    assert!(!preview.already_configured);
    assert!(preview.backup_will_be_created);
    assert!(preview.diff_preview.as_deref().unwrap().contains("cortex"));

    let outcome = integration_apply(&paths, "cursor").unwrap();
    assert!(outcome.changed);
    let backup = outcome.backup_path.expect("backup path");
    assert_eq!(fs::read_to_string(&backup).unwrap(), original);
    #[cfg(unix)]
    assert_eq!(mode(Path::new(&backup)), 0o600);

    let after = fs::read_to_string(&cfg).unwrap();
    assert!(after.contains("// top comment"));
    assert!(after.contains("/* block comment */"));
    assert!(after.contains("// existing server"));
    assert!(after.contains("https://example.com/a//b/*c*/"));
    assert!(after.contains("\"github\""));
    assert!(after.contains("\"cortex\""));
    assert!(after.contains("/tmp/cortex home"));
    assert_eq!(after.matches("\"cortex\"").count(), 1);

    // JSONC still validates through our parser via preview/idempotence.
    let after_preview = integration_preview(&paths, "cursor").unwrap();
    assert!(after_preview.already_configured);
    assert!(!after_preview.backup_will_be_created);
    let again = integration_apply(&paths, "cursor").unwrap();
    assert!(!again.changed);
    assert!(again.backup_path.is_none());

    // Updating an existing cortex entry replaces only its value (no duplicate).
    let custom = "{\n  // keep custom comment\n  \"mcpServers\": {\n    \"cortex\": { \"command\": \"old\", \"args\": [\"mcp\"] },\n    \"github\": { \"command\": \"gh\", \"args\": [\"mcp\"] }\n  }\n}\n";
    fs::write(&cfg, custom).unwrap();
    let updated = integration_apply(&paths, "cursor").unwrap();
    assert!(updated.changed);
    let text = fs::read_to_string(&cfg).unwrap();
    assert!(text.contains("// keep custom comment"));
    assert!(text.contains("\"github\""));
    assert!(text.contains("\"cortex\""));
    assert!(!text.contains("\"old\""));
    assert_eq!(text.matches("\"cortex\"").count(), 1);

    let revoked = integration_revoke(&paths, "cursor").unwrap();
    assert!(revoked.changed);
    assert!(revoked.backup_path.is_some());
    let revoked_text = fs::read_to_string(&cfg).unwrap();
    assert!(!revoked_text.contains("\"cortex\""));
    assert!(revoked_text.contains("// keep custom comment"));
    assert!(revoked_text.contains("\"github\""));
    let noop = integration_revoke(&paths, "cursor").unwrap();
    assert!(!noop.changed);
    assert!(noop.backup_path.is_none());
}

#[test]
fn codex_toml_apply_idempotent_revoke_and_preserve_content() {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = test_paths(dir.path());
    paths.cortex_home_env = Some("/tmp/cortex data".to_string());
    let cfg = paths.codex_config();
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    let original = "# top comment\nmodel = \"gpt-5\"  # inline comment\n\n[mcp_servers.other]\ncommand = \"other\"\nargs = [\"serve\"] # keep me\n\n[projects]\ntrust = true\n";
    fs::write(&cfg, original).unwrap();

    let preview = integration_preview(&paths, "codex").unwrap();
    assert!(preview.config_exists);
    assert!(!preview.already_configured);
    assert!(preview.backup_will_be_created);
    assert!(
        preview
            .diff_preview
            .as_deref()
            .unwrap_or("")
            .contains("mcp_servers.cortex")
    );

    let outcome = integration_apply(&paths, "codex").unwrap();
    assert!(outcome.changed);
    assert_eq!(outcome.target, "codex");
    let backup = outcome.backup_path.expect("backup path");
    assert_eq!(fs::read_to_string(&backup).unwrap(), original);
    #[cfg(unix)]
    {
        assert_eq!(mode(Path::new(&backup)), 0o600);
        assert_eq!(mode(&cfg), 0o600);
    }

    let after = fs::read_to_string(&cfg).unwrap();
    assert!(after.contains("# top comment"));
    assert!(after.contains("# inline comment"));
    assert!(after.contains("# keep me"));
    assert!(after.contains("[mcp_servers.other]"));
    assert!(after.contains("[projects]"));
    assert!(after.contains("[mcp_servers.cortex]"));
    assert!(after.contains("command = \"/nonexistent/cortex-integration-test\""));
    assert!(after.contains("args = [\"mcp\"]"));
    assert!(after.contains("env = { CORTEX_HOME = \"/tmp/cortex data\" }"));
    assert_eq!(after.matches("[mcp_servers.cortex]").count(), 1);

    let infos = integration_infos(&paths);
    let info = infos.iter().find(|i| i.target == "codex").unwrap();
    assert!(info.can_apply);
    assert!(info.configured);

    let after_preview = integration_preview(&paths, "codex").unwrap();
    assert!(after_preview.already_configured);
    assert!(!after_preview.backup_will_be_created);
    let again = integration_apply(&paths, "codex").unwrap();
    assert!(!again.changed);
    assert!(again.backup_path.is_none());
    assert_eq!(fs::read_to_string(&cfg).unwrap(), after);

    // An existing Cortex table is updated, not duplicated; keys Cortex does not
    // write are the user's.
    let custom = "# keep\n[mcp_servers.cortex]\ncommand = \"old\"\nargs = [\"mcp\"]\nenv = { PORT = 8080 }\nmodel = \"x\"\n\n[other]\nvalue = 1\n";
    fs::write(&cfg, custom).unwrap();
    let updated = integration_apply(&paths, "codex").unwrap();
    assert!(updated.changed);
    let text = fs::read_to_string(&cfg).unwrap();
    assert!(text.contains("# keep"));
    assert!(text.contains("[other]"));
    assert!(!text.contains("\"old\""));
    assert!(text.contains("model = \"x\""));
    assert!(text.contains("PORT = 8080"), "{text}");
    assert_eq!(text.matches("[mcp_servers.cortex]").count(), 1);

    let revoked = integration_revoke(&paths, "codex").unwrap();
    assert!(revoked.changed);
    assert!(revoked.backup_path.is_some());
    let revoked_text = fs::read_to_string(&cfg).unwrap();
    assert!(!revoked_text.contains("mcp_servers.cortex"));
    assert!(revoked_text.contains("# keep"));
    assert!(revoked_text.contains("[other]"));
    assert!(revoked_text.contains("value = 1"));
    let noop = integration_revoke(&paths, "codex").unwrap();
    assert!(!noop.changed);
    assert!(noop.backup_path.is_none());
}

#[test]
fn codex_malformed_and_conflicting_configs_refused_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let cfg = paths.codex_config();
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();

    let malformed = "model = \"gpt-5\"\n[broken\n";
    fs::write(&cfg, malformed).unwrap();
    let err = integration_apply(&paths, "codex").unwrap_err();
    assert!(err.to_string().contains("malformed TOML"), "{err}");
    assert_eq!(fs::read_to_string(&cfg).unwrap(), malformed);
    assert!(integration_preview(&paths, "codex").is_err());
    let err = integration_revoke(&paths, "codex").unwrap_err();
    assert!(err.to_string().contains("malformed TOML"), "{err}");
    assert_eq!(fs::read_to_string(&cfg).unwrap(), malformed);

    let conflict = "mcp_servers = \"bad\"\n";
    fs::write(&cfg, conflict).unwrap();
    let err = integration_apply(&paths, "codex").unwrap_err();
    assert!(err.to_string().contains("mcp_servers"), "{err}");
    assert_eq!(fs::read_to_string(&cfg).unwrap(), conflict);
    // No backup was created for a refused config.
    let baks = fs::read_dir(cfg.parent().unwrap())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".bak-cortex-"))
        .count();
    assert_eq!(baks, 0);

    let conflict2 = "[mcp_servers]\ncortex = \"bad\"\n";
    fs::write(&cfg, conflict2).unwrap();
    let err = integration_apply(&paths, "codex").unwrap_err();
    assert!(err.to_string().contains("cortex"), "{err}");
    assert_eq!(fs::read_to_string(&cfg).unwrap(), conflict2);

    let malformed_value = "number = [1, 2\n";
    fs::write(&cfg, malformed_value).unwrap();
    let err = integration_apply(&paths, "codex").unwrap_err();
    assert!(err.to_string().contains("TOML"), "{err}");
    assert_eq!(fs::read_to_string(&cfg).unwrap(), malformed_value);
}

#[test]
fn opencode_regression_apply_idempotent_revoke() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    fs::create_dir_all(paths.config_root.join("opencode")).unwrap();
    let cfg = paths.opencode_config();
    let original = "{\n  // keep opencode comment\n  \"model\": \"keep/me\"\n}\n";
    fs::write(&cfg, original).unwrap();

    let outcome = integration_apply(&paths, "opencode").unwrap();
    assert!(outcome.applied);
    assert!(outcome.changed);
    assert!(outcome.backup_path.is_some());
    let text = fs::read_to_string(&cfg).unwrap();
    assert!(text.contains("// keep opencode comment"));
    assert!(text.contains("\"cortex\""));
    assert!(!text.contains(".bak-cortex-"));
    assert!(paths.opencode_skill_path().exists());

    let again = integration_apply(&paths, "opencode").unwrap();
    assert!(!again.changed);
    assert!(again.backup_path.is_none());

    let revoked = integration_revoke_opencode(&paths).unwrap();
    assert!(revoked.changed);
    let after = fs::read_to_string(&cfg).unwrap();
    assert!(!after.contains("\"cortex\""));
    assert!(after.contains("// keep opencode comment"));
    assert!(!paths.opencode_skill_path().exists());
    let noop = integration_revoke(&paths, "opencode").unwrap();
    assert!(!noop.changed);

    // Modified OpenCode skill is preserved and reported.
    fs::write(cfg, "{\n  // keep\n}\n").unwrap();
    integration_apply(&paths, "opencode").unwrap();
    let skill = paths.opencode_skill_path();
    fs::write(&skill, "custom opencode skill\n").unwrap();
    let revoked = integration_revoke(&paths, "opencode").unwrap();
    assert!(revoked.changed);
    assert_eq!(
        fs::read_to_string(&skill).unwrap(),
        "custom opencode skill\n"
    );
    assert!(
        revoked
            .diff_summary
            .iter()
            .any(|s| s.contains("user-modified"))
    );
}

#[test]
fn instruction_block_merge_is_idempotent_and_preserves_user_content() {
    let block = managed_instruction_block();
    let (changed, out) =
        merge_instruction_text("# Team rules\n\nKeep this line.\n", &block).unwrap();
    assert!(changed);
    assert!(out.contains("# Team rules"));
    assert!(out.contains("Keep this line."));
    assert!(out.contains(INSTRUCTIONS_START));
    assert!(out.ends_with(&format!("{INSTRUCTIONS_END}\n")));
    let (again, out2) = merge_instruction_text(&out, &block).unwrap();
    assert!(!again, "second merge must be a no-op");
    assert_eq!(out, out2);

    let block2 = format!("{INSTRUCTIONS_START}\nREPLACED BODY\n{INSTRUCTIONS_END}");
    let (updated, out3) = merge_instruction_text(&out, &block2).unwrap();
    assert!(updated);
    assert!(out3.contains("REPLACED BODY"));
    assert!(out3.contains("# Team rules"));
    assert!(!out3.contains("Cortex project memory"));

    let (removed, cleaned) = remove_instruction_text(&out3).unwrap();
    assert!(removed);
    assert!(cleaned.contains("# Team rules"));
    assert!(!cleaned.contains(INSTRUCTIONS_START));
    let (removed_again, _) = remove_instruction_text(&cleaned).unwrap();
    assert!(!removed_again);

    assert!(
        merge_instruction_text("x\n<!-- cortex:instructions:start -->\n", &block).is_err(),
        "dangling start marker must be refused"
    );
    assert!(
        merge_instruction_text("x\n<!-- cortex:instructions:end -->\n", &block).is_err(),
        "dangling end marker must be refused"
    );
}

#[test]
fn apply_and_revoke_write_project_instruction_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = test_paths(dir.path());
    paths.cortex_home_env = Some(dir.path().join("cortex data").display().to_string());
    fs::create_dir_all(&paths.home).unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    paths.project_root = Some(ws.clone());
    fs::write(ws.join("AGENTS.md"), "# Team rules\n\nKeep this.\n").unwrap();

    let preview = integration_preview(&paths, "cursor").unwrap();
    assert!(
        preview
            .diff_summary
            .iter()
            .any(|s| s.contains("Update Cortex instructions block")),
        "{:?}",
        preview.diff_summary
    );

    let outcome = integration_apply(&paths, "cursor").unwrap();
    assert!(outcome.changed);
    let agents = fs::read_to_string(ws.join("AGENTS.md")).unwrap();
    assert!(agents.contains("# Team rules"));
    assert!(agents.contains("Keep this."));
    assert!(agents.contains(INSTRUCTIONS_START));
    let claude = fs::read_to_string(ws.join("CLAUDE.md")).unwrap();
    assert!(claude.contains(INSTRUCTIONS_START));
    assert!(claude.contains("record findings with `remember`"));
    let backups = fs::read_dir(&ws)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".bak-cortex-"))
        .count();
    assert!(backups >= 1, "existing AGENTS.md must be backed up");
    #[cfg(unix)]
    {
        assert_eq!(mode(&ws.join("AGENTS.md")), 0o644);
        assert_eq!(mode(&ws.join("CLAUDE.md")), 0o644);
    }

    // Idempotent second apply: no config or instruction rewrites.
    let before_agents = fs::read_to_string(ws.join("AGENTS.md")).unwrap();
    let again = integration_apply(&paths, "cursor").unwrap();
    assert!(!again.changed, "{again:?}");
    assert_eq!(
        fs::read_to_string(ws.join("AGENTS.md")).unwrap(),
        before_agents
    );

    let revoked = integration_revoke(&paths, "cursor").unwrap();
    assert!(revoked.changed);
    let agents = fs::read_to_string(ws.join("AGENTS.md")).unwrap();
    assert!(agents.contains("# Team rules"));
    assert!(!agents.contains(INSTRUCTIONS_START));
    assert!(!ws.join("CLAUDE.md").exists(), "block-only file is removed");
}

#[cfg(unix)]
#[test]
fn instruction_file_symlinks_are_refused_before_config_changes() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let mut paths = test_paths(dir.path());
    paths.cortex_home_env = Some(dir.path().join("cortex data").display().to_string());
    fs::create_dir_all(&paths.home).unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    let outside = dir.path().join("outside.md");
    fs::write(&outside, "do not touch\n").unwrap();
    symlink(&outside, ws.join("AGENTS.md")).unwrap();
    paths.project_root = Some(ws);
    let cfg = paths.cursor_config();
    let err = integration_apply(&paths, "cursor").unwrap_err();
    assert!(err.to_string().contains("symlink"), "{err}");
    assert!(
        !cfg.exists(),
        "config must not be written before preflight passes"
    );
    assert_eq!(fs::read_to_string(&outside).unwrap(), "do not touch\n");
}

#[test]
fn instruction_markers_refuse_duplicates_reversed_and_stray_end() {
    let block = managed_instruction_block();
    let duplicate = format!("{block}\n\n{block}\n");
    assert!(merge_instruction_text(&duplicate, &block).is_err());
    assert!(remove_instruction_text(&duplicate).is_err());
    let reversed = format!("{INSTRUCTIONS_END}\ntext\n{INSTRUCTIONS_START}\n");
    assert!(merge_instruction_text(&reversed, &block).is_err());
    assert!(remove_instruction_text(&reversed).is_err());
    let stray = format!("{INSTRUCTIONS_END}\n{block}\n");
    assert!(merge_instruction_text(&stray, &block).is_err());

    let single = format!("{INSTRUCTIONS_START}\nOLD\n{INSTRUCTIONS_END}");
    let after_only = format!("{single}\n# after\n");
    let (changed, cleaned) = remove_instruction_text(&after_only).unwrap();
    assert!(changed);
    assert_eq!(cleaned, "# after\n");
    let both = format!("# before\n\n{single}\n\n# after\n");
    let (_, cleaned) = remove_instruction_text(&both).unwrap();
    assert_eq!(cleaned, "# before\n\n# after\n");
}

#[test]
fn preview_reports_instruction_changes_and_backups() {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = test_paths(dir.path());
    paths.cortex_home_env = Some(dir.path().join("cortex data").display().to_string());
    fs::create_dir_all(&paths.home).unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    paths.project_root = Some(ws.clone());

    // First apply writes config + instructions; second preview is a no-op.
    integration_apply(&paths, "cursor").unwrap();
    let preview = integration_preview(&paths, "cursor").unwrap();
    assert!(preview.already_configured);
    assert!(!preview.backup_will_be_created);

    // Config unchanged, but missing CLAUDE.md is still pending work.
    fs::remove_file(ws.join("CLAUDE.md")).unwrap();
    let preview = integration_preview(&paths, "cursor").unwrap();
    assert!(
        !preview.already_configured,
        "preview must not claim already configured while instructions are missing"
    );
    assert!(!preview.backup_will_be_created);
    assert!(
        preview
            .diff_summary
            .iter()
            .any(|s| s.contains("Install Cortex instructions"))
    );

    // Existing user content in AGENTS.md will be backed up by apply.
    let current = fs::read_to_string(ws.join("AGENTS.md")).unwrap();
    fs::write(ws.join("AGENTS.md"), format!("# Team rules\n\n{current}")).unwrap();
    let preview = integration_preview(&paths, "cursor").unwrap();
    assert!(!preview.already_configured);
    // The existing block already matches; only CLAUDE.md is missing -> no backup.
    // Edit AGENTS.md's managed block body so apply must rewrite it with a backup.
    let stale = fs::read_to_string(ws.join("AGENTS.md"))
        .unwrap()
        .replace("Cortex project memory", "Cortex project memory (old)");
    fs::write(ws.join("AGENTS.md"), stale).unwrap();
    let preview = integration_preview(&paths, "cursor").unwrap();
    assert!(!preview.already_configured);
    assert!(preview.backup_will_be_created);
    assert!(
        preview
            .diff_summary
            .iter()
            .any(|s| s.contains("Update Cortex instructions block"))
    );
}

#[cfg(unix)]
#[test]
fn preview_refuses_symlinked_instruction_file() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let mut paths = test_paths(dir.path());
    fs::create_dir_all(&paths.home).unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    let outside = dir.path().join("outside.md");
    fs::write(&outside, "keep\n").unwrap();
    symlink(&outside, ws.join("AGENTS.md")).unwrap();
    paths.project_root = Some(ws);
    let err = integration_preview(&paths, "cursor").unwrap_err();
    assert!(err.to_string().contains("symlink"), "{err}");
    assert_eq!(fs::read_to_string(&outside).unwrap(), "keep\n");
}

#[test]
fn apply_rolls_back_config_and_skill_when_instruction_lock_fails() {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = test_paths(dir.path());
    paths.cortex_home_env = Some(dir.path().join("cortex data").display().to_string());
    fs::create_dir_all(&paths.home).unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    paths.project_root = Some(ws.clone());
    let cfg = paths.claude_config();
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    let original = "{\n  \"numStartups\": 7,\n  \"mcpServers\": {\n    \"other\": { \"command\": \"other\", \"args\": [] }\n  }\n}\n";
    fs::write(&cfg, original).unwrap();
    // Fresh instruction lock simulates another integrate holding the lock.
    fs::write(ws.join(".cortex-instructions.lock"), "12345\n").unwrap();
    let err = integration_apply(&paths, "claude-code").unwrap_err();
    assert!(
        err.to_string().contains("another cortex integrate"),
        "{err}"
    );
    assert_eq!(
        fs::read_to_string(&cfg).unwrap(),
        original,
        "config must be restored when instruction apply fails"
    );
    assert!(
        !paths.claude_skill_path().exists(),
        "newly written skill must be removed on rollback"
    );
    assert!(!ws.join("AGENTS.md").exists());
    assert!(!ws.join("CLAUDE.md").exists());
}

#[test]
fn settings_the_user_added_to_the_cortex_entry_stay() {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = test_paths(dir.path());
    fs::create_dir_all(paths.cursor_config().parent().unwrap()).unwrap();
    fs::create_dir_all(paths.codex_config().parent().unwrap()).unwrap();
    fs::write(
        paths.cursor_config(),
        r#"{"mcpServers":{"cortex":{"command":"/old/cortex","args":["mcp"],"disabled":true,"env":{"CORTEX_HOME":"/old","HTTP_PROXY":"http://p"}}}}"#,
    )
    .unwrap();
    fs::write(
        paths.codex_config(),
        "[mcp_servers.cortex]\ncommand = \"/old/cortex\"\nargs = [\"mcp\"]\nstartup_timeout_sec = 30 # slow disk\n\n[mcp_servers.cortex.env]\nCORTEX_HOME = \"/old\"\nHTTP_PROXY = \"http://p\"\n\n[mcp_servers.cortex.tools.search]\napproval_mode = \"approve\"\n\n[other]\nx = 1\n",
    )
    .unwrap();
    for home in [Some("/data".to_string()), None] {
        paths.cortex_home_env = home.clone();
        for host in ["cursor", "codex"] {
            assert!(integration_apply(&paths, host).unwrap().changed);
            assert!(!integration_apply(&paths, host).unwrap().changed);
        }
        let entry = read_json(&paths.cursor_config())["mcpServers"]["cortex"].clone();
        assert_eq!(entry["command"], "/nonexistent/cortex-integration-test");
        assert_eq!(entry["disabled"], true);
        assert_eq!(entry["env"]["HTTP_PROXY"], "http://p");
        assert_eq!(entry["env"]["CORTEX_HOME"].as_str(), home.as_deref());
        let toml = fs::read_to_string(paths.codex_config()).unwrap();
        assert!(!toml.contains("/old"), "{toml}");
        assert!(
            toml.contains("startup_timeout_sec = 30 # slow disk"),
            "{toml}"
        );
        assert!(toml.contains("HTTP_PROXY = \"http://p\""), "{toml}");
        assert!(toml.contains("[mcp_servers.cortex.tools.search]\napproval_mode = \"approve\""));
        assert!(toml.contains("[other]\nx = 1"), "{toml}");
        assert_eq!(toml.contains("CORTEX_HOME"), home.is_some(), "{toml}");
    }
}

#[test]
fn comments_around_a_config_survive_and_odd_escapes_are_errors() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    fs::create_dir_all(paths.cursor_config().parent().unwrap()).unwrap();
    fs::create_dir_all(paths.codex_config().parent().unwrap()).unwrap();
    fs::write(paths.cursor_config(), "// my servers\n{}\n// end\n").unwrap();
    integration_apply(&paths, "cursor").unwrap();
    integration_revoke(&paths, "cursor").unwrap();
    let left = fs::read_to_string(paths.cursor_config()).unwrap();
    assert_eq!(left, "// my servers\n{}\n// end\n");

    fs::write(paths.codex_config(), "x = \"\\uİ€\"\n").unwrap();
    let error = integration_apply(&paths, "codex").unwrap_err().to_string();
    assert!(error.contains("invalid unicode escape"), "{error}");
}

use std::fs;
use std::path::Path;

use cortex_core::integrations::{
    IntegrationPaths, SKILL_MD, integration_apply, integration_infos, integration_preview,
    integration_revoke, integration_revoke_opencode,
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

    // Existing different Cortex table is replaced, not duplicated.
    let custom = "# keep\n[mcp_servers.cortex]\ncommand = \"old\"\nargs = [\"mcp\"]\nmodel = \"x\"\n\n[other]\nvalue = 1\n";
    fs::write(&cfg, custom).unwrap();
    let updated = integration_apply(&paths, "codex").unwrap();
    assert!(updated.changed);
    let text = fs::read_to_string(&cfg).unwrap();
    assert!(text.contains("# keep"));
    assert!(text.contains("[other]"));
    assert!(!text.contains("\"old\""));
    assert!(!text.contains("model = \"x\""));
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

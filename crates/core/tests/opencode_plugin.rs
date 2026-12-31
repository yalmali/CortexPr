use std::fs;
use std::path::PathBuf;
use std::process::Command;

use cortex_core::config::CorePaths;
use cortex_core::integrations::IntegrationPaths;
use cortex_core::model::RememberInput;
use cortex_core::opencode_plugin::{
    OPENCODE_PLUGIN_SHA256, OPENCODE_PLUGIN_SOURCE, OPENCODE_PLUGIN_VERSION,
    install_opencode_plugin, installed_plugin_status, opencode_plugin_dir, remove_opencode_plugin,
    sha256_hex, verify_embedded_plugin,
};
use cortex_core::rolling::{RollChunkInput, RollDecisionInput};
use cortex_core::store::Store;

fn repo_plugin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins/opencode/cortex/index.js")
}

#[test]
fn embedded_plugin_is_hash_pinned_and_installs_privately() {
    verify_embedded_plugin().unwrap();
    assert_eq!(OPENCODE_PLUGIN_VERSION, "0.4.0");
    assert_eq!(
        sha256_hex(OPENCODE_PLUGIN_SOURCE.as_bytes()),
        OPENCODE_PLUGIN_SHA256
    );
    let disk = fs::read(repo_plugin_path()).unwrap();
    assert_eq!(
        sha256_hex(&disk),
        OPENCODE_PLUGIN_SHA256,
        "repo plugin source and embedded source diverged"
    );
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(repo_plugin_path().with_file_name("manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["sha256"], OPENCODE_PLUGIN_SHA256);
    assert_eq!(manifest["version"], OPENCODE_PLUGIN_VERSION);

    let dir = tempfile::tempdir().unwrap();
    let paths = IntegrationPaths::custom(dir.path().join("config"), dir.path().join("home"));
    let out = install_opencode_plugin(&paths).unwrap();
    assert!(out.installed);
    let plugin_dir = opencode_plugin_dir(&paths);
    let entry = plugin_dir.join("index.js");
    let manifest = plugin_dir.join("manifest.json");
    assert!(entry.is_file());
    assert!(manifest.is_file());
    assert_eq!(
        sha256_hex(&fs::read(&entry).unwrap()),
        OPENCODE_PLUGIN_SHA256
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&entry).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode & 0o077,
            0,
            "plugin file must be private 0600, got {mode:o}"
        );
    }
    // Idempotent reinstall.
    let again = install_opencode_plugin(&paths).unwrap();
    assert!(again.installed);

    // Symlinked plugin directory is refused.
    let dir2 = tempfile::tempdir().unwrap();
    let paths2 = IntegrationPaths::custom(dir2.path().join("config"), dir2.path().join("home"));
    let target = dir2.path().join("real-plugins");
    fs::create_dir_all(&target).unwrap();
    let parent = paths2.opencode_config_dir().join("plugins");
    fs::create_dir_all(&parent).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target, parent.join("cortex")).unwrap();
        assert!(install_opencode_plugin(&paths2).is_err());
    }

    // A copy that was changed by hand is neither replaced nor deleted.
    let shipped = fs::read(&entry).unwrap();
    fs::write(&entry, "// my own version").unwrap();
    assert!(install_opencode_plugin(&paths).is_err());
    assert!(remove_opencode_plugin(&paths).is_err());
    assert_eq!(fs::read_to_string(&entry).unwrap(), "// my own version");
    fs::write(&entry, shipped).unwrap();

    // A folder that holds only somebody else's manifest is theirs as well.
    let dir3 = tempfile::tempdir().unwrap();
    let paths3 = IntegrationPaths::custom(dir3.path().join("config"), dir3.path().join("home"));
    let theirs = paths3.opencode_config_dir().join("plugins/cortex");
    fs::create_dir_all(&theirs).unwrap();
    fs::write(theirs.join("manifest.json"), r#"{"id":"other"}"#).unwrap();
    assert!(install_opencode_plugin(&paths3).is_err());
    assert!(remove_opencode_plugin(&paths3).is_err());
    assert!(theirs.join("manifest.json").exists());

    let removed = remove_opencode_plugin(&paths).unwrap();
    assert!(!removed.installed);
    assert!(!entry.exists());
    assert!(!manifest.exists());
}

#[test]
fn remove_takes_the_same_lock_even_before_the_plugin_dir_exists() {
    use cortex_core::integrations::acquire_lock;

    let dir = tempfile::tempdir().unwrap();
    let paths = IntegrationPaths::custom(dir.path().join("config"), dir.path().join("home"));
    let parent = paths.opencode_config_dir().join("plugins");
    fs::create_dir_all(&parent).unwrap();
    let lock = acquire_lock(&parent).unwrap();
    assert!(remove_opencode_plugin(&paths).is_err());
    drop(lock);
    assert!(!remove_opencode_plugin(&paths).unwrap().installed);
}

fn plugin_runtime() -> Option<PathBuf> {
    let home = cortex_core::config::home_dir();
    for candidate in [
        PathBuf::from("bun"),
        PathBuf::from("bun.exe"),
        home.join(".bun").join("bin").join("bun"),
        home.join(".bun").join("bin").join("bun.exe"),
    ] {
        if Command::new(&candidate)
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            return Some(candidate);
        }
    }
    // Node with node:sqlite (plugin fallback): lets Windows/CI run the same
    // scripted harness without requiring Bun on PATH.
    if Command::new("node")
        .args([
            "-e",
            "import('node:sqlite').then(()=>process.exit(0),()=>process.exit(1))",
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        return Some(PathBuf::from("node"));
    }
    None
}

#[test]
fn scripted_opencode_plugin_hooks_survive_compaction_hint_failure_and_fail_open() {
    let Some(runtime) = plugin_runtime() else {
        assert!(std::env::var_os("CI").is_none(), "CI must run this harness");
        eprintln!("skipping scripted plugin harness: bun or node with node:sqlite not installed");
        return;
    };
    let harness = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/opencode_plugin_harness.mjs");
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(ws.join("src/main.rs"), "fn main() {}\n").unwrap();
    let data = dir.path().join("data");
    let store = Store::open(&CorePaths::new(&data)).unwrap();
    let project = store.ensure_project_at(&ws).unwrap();
    store.set_setting_str("rolling.enabled", "true").unwrap();
    store
        .roll_append(
            &project.id,
            "work",
            &[RollChunkInput {
                kind: Some("note".into()),
                text: "bootstrap".into(),
            }],
        )
        .unwrap();
    store
        .roll_decide(
            &project.id,
            "work",
            &RollDecisionInput {
                key: Some("storage".into()),
                text: "Use SQLite WAL for local storage".into(),
                supersedes: vec![],
                expected_active: Some("none".into()),
            },
        )
        .unwrap();
    store
        .remember(
            &project.id,
            RememberInput {
                kind: Some("decision".into()),
                title: "Keep plugin fail-open".into(),
                content: "Plugin hooks must never break the host.".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let first_cp = store
        .create_checkpoint(&project.id, Some("first"), "manual")
        .unwrap();
    let _ = first_cp;
    // A later checkpoint must be the one the plugin reports.
    std::thread::sleep(std::time::Duration::from_millis(2));
    fs::write(ws.join("src/main.rs"), "fn main() { let _ = 1; }\n").unwrap();
    let latest_cp = store
        .create_checkpoint(&project.id, Some("latest"), "manual")
        .unwrap();
    let plugin_path =
        cortex_core::config::strip_verbatim_prefix(repo_plugin_path().canonicalize().unwrap());
    let ws_canon = cortex_core::config::strip_verbatim_prefix(ws.canonicalize().unwrap());
    let output = Command::new(&runtime)
        .arg(&harness)
        .env("CORTEX_HOME", &data)
        .env("CORTEX_PROJECT_DIR", &ws_canon)
        .env("PLUGIN_PATH", &plugin_path)
        .env("EXPECT_DECISION", "Use SQLite WAL for local storage")
        .env("EXPECT_CHECKPOINT", &latest_cp.id)
        .output()
        .expect("run bun harness");
    assert!(
        output.status.success(),
        "plugin harness failed ({}): stdout={} stderr={}",
        runtime.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let line = String::from_utf8_lossy(&output.stdout);
    let report: serde_json::Value = serde_json::from_str(line.lines().last().unwrap())
        .unwrap_or_else(|e| panic!("bad harness JSON ({e}): {line}"));
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["plugin_version"], OPENCODE_PLUGIN_VERSION);
    assert!(
        report["card_tokens_est"].as_u64().unwrap_or(999) <= 100,
        "{report}"
    );
    assert!(
        report["p95_ms"].as_f64().unwrap_or(999.0) < 150.0,
        "hook p95 too slow: {report}"
    );
    assert_eq!(report["hints"], 1, "cooldown must suppress duplicate hints");
    assert_eq!(report["fail_open_ok"], true);
    assert_eq!(report["puts"].as_array().unwrap().len(), 2);
}

#[test]
fn installed_plugin_status_absent_ok_tampered_partial() {
    let dir = tempfile::tempdir().unwrap();
    let paths = IntegrationPaths::custom(dir.path().join("config"), dir.path().join("home"));

    // Absent: nothing installed yet.
    let s = installed_plugin_status(&paths);
    assert_eq!(s.state, "absent", "{s:?}");
    assert_eq!(s.found_sha256, None);

    // OK: after the pinned install.
    install_opencode_plugin(&paths).unwrap();
    let s = installed_plugin_status(&paths);
    assert_eq!(s.state, "ok", "{s:?}");
    assert_eq!(s.found_sha256.as_deref(), Some(OPENCODE_PLUGIN_SHA256));

    // Tampered: content edited after install.
    let entry = opencode_plugin_dir(&paths).join("index.js");
    let mut bytes = fs::read(&entry).unwrap();
    bytes.push(b'\n');
    fs::write(&entry, &bytes).unwrap();
    let s = installed_plugin_status(&paths);
    assert_eq!(s.state, "tampered", "{s:?}");
    let found = s.found_sha256.clone().unwrap();
    assert_ne!(found, OPENCODE_PLUGIN_SHA256.to_string());
    assert_eq!(found.len(), 64, "hash output must be bounded hex");

    // Tampered: entry replaced by a symlink to the pinned source (Unix) or by
    // a non-regular file (Windows has no portable unprivileged symlink).
    fs::remove_file(&entry).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../plugins/opencode/cortex/index.js"),
            &entry,
        )
        .unwrap();
        let s = installed_plugin_status(&paths);
        assert_eq!(s.state, "tampered", "{s:?}");
        fs::remove_file(&entry).unwrap();
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(&entry).unwrap();
        let s = installed_plugin_status(&paths);
        assert_eq!(s.state, "tampered", "{s:?}");
        fs::remove_dir(&entry).unwrap();
    }

    // Partial: manifest removed while the entry is intact again.
    let twin = dir.path().join("linked.js");
    fs::write(&twin, OPENCODE_PLUGIN_SOURCE).unwrap();
    fs::hard_link(&twin, &entry).unwrap();
    assert_eq!(installed_plugin_status(&paths).state, "tampered");
    fs::remove_file(&entry).unwrap();
    install_opencode_plugin(&paths).unwrap();
    fs::remove_file(opencode_plugin_dir(&paths).join("manifest.json")).unwrap();
    let s = installed_plugin_status(&paths);
    assert_eq!(s.state, "partial", "{s:?}");
}

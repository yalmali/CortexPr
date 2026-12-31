//! P1-7 desktop release gate: handler list == commands.txt == AppManifest ==
//! capability == docs count, version/icon sync, freezePrototype/devCsp and
//! zero-telemetry/egress static checks.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn read(rel: &str) -> String {
    fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

#[test]
fn handler_list_manifest_capability_and_docs_are_synced() {
    let commands_txt: Vec<String> = read("crates/gui/commands.txt")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    assert_eq!(commands_txt.len(), 67, "expected 67 Tauri commands");

    let lib = read("crates/gui/src/lib.rs");
    let start = lib
        .find("generate_handler![")
        .expect("generate_handler! macro");
    let end = lib[start..].find(']').expect("generate_handler closer") + start;
    let handler_list: Vec<String> = lib[start + "generate_handler![".len()..end]
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    assert_eq!(
        handler_list, commands_txt,
        "generate_handler! drift from commands.txt"
    );

    let build_rs = read("crates/gui/build.rs");
    assert!(
        build_rs.contains("AppManifest::new().commands(commands)")
            && build_rs.contains("include_str!(\"commands.txt\")"),
        "build.rs must pass the commands.txt manifest to AppManifest"
    );

    let cap: serde_json::Value =
        serde_json::from_str(&read("crates/gui/capabilities/default.json")).unwrap();
    let raw_permissions = cap["permissions"].as_array().expect("permissions array");
    let permissions: BTreeSet<String> = raw_permissions
        .iter()
        .filter_map(|p| p.as_str())
        .filter_map(|p| p.strip_prefix("allow-"))
        .map(|p| p.replace('-', "_"))
        .collect();
    let allow_count = raw_permissions
        .iter()
        .filter_map(|p| p.as_str())
        .filter(|p| p.starts_with("allow-"))
        .count();
    assert_eq!(
        allow_count,
        permissions.len(),
        "duplicate allow-* permission in capability"
    );
    let expected: BTreeSet<String> = commands_txt.iter().cloned().collect();
    assert_eq!(permissions, expected, "capability allow-* list drift");
    assert!(
        raw_permissions
            .iter()
            .any(|p| p.as_str() == Some("core:default"))
    );

    // Docs count gate is shared with docs_truth.rs; also verify each doc
    // mentions the current number.
    for doc in [
        "docs/ARCHITECTURE.md",
        "docs/SECURITY.md",
        "docs/ROADMAP.md",
    ] {
        let text = read(doc);
        assert!(text.contains("67"), "{doc} missing 67 command count");
    }
}

#[test]
fn tauri_security_config_versions_icons_and_updater_gate() {
    let conf: serde_json::Value =
        serde_json::from_str(&read("crates/gui/tauri.conf.json")).unwrap();
    assert_eq!(conf["version"].as_str(), Some("0.1.0"));
    assert_eq!(conf["app"]["security"]["freezePrototype"], true);
    let csp = conf["app"]["security"]["csp"].as_str().unwrap_or("");
    let dev_csp = conf["app"]["security"]["devCsp"].as_str().unwrap_or("");
    assert!(!csp.is_empty() && !dev_csp.is_empty());
    assert_ne!(csp, dev_csp, "devCsp must be a separate development CSP");
    assert!(dev_csp.contains("localhost:1420"));
    assert!(
        !csp.contains("'unsafe-eval'"),
        "prod CSP must not allow eval"
    );
    assert_eq!(
        conf["bundle"]["active"], false,
        "packaging remains gated (P2)"
    );
    assert_eq!(conf["bundle"]["createUpdaterArtifacts"], false);

    // Version sync across workspace, GUI, desktop frontend.
    let workspace = read("Cargo.toml");
    assert!(workspace.contains("version = \"0.1.0\""));
    let package: serde_json::Value =
        serde_json::from_str(&read("apps/desktop/package.json")).unwrap();
    assert_eq!(package["version"].as_str(), Some("0.1.0"));
    let gui_cargo = read("crates/gui/Cargo.toml");
    assert!(gui_cargo.contains("version.workspace = true"));

    for icon in [
        "crates/gui/icons/32x32.png",
        "crates/gui/icons/128x128.png",
        "crates/gui/icons/128x128@2x.png",
        "crates/gui/icons/icon.png",
        "crates/gui/icons/icon.ico",
    ] {
        let meta = fs::metadata(repo_root().join(icon)).unwrap_or_else(|e| panic!("{icon}: {e}"));
        assert!(meta.len() > 100, "{icon} is empty");
    }

    // Updater and dangerous host plugins must not be present.
    for rel in [
        "Cargo.toml",
        "crates/gui/Cargo.toml",
        "crates/core/Cargo.toml",
    ] {
        let cargo = read(rel);
        for banned in [
            "tauri-plugin-updater",
            "tauri-plugin-http",
            "tauri-plugin-shell",
            "reqwest",
            "ureq",
            "hyper",
        ] {
            assert!(!cargo.contains(banned), "{banned} found in {rel}");
        }
    }
}

static EGRESS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(
        r"\bfetch\s*\(|XMLHttpRequest|\bWebSocket\b|EventSource|sendBeacon|url\(\s*.?https?:|@import",
    )
    .unwrap()
});

#[test]
fn zero_telemetry_and_zero_egress_static_gate() {
    // Frontend source must not contain network/telemetry primitives.
    let src_dir = repo_root().join("apps/desktop/src");
    let mut checked = 0usize;
    fn walk(dir: &std::path::Path, checked: &mut usize) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            // A link could lead around in a circle.
            if entry.file_type().unwrap().is_dir() {
                walk(&path, checked);
            } else if matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("ts" | "tsx" | "js" | "jsx" | "css" | "html")
            ) {
                let text = fs::read_to_string(&path).unwrap();
                let found = EGRESS.find(&text).map(|m| m.as_str());
                assert_eq!(found, None, "in {}", path.display());
                *checked += 1;
            }
        }
    }
    walk(&src_dir, &mut checked);
    assert!(checked >= 10, "expected frontend sources to be scanned");

    // GUI backend registers no Tauri plugins (only core IPC + allow-* commands).
    let gui_lib = read("crates/gui/src/lib.rs");
    assert!(
        !gui_lib.contains(".plugin("),
        "unexpected Tauri plugin registration"
    );

    // OpenCode plugin has no network/shell primitives.
    let plugin = read("plugins/opencode/cortex/index.js");
    for banned in [
        "fetch(",
        "XMLHttpRequest",
        "WebSocket",
        "child_process",
        "Bun.spawn",
    ] {
        assert!(!plugin.contains(banned), "plugin contains {banned}");
    }
}

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use cortex_core::config::CorePaths;
use cortex_core::integrations::opencode_mcp_entry;
use cortex_core::store::Store;
use serde_json::{Value, json};

struct Isolated {
    _dir: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    repo_a: PathBuf,
    repo_b: PathBuf,
    other: PathBuf,
    cli: PathBuf,
}

fn isolated() -> Isolated {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let home = root.join("home");
    let data = root.join("data");
    let repo_a = root.join("repo-a");
    let repo_b = root.join("repo-b");
    let other = root.join("other-cwd");
    for p in [&home, &repo_a, &repo_b, &other] {
        fs::create_dir_all(p).unwrap();
    }
    let cli = canonical_clean(Path::new(env!("CARGO_BIN_EXE_cortex")));
    Isolated {
        _dir: dir,
        home,
        data,
        repo_a,
        repo_b,
        other,
        cli,
    }
}

fn run_cli_with_path(iso: &Isolated, cwd: &Path, args: &[&str], path: &str) -> Output {
    Command::new(&iso.cli)
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", path)
        .env("HOME", &iso.home)
        .env("XDG_CONFIG_HOME", iso.home.join(".config"))
        .env("XDG_DATA_HOME", iso.home.join(".local/share"))
        .env("CORTEX_HOME", &iso.data)
        .env("CORTEX_MCP_ARGS", "--evil-cli-arg")
        .output()
        .expect("run cortex cli")
}

fn run_cli(iso: &Isolated, cwd: &Path, args: &[&str]) -> Output {
    Command::new(&iso.cli)
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &iso.home)
        .env("XDG_CONFIG_HOME", iso.home.join(".config"))
        .env("XDG_DATA_HOME", iso.home.join(".local/share"))
        .env("CORTEX_HOME", &iso.data)
        .env("CORTEX_MCP_ARGS", "--evil-cli-arg")
        .output()
        .expect("run cortex cli")
}

/// Canonical path without the Windows verbatim prefix (`\\?\`), matching the
/// plain form written into host config files.
fn strip_verbatim(p: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest.to_string());
        }
    }
    p
}

fn canonical_clean(path: &Path) -> PathBuf {
    strip_verbatim(path.canonicalize().unwrap())
}

fn parse_json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "invalid JSON ({e}): stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn entry_from_config(repo: &Path) -> Value {
    let text = fs::read_to_string(repo.join(".opencode/opencode.jsonc")).expect("project config");
    opencode_mcp_entry(&text, "cortex").expect("cortex mcp entry")
}

fn mcp_session(
    command: &[String],
    cwd: &Path,
    env_home: &Path,
    env_data: &Path,
    requests: &[Value],
) -> Vec<Value> {
    let mut child = Command::new(&command[0])
        .args(&command[1..])
        .current_dir(cwd)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", env_home)
        .env("XDG_CONFIG_HOME", env_home.join(".config"))
        .env("CORTEX_HOME", env_data)
        .env("CORTEX_MCP_ARGS", "--evil-cli-arg")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn configured cortex mcp");
    {
        let stdin = child.stdin.as_mut().unwrap();
        for req in requests {
            writeln!(stdin, "{}", req).unwrap();
        }
    }
    let out = child.wait_with_output().expect("mcp session");
    assert!(
        out.status.success(),
        "mcp exited {:?}: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).expect("json-rpc line"))
        .collect()
}

#[test]
fn integrate_opencode_is_project_scoped_absolute_and_self_tested() {
    let iso = isolated();
    let out = run_cli(
        &iso,
        &iso.repo_a,
        &["integrate", "opencode", "--apply", "--json"],
    );
    assert!(
        out.status.success(),
        "apply failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let applied = parse_json(&out);
    assert_eq!(applied["applied"], true, "{applied}");
    assert_eq!(applied["selfTest"]["ok"], true, "{applied}");
    assert!(
        applied["selfTest"]["tools"].as_u64().unwrap_or(0) >= 8,
        "{applied}"
    );
    let config_path = applied["configPath"].as_str().unwrap();
    let repo_a_canon = canonical_clean(&iso.repo_a);
    assert!(
        Path::new(config_path).starts_with(&repo_a_canon),
        "config must be project-scoped: {config_path}"
    );

    let entry = entry_from_config(&iso.repo_a);
    let command = entry["command"].as_array().unwrap();
    let cmd0 = command[0].as_str().unwrap();
    assert_eq!(
        canonical_clean(Path::new(cmd0)),
        iso.cli,
        "command[0] must be the absolute cortex binary: {:?}",
        command
    );
    assert_eq!(command[1], "mcp");
    let args: Vec<&str> = command.iter().map(|v| v.as_str().unwrap()).collect();
    let i = args
        .iter()
        .position(|a| *a == "--project-dir")
        .expect("--project-dir");
    assert_eq!(canonical_clean(Path::new(args[i + 1])), repo_a_canon);
    assert!(
        !args.contains(&"--evil-cli-arg"),
        "CORTEX_MCP_ARGS must not be honoured: {args:?}"
    );
    let configured_home = entry["environment"]["CORTEX_HOME"]
        .as_str()
        .expect("CORTEX_HOME string");
    assert_eq!(
        canonical_clean(Path::new(configured_home)),
        canonical_clean(&iso.data),
        "CORTEX_HOME must point at the isolated data dir (Windows short vs long path forms are equivalent)"
    );
    assert!(
        iso.repo_a
            .join(".opencode/skills/cortex/SKILL.md")
            .is_file()
    );
    assert!(
        !iso.home.join(".config/opencode/opencode.jsonc").exists(),
        "global config must stay untouched for project-scoped apply"
    );

    // A second repo gets its own binding without fighting the first one.
    let out_b = run_cli(
        &iso,
        &iso.repo_b,
        &["integrate", "opencode", "--apply", "--json"],
    );
    assert!(
        out_b.status.success(),
        "{}",
        String::from_utf8_lossy(&out_b.stderr)
    );
    let entry_b = entry_from_config(&iso.repo_b);
    let cmd_b = entry_b["command"].as_array().unwrap();
    let args_b: Vec<&str> = cmd_b.iter().map(|v| v.as_str().unwrap()).collect();
    let j = args_b.iter().position(|a| *a == "--project-dir").unwrap();
    assert_eq!(
        canonical_clean(Path::new(args_b[j + 1])),
        canonical_clean(&iso.repo_b)
    );
    // Repo A entry is unchanged.
    assert_eq!(entry, entry_from_config(&iso.repo_a));

    // Spawn the configured command from a wrong cwd: initialize shows a
    // warning, writes go to the bound repo project, tools appear.
    let config_cmd: Vec<String> = command
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    let responses = mcp_session(
        &config_cmd,
        &iso.other,
        &iso.home,
        &iso.data,
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"remember","arguments":{"kind":"fact","title":"Wrong cwd note","content":"Bound project writes from wrong host cwd."}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"context_pack","arguments":{"task":"wrong cwd bound project","budget_tokens":400}}}),
        ],
    );
    let init = responses.iter().find(|r| r["id"] == 1).unwrap();
    let instructions = init["result"]["instructions"].as_str().unwrap_or("");
    assert!(
        instructions.contains("differs from the bound project root"),
        "wrong-cwd session must warn: {instructions}"
    );
    let list = responses.iter().find(|r| r["id"] == 2).unwrap();
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"context_pack"), "{names:?}");
    let remember = responses.iter().find(|r| r["id"] == 3).unwrap();
    assert_eq!(remember["result"]["isError"], false, "{remember}");
    let pack = responses.iter().find(|r| r["id"] == 4).unwrap();
    assert_eq!(pack["result"]["isError"], false, "{pack}");

    // The bound repo project received the write + pack.
    let store = Store::open(&CorePaths::new(&iso.data)).unwrap();
    let projects = store.list_projects().unwrap();
    let repo_project = projects
        .iter()
        .find(|p| {
            p.root_path
                .as_deref()
                .map(|r| {
                    Path::new(r).canonicalize().ok().map(strip_verbatim)
                        == Some(repo_a_canon.clone())
                })
                .unwrap_or(false)
        })
        .expect("repo-a project registered");
    let stats = store.stats(&repo_project.id).unwrap();
    assert_eq!(stats.total_nodes, 1, "{stats:?}");
    assert_eq!(stats.context_packs, 1, "{stats:?}");
    assert!(
        stats.context_tokens_naive > 0,
        "pack recorded on bound project"
    );
}

/// A host that starts `cortex mcp` in a subfolder means the repository.
#[test]
fn unbound_server_uses_the_repository_around_the_folder() {
    let iso = isolated();
    let sub = iso.repo_a.join("src/deep");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::create_dir_all(iso.repo_a.join(".git")).unwrap();
    let cmd = [iso.cli.to_string_lossy().to_string(), "mcp".to_string()];
    for dir in [&sub, &iso.repo_b] {
        let replies = mcp_session(
            &cmd,
            dir,
            &iso.home,
            &iso.data,
            &[
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
            ],
        );
        let text = replies[0]["result"]["instructions"].as_str().unwrap();
        assert!(!text.contains("differs from the bound"), "{text}");
    }
    let store = Store::open(&CorePaths::new(&iso.data)).unwrap();
    let mut roots: Vec<_> = store
        .list_projects()
        .unwrap()
        .into_iter()
        .map(|p| strip_verbatim(Path::new(&p.root_path.unwrap()).canonicalize().unwrap()))
        .collect();
    roots.sort();
    let mut want = vec![canonical_clean(&iso.repo_a), canonical_clean(&iso.repo_b)];
    want.sort();
    assert_eq!(roots, want);
}

#[test]
fn a_command_in_a_subfolder_uses_the_repository_around_it() {
    let iso = isolated();
    let sub = iso.repo_a.join("src/deep");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::create_dir_all(iso.repo_a.join(".git")).unwrap();
    let out = run_cli(&iso, &sub, &["lint"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let store = Store::open(&CorePaths::new(&iso.data)).unwrap();
    let projects = store.list_projects().unwrap();
    assert_eq!(projects.len(), 1);
    let root = projects[0].root_path.as_ref().unwrap();
    assert_eq!(
        strip_verbatim(Path::new(root).canonicalize().unwrap()),
        canonical_clean(&iso.repo_a)
    );
}

#[test]
fn doctor_reports_desktop_webkit_and_bwrap_sandbox_state() {
    let iso = isolated();
    let out = run_cli(&iso, &iso.repo_a, &["doctor", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc = parse_json(&out);
    assert!(doc["desktop"].is_object(), "{doc}");
    let note = doc["desktop"]["sandboxNote"].as_str().unwrap_or("");
    if cfg!(windows) {
        assert!(note.contains("WebView2"), "{doc}");
        assert_eq!(doc["desktop"]["bwrapAvailable"], false, "{doc}");
    } else if cfg!(target_os = "macos") {
        assert!(note.contains("WKWebView"), "{doc}");
        assert_eq!(doc["desktop"]["bwrapAvailable"], false, "{doc}");
        assert!(doc["desktop"]["webkitGtkVersion"].is_null(), "{doc}");
    } else {
        assert!(note.contains("WebKitGTK"), "{doc}");
        let installed = Command::new("bwrap").arg("--version").output().is_ok();
        assert_eq!(doc["desktop"]["bwrapAvailable"], installed, "{doc}");
    }
    if let Some(ver) = doc["desktop"]["webkitGtkVersion"].as_str() {
        assert!(!ver.trim().is_empty());
    }
    // Simulate a system without bwrap/pkg-config: doctor still works and reports false/unavailable.
    let empty_bin = iso.home.join("empty-bin");
    fs::create_dir_all(&empty_bin).unwrap();
    let out_no = run_cli_with_path(
        &iso,
        &iso.repo_a,
        &[
            "doctor",
            "--json",
            "--project-dir",
            iso.repo_a.to_str().unwrap(),
        ],
        empty_bin.to_str().unwrap(),
    );
    assert!(
        out_no.status.success(),
        "{}",
        String::from_utf8_lossy(&out_no.stderr)
    );
    let doc_no = parse_json(&out_no);
    assert_eq!(doc_no["desktop"]["bwrapAvailable"], false, "{doc_no}");
    let note_no = doc_no["desktop"]["sandboxNote"].as_str().unwrap_or("");
    if cfg!(windows) {
        assert!(note_no.contains("WebView2"), "{doc_no}");
    } else if cfg!(target_os = "macos") {
        assert!(note_no.contains("WKWebView"), "{doc_no}");
    } else {
        assert!(note_no.contains("not found"), "{doc_no}");
    }
}

#[test]
fn integrate_plugin_is_explicit_opt_in_hash_pinned_and_removable() {
    let iso = isolated();
    let out = run_cli(
        &iso,
        &iso.repo_a,
        &["integrate", "opencode", "--apply", "--plugin", "--json"],
    );
    assert!(
        out.status.success(),
        "apply --plugin failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let applied = parse_json(&out);
    assert_eq!(applied["plugin"]["installed"], true, "{applied}");
    let plugin_entry = PathBuf::from(applied["plugin"]["entryPath"].as_str().unwrap());
    assert!(plugin_entry.is_file(), "plugin entry missing");
    let bytes = fs::read(&plugin_entry).unwrap();
    assert_eq!(
        cortex_core::opencode_plugin::sha256_hex(&bytes),
        cortex_core::opencode_plugin::OPENCODE_PLUGIN_SHA256
    );
    assert!(
        plugin_entry.starts_with(iso.home.join(".config/opencode/plugins/cortex")),
        "plugin must install in global OpenCode plugins dir: {}",
        plugin_entry.display()
    );
    // Without --plugin the plugin is not installed (opt-in only).
    let iso2 = isolated();
    let out2 = run_cli(
        &iso2,
        &iso2.repo_a,
        &["integrate", "opencode", "--apply", "--json"],
    );
    assert!(out2.status.success());
    let applied2 = parse_json(&out2);
    assert!(applied2.get("plugin").is_none(), "{applied2}");
    assert!(
        !iso2
            .home
            .join(".config/opencode/plugins/cortex/index.js")
            .exists()
    );
    // Revoke with --plugin removes it.
    let revoke = run_cli(
        &iso,
        &iso.repo_a,
        &["integrate", "opencode", "--revoke", "--plugin", "--json"],
    );
    assert!(
        revoke.status.success(),
        "revoke --plugin failed: {}",
        String::from_utf8_lossy(&revoke.stderr)
    );
    let revoked = parse_json(&revoke);
    assert_eq!(revoked["plugin"]["installed"], false, "{revoked}");
    assert!(!plugin_entry.exists());
}

#[test]
fn integrate_warns_when_project_binds_home() {
    let iso = isolated();
    let out = run_cli(
        &iso,
        &iso.other,
        &[
            "--project-dir",
            iso.home.to_str().unwrap(),
            "integrate",
            "opencode",
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "preview failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let preview = parse_json(&out);
    let summary = serde_json::to_string(&preview["diffSummary"]).unwrap();
    assert!(
        summary.to_lowercase().contains("home") || summary.contains("$HOME"),
        "binding $HOME must warn: {summary}"
    );
}

#[test]
fn project_status_and_doctor_match_the_applied_config() {
    let iso = isolated();
    let out = run_cli(
        &iso,
        &iso.repo_a,
        &["integrate", "opencode", "--apply", "--json"],
    );
    assert!(out.status.success());
    let sentinel = iso.data.join(".write-test");
    fs::write(&sentinel, "keep").unwrap();
    for (repo, expected) in [(&iso.repo_a, true), (&iso.repo_b, false)] {
        for args in [
            &["status", "--json"][..],
            &["init", "--json"],
            &["integrate", "status", "--json"],
            &["integrate", "list", "--json"],
        ] {
            let out = run_cli(&iso, repo, args);
            let json = parse_json(&out);
            let list = if json.is_array() {
                &json
            } else {
                &json["integrations"]
            };
            let entry = list
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["target"] == "opencode")
                .unwrap();
            assert_eq!(entry["configured"], expected, "{args:?}");
            assert_eq!(entry["skillInstalled"], expected, "{args:?}");
        }
        let out = run_cli(&iso, repo, &["doctor", "--json"]);
        assert_eq!(parse_json(&out)["opencodeConnected"], expected);
    }
    assert_eq!(fs::read_to_string(sentinel).unwrap(), "keep");
}

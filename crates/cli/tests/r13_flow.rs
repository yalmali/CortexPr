//! R13 CLI flows: guarded workspace tree/grep/apply.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

struct Isolated {
    _dir: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    repo: PathBuf,
    cli: PathBuf,
}

fn isolated() -> Isolated {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let home = root.join("home");
    let data = root.join("data");
    let repo = root.join("repo");
    for p in [&home, &data, &repo] {
        fs::create_dir_all(p).unwrap();
    }
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(
        repo.join("src/lib.rs"),
        "pub fn greet() {\n    println!(\"hi\");\n}\n",
    )
    .unwrap();
    fs::write(
        repo.join("notes.txt"),
        "plain note with secretish mention\n",
    )
    .unwrap();
    Isolated {
        _dir: dir,
        home,
        data,
        repo,
        cli: PathBuf::from(env!("CARGO_BIN_EXE_cortex")),
    }
}

fn run(iso: &Isolated, args: &[&str]) -> Output {
    Command::new(&iso.cli)
        .args(args)
        .current_dir(&iso.repo)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &iso.home)
        .env("XDG_CONFIG_HOME", iso.home.join(".config"))
        .env("XDG_DATA_HOME", iso.home.join(".local/share"))
        .env("CORTEX_HOME", &iso.data)
        .output()
        .expect("run cortex cli")
}

fn ok(out: &Output, what: &str) -> String {
    assert!(
        out.status.success(),
        "{what} failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn parse_json(out: &Output, what: &str) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{what}: invalid JSON ({e}): stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

#[test]
fn cli_workspace_tree_and_grep_json_and_text() {
    let iso = isolated();
    let out = run(&iso, &["init", "--json"]);
    ok(&out, "init");

    let tree = run(&iso, &["workspace", "tree", "--json"]);
    let tree_json = parse_json(&tree, "workspace tree --json");
    let files: Vec<&str> = tree_json["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert!(files.contains(&"src/lib.rs"), "{files:?}");
    assert!(files.contains(&"notes.txt"), "{files:?}");
    assert!(tree_json["text"].as_str().unwrap().contains("src/lib.rs"));

    let prefixed = run(&iso, &["workspace", "tree", "--path", "src", "--json"]);
    let prefixed_json = parse_json(&prefixed, "workspace tree --path");
    let prefixed_files: Vec<&str> = prefixed_json["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(prefixed_files, vec!["src/lib.rs"]);

    let text_out = run(&iso, &["workspace", "tree"]);
    assert!(ok(&text_out, "workspace tree").contains("workspace tree:"));

    let grep = run(&iso, &["workspace", "grep", "greet", "--json"]);
    let grep_json = parse_json(&grep, "workspace grep --json");
    let hits = grep_json["matches"].as_array().unwrap();
    assert_eq!(hits.len(), 1, "{grep_json}");
    assert_eq!(hits[0]["path"], "src/lib.rs");
    assert_eq!(hits[0]["line"], 1);

    let globbed = run(
        &iso,
        &["workspace", "grep", "note", "--glob", "src/**", "--json"],
    );
    let globbed_json = parse_json(&globbed, "workspace grep --glob");
    assert!(
        globbed_json["matches"].as_array().unwrap().is_empty(),
        "glob must exclude notes.txt: {globbed_json}"
    );

    let text_grep = run(&iso, &["workspace", "grep", "greet"]);
    assert!(ok(&text_grep, "workspace grep").contains("src/lib.rs:1:"));
}

#[test]
fn cli_workspace_apply_preview_confirm_token_and_policy() {
    let iso = isolated();
    ok(&run(&iso, &["init", "--json"]), "init");

    let op = r#"{"action":"replace","path":"src/lib.rs","oldText":"println!(\"hi\")","newText":"println!(\"hello\")"}"#;

    // Preview is the default without --yes: no disk change + token returned.
    let preview_out = run(&iso, &["workspace", "apply", "--op", op, "--json"]);
    let preview = parse_json(&preview_out, "workspace apply preview");
    assert_eq!(preview["preview"], true, "{preview}");
    assert_eq!(preview["opsApplied"], 0);
    let token = preview["previewToken"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 64);
    let before = fs::read_to_string(iso.repo.join("src/lib.rs")).unwrap();
    assert!(before.contains("println!(\"hi\")"), "preview untouched");

    // --yes applies and creates a checkpoint; token is accepted.
    let apply_out = run(
        &iso,
        &[
            "workspace",
            "apply",
            "--op",
            op,
            "--yes",
            "--token",
            &token,
            "--json",
        ],
    );
    let applied = parse_json(&apply_out, "workspace apply --yes");
    assert_eq!(applied["preview"], false, "{applied}");
    assert_eq!(applied["opsApplied"], 1);
    let checkpoint = applied["checkpointId"].as_str().unwrap().to_string();
    assert!(checkpoint.len() >= 8);
    let after = fs::read_to_string(iso.repo.join("src/lib.rs")).unwrap();
    assert!(after.contains("println!(\"hello\")"));

    // Checkpoint rollback restores the file.
    let rb = run(
        &iso,
        &["checkpoint", "rollback", &checkpoint, "--yes", "--json"],
    );
    ok(&rb, "rollback");
    let restored = fs::read_to_string(iso.repo.join("src/lib.rs")).unwrap();
    assert_eq!(restored, before);

    // Policy gate: require_preview rejects confirm without token.
    ok(
        &run(
            &iso,
            &[
                "settings",
                "set",
                "policy.require_preview",
                "true",
                "--json",
            ],
        ),
        "set policy.require_preview",
    );
    let create_op = r#"{"action":"create","path":"src/new.rs","content":"pub fn added() {}\n"}"#;
    let denied = run(&iso, &["workspace", "apply", "--op", create_op, "--yes"]);
    assert!(!denied.status.success(), "missing token must fail");
    let stderr = String::from_utf8_lossy(&denied.stderr);
    assert!(stderr.contains("preview token"), "{stderr}");
    assert!(!iso.repo.join("src/new.rs").exists());

    // Policy write_globs blocks disallowed paths at preview validation.
    ok(
        &run(
            &iso,
            &["settings", "set", "policy.write_globs", "src/**", "--json"],
        ),
        "set policy.write_globs",
    );
    let outside_op = r#"{"action":"create","path":"notes2.txt","content":"blocked\n"}"#;
    let blocked = run(&iso, &["workspace", "apply", "--op", outside_op]);
    assert!(
        !blocked.status.success(),
        "policy-disallowed path must fail"
    );
    let stderr = String::from_utf8_lossy(&blocked.stderr);
    assert!(stderr.contains("policy"), "{stderr}");
    assert!(!iso.repo.join("notes2.txt").exists());

    // Valid preview + confirm with token writes the file.
    let p2 = run(&iso, &["workspace", "apply", "--op", create_op, "--json"]);
    let p2_json = parse_json(&p2, "preview 2");
    let tok2 = p2_json["previewToken"].as_str().unwrap().to_string();
    let ok2 = run(
        &iso,
        &[
            "workspace",
            "apply",
            "--op",
            create_op,
            "--yes",
            "--token",
            &tok2,
            "--json",
        ],
    );
    let applied2 = parse_json(&ok2, "apply 2");
    assert_eq!(applied2["opsApplied"], 1, "{applied2}");
    assert_eq!(
        fs::read_to_string(iso.repo.join("src/new.rs")).unwrap(),
        "pub fn added() {}\n"
    );

    // Apply with no --op fails cleanly.
    let empty = run(&iso, &["workspace", "apply"]);
    assert!(!empty.status.success());
}

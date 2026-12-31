use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

struct Isolated {
    _dir: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    repo: PathBuf,
    out: PathBuf,
    cli: PathBuf,
}

fn isolated() -> Isolated {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let home = root.join("home");
    let data = root.join("data");
    let repo = root.join("my-secret-repo-9f3");
    let out = root.join("exports");
    for p in [&home, &data, &repo] {
        fs::create_dir_all(p).unwrap();
    }
    Isolated {
        _dir: dir,
        home,
        data,
        repo,
        out,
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

fn parse_json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "invalid JSON ({e}): stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

#[test]
fn cli_diagnostics_export_is_private_and_cli_commands_are_recorded() {
    let iso = isolated();
    let init = run(&iso, &["init", "--json"]);
    assert!(
        init.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&init.stderr)
    );
    let remember = run(
        &iso,
        &[
            "remember",
            "--kind",
            "fact",
            "--title",
            "TOP_SECRET_TITLE_8a1",
            "--content",
            "TOP_SECRET_CONTENT_4c2",
            "--status",
            "verified",
            "--source-url",
            "https://example.test/secret-url-3k9",
        ],
    );
    assert!(
        remember.status.success(),
        "remember failed: {}",
        String::from_utf8_lossy(&remember.stderr)
    );
    // Record a categorized error too.
    let bad = run(&iso, &["forget", "n_0000000000000000", "--yes"]);
    assert!(!bad.status.success());

    let out_dir = iso.out.display().to_string();
    let export = run(
        &iso,
        &["diagnostics", "export", "--out", &out_dir, "--json"],
    );
    assert!(
        export.status.success(),
        "diagnostics export failed: {}",
        String::from_utf8_lossy(&export.stderr)
    );
    let outcome = parse_json(&export);
    let path = outcome["path"].as_str().unwrap();
    assert!(Path::new(path).starts_with(&iso.out));
    assert!(outcome["errorEvents"].as_u64().unwrap() >= 1);
    let bytes = fs::read(path).unwrap();
    assert_eq!(bytes.len() as u64, outcome["bytes"].as_u64().unwrap());
    let text = String::from_utf8(bytes).unwrap();
    for secret in [
        "TOP_SECRET_TITLE_8a1",
        "TOP_SECRET_CONTENT_4c2",
        "my-secret-repo-9f3",
        "example.test/secret-url-3k9",
        &iso.repo.display().to_string(),
    ] {
        assert!(!text.contains(secret), "export leaked {secret}");
    }
    let bundle: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(bundle["kind"], "cortex-diagnostics");
    assert_eq!(bundle["privacy"]["automatedUpload"], false);
    assert_eq!(bundle["hostUsage"]["reason"], "excluded");
    assert_eq!(bundle["dataProfile"]["nodes"]["total"], 1);
    assert_eq!(bundle["settings"]["skills.suggest"], true);
    let counters = bundle["activity"]["counters"].as_array().unwrap();
    assert!(
        counters
            .iter()
            .any(|c| { c["surface"] == "cli" && c["name"] == "remember" && c["outcome"] == "ok" })
    );
    assert!(
        counters
            .iter()
            .any(|c| { c["surface"] == "cli" && c["name"] == "forget" && c["outcome"] == "error" })
    );
    assert!(
        counters
            .iter()
            .any(|c| { c["surface"] == "cli" && c["name"] == "init" && c["outcome"] == "ok" })
    );
    assert!(
        bundle["errors"]["byKind"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| {
                e["surface"] == "cli" && e["name"] == "forget" && e["errorKind"] == "not_found"
            })
    );

    // `diagnostics show` prints the same privacy-safe bundle without writing.
    let show = run(&iso, &["diagnostics", "show"]);
    assert!(
        show.status.success(),
        "diagnostics show failed: {}",
        String::from_utf8_lossy(&show.stderr)
    );
    let shown = parse_json(&show);
    assert_eq!(shown["kind"], "cortex-diagnostics");
    assert_eq!(shown["privacy"]["containsUserContent"], false);
    let shown_text = shown.to_string();
    assert!(!shown_text.contains("TOP_SECRET_TITLE_8a1"));
    assert!(!shown_text.contains("TOP_SECRET_CONTENT_4c2"));
    // Export command itself gets recorded for the next export.
    let export2 = run(
        &iso,
        &["diagnostics", "export", "--out", &out_dir, "--json"],
    );
    assert!(export2.status.success());
    let outcome2 = parse_json(&export2);
    let bundle2: Value =
        serde_json::from_slice(&fs::read(outcome2["path"].as_str().unwrap()).unwrap()).unwrap();
    assert!(
        bundle2["activity"]["counters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| {
                c["surface"] == "cli" && c["name"] == "diagnostics" && c["action"] == "export"
            })
    );
    assert_ne!(
        outcome["path"], outcome2["path"],
        "exports must not overwrite each other"
    );
}

#[test]
fn diagnostics_export_refuses_symlink_and_never_overwrites_existing_files() {
    let iso = isolated();
    fs::create_dir_all(&iso.out).unwrap();

    let target_dir = iso.out.join("dir");
    fs::create_dir_all(&target_dir).unwrap();
    let out = run(
        &iso,
        &[
            "diagnostics",
            "export",
            "--out",
            target_dir.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "directory export failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let outcome = parse_json(&out);
    assert!(Path::new(outcome["path"].as_str().unwrap()).starts_with(&target_dir));

    let victim = iso.out.join("victim.json");
    fs::write(&victim, "KEEP-EXISTING").unwrap();
    let out = run(
        &iso,
        &[
            "diagnostics",
            "export",
            "--out",
            victim.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "existing-file export failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let outcome = parse_json(&out);
    let written = outcome["path"].as_str().unwrap();
    assert_ne!(written, victim.to_str().unwrap());
    assert!(Path::new(written).exists());
    assert_eq!(fs::read_to_string(&victim).unwrap(), "KEEP-EXISTING");

    let blocker = iso.out.join("blocker");
    fs::write(&blocker, "KEEP-BLOCKER").unwrap();
    let nested = blocker.join("nested.json");
    let out = run(
        &iso,
        &[
            "diagnostics",
            "export",
            "--out",
            nested.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(!out.status.success(), "export below a file must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.starts_with("error: "), "{stderr}");
    assert_eq!(fs::read_to_string(&blocker).unwrap(), "KEEP-BLOCKER");
    assert!(!nested.exists());

    #[cfg(unix)]
    {
        let target = iso.out.join("symlink-victim.json");
        fs::write(&target, "KEEP-SYMLINK").unwrap();
        let link = iso.out.join("link.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let out = run(
            &iso,
            &[
                "diagnostics",
                "export",
                "--out",
                link.to_str().unwrap(),
                "--json",
            ],
        );
        assert!(!out.status.success(), "symlink export must fail");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.starts_with("error: "), "{stderr}");
        assert!(stderr.contains("symlink"), "{stderr}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "KEEP-SYMLINK");
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(!iso.out.join("link-2.json").exists());
    }
}

#[cfg(unix)]
#[test]
fn a_reader_that_stops_early_is_no_error() {
    let iso = isolated();
    run(&iso, &["init"]);
    let mut child = Command::new(&iso.cli)
        .args(["settings", "list"])
        .current_dir(&iso.repo)
        .env("HOME", &iso.home)
        .env("CORTEX_HOME", &iso.data)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let ended = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&ended.stderr).to_string();
    assert!(!said.contains("panicked"), "{said}");
}

use std::fs;
use std::path::{Path, PathBuf};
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
    Isolated {
        _dir: dir,
        home,
        data,
        repo,
        cli: PathBuf::from(env!("CARGO_BIN_EXE_cortex")),
    }
}

fn run_in(iso: &Isolated, cwd: &Path, args: &[&str]) -> Output {
    Command::new(&iso.cli)
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &iso.home)
        .env("XDG_CONFIG_HOME", iso.home.join(".config"))
        .env("XDG_DATA_HOME", iso.home.join(".local/share"))
        .env("CORTEX_HOME", &iso.data)
        .output()
        .expect("run cortex cli")
}

fn run(iso: &Isolated, args: &[&str]) -> Output {
    run_in(iso, &iso.repo, args)
}

fn ok(out: Output, what: &str) -> Output {
    assert!(
        out.status.success(),
        "{what} failed: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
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

fn tree_text(dir: &Path) -> String {
    let mut out = String::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        out.push_str(&String::from_utf8_lossy(&fs::read(entry.path()).unwrap()));
        out.push('\n');
    }
    out
}

#[test]
fn cli_export_writes_markdown_and_refuses_unsafe_destinations() {
    let iso = isolated();
    ok(run(&iso, &["init", "--json"]), "init");
    ok(
        run(
            &iso,
            &[
                "remember",
                "--kind",
                "fact",
                "--title",
                "CLI export fact",
                "--content",
                "CLI_EXPORT_BODY_MARKER",
                "--file-path",
                "src/lib.rs",
                "--tag",
                "docs",
            ],
        ),
        "remember fact",
    );
    ok(
        run(
            &iso,
            &[
                "remember",
                "--kind",
                "note",
                "--title",
                "Secret",
                "--content",
                "CLI_SECRET_BODY_MARKER",
                "--tag",
                "secret",
            ],
        ),
        "remember secret",
    );
    ok(
        run(
            &iso,
            &[
                "remember",
                "--kind",
                "note",
                "--title",
                "Pending",
                "--content",
                "CLI_PENDING_BODY_MARKER",
                "--capture",
            ],
        ),
        "remember pending",
    );

    let out = iso._dir.path().join("vault");
    let out_str = out.display().to_string();
    let exported = ok(
        run(&iso, &["export", "--out", &out_str, "--json"]),
        "export",
    );
    let report = parse_json(&exported);
    assert_eq!(report["written"], 1, "{report}");
    assert_eq!(report["skippedSecret"], 1, "{report}");
    assert_eq!(report["skippedPendingReview"], 1, "{report}");
    assert_eq!(report["skippedRejected"], 0, "{report}");
    let text = tree_text(&out);
    assert!(text.contains("CLI_EXPORT_BODY_MARKER"));
    assert!(text.contains("file: \"src/lib.rs\""));
    assert!(text.contains("kind: \"fact\""));
    assert!(!text.contains("CLI_SECRET_BODY_MARKER"));
    assert!(!text.contains("CLI_PENDING_BODY_MARKER"));
    assert!(out.join("index.md").is_file());
    assert!(out.join(".cortex-export.json").is_file());

    // Re-exporting into an earlier export is allowed.
    ok(run(&iso, &["export", "--out", &out_str]), "re-export");

    // Inside the repository work tree is refused.
    let inside = iso.repo.join("vault");
    let inside_str = inside.display().to_string();
    let refused = run(&iso, &["export", "--out", &inside_str]);
    assert!(!refused.status.success(), "inside repo must fail");
    assert!(!inside.exists());

    // Non-empty foreign directory is refused and left unchanged.
    let foreign = iso._dir.path().join("foreign");
    fs::create_dir_all(&foreign).unwrap();
    fs::write(foreign.join("keep.md"), "keep").unwrap();
    let foreign_str = foreign.display().to_string();
    let refused = run(&iso, &["export", "--out", &foreign_str]);
    assert!(!refused.status.success(), "foreign dir must fail");
    assert_eq!(fs::read_to_string(foreign.join("keep.md")).unwrap(), "keep");
    assert!(!foreign.join(".cortex-export.json").exists());

    #[cfg(unix)]
    {
        let target = iso._dir.path().join("real-vault");
        fs::create_dir_all(&target).unwrap();
        let link = iso._dir.path().join("link-vault");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let link_str = link.display().to_string();
        let refused = run(&iso, &["export", "--out", &link_str]);
        assert!(!refused.status.success(), "symlink dir must fail");
        assert!(fs::read_dir(&target).unwrap().next().is_none());
    }
}

#[test]
fn cli_export_selects_another_project_by_name() {
    let iso = isolated();
    ok(run(&iso, &["init", "--json"]), "init repo");
    ok(
        run(
            &iso,
            &[
                "remember",
                "--kind",
                "fact",
                "--title",
                "Repo A fact",
                "--content",
                "REPO_A_ONLY_MARKER",
            ],
        ),
        "remember a",
    );
    let other = iso._dir.path().join("other-repo");
    fs::create_dir_all(&other).unwrap();
    ok(run_in(&iso, &other, &["init", "--json"]), "init other");
    ok(
        run_in(
            &iso,
            &other,
            &[
                "remember",
                "--kind",
                "fact",
                "--title",
                "Repo B fact",
                "--content",
                "REPO_B_ONLY_MARKER",
            ],
        ),
        "remember b",
    );
    let out = iso._dir.path().join("vault-b");
    let out_str = out.display().to_string();
    let exported = ok(
        run(
            &iso,
            &[
                "export",
                "--out",
                &out_str,
                "--project",
                "other-repo",
                "--json",
            ],
        ),
        "export other",
    );
    let report = parse_json(&exported);
    assert_eq!(report["written"], 1, "{report}");
    let text = tree_text(&out);
    assert!(text.contains("REPO_B_ONLY_MARKER"));
    assert!(!text.contains("REPO_A_ONLY_MARKER"));
}

#[test]
fn cli_task_done_when_lines_show_the_matching_check() {
    let iso = isolated();
    ok(run(&iso, &["init", "--json"]), "init");
    let started = ok(
        run(
            &iso,
            &[
                "task",
                "start",
                "ship feature",
                "--done-when",
                "cargo test passes",
                "--done-when",
                "docs updated",
                "--json",
            ],
        ),
        "task start",
    );
    let start = parse_json(&started);
    assert!(
        start["text"]
            .as_str()
            .unwrap()
            .contains("done when: 2 line(s)"),
        "{start}"
    );
    let finished = ok(
        run(
            &iso,
            &[
                "task",
                "finish",
                "--result",
                "pass",
                "--name",
                "cargo test",
                "--skip-hygiene",
                "--json",
            ],
        ),
        "task finish",
    );
    let report = parse_json(&finished);
    let items = report["acceptance"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{report}");
    assert!(items[0]["matchingCheck"].is_string(), "{report}");
    assert!(items[1]["matchingCheck"].is_null(), "{report}");
    let text = report["text"].as_str().unwrap();
    assert!(text.contains("cargo test passes: passing check"), "{text}");
    assert!(
        text.contains("no passing check covers: docs updated"),
        "{text}"
    );

    // More than eight lines is rejected at the boundary.
    let mut args = vec!["task", "start", "too many", "--preview"];
    args.extend(["--done-when", "x"].repeat(9));
    let too_many = run(&iso, &args);
    assert!(!too_many.status.success());
}

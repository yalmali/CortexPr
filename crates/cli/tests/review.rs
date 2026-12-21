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
    for p in [&home, &repo] {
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
fn cli_capture_review_approve_reject_flow() {
    let iso = isolated();
    assert!(run(&iso, &["init"]).status.success());
    let rem = run(
        &iso,
        &[
            "remember",
            "--kind",
            "fact",
            "--title",
            "Pending CLI capture",
            "--content",
            "CLI_CAPTURE_MARKER content",
            "--capture",
            "--json",
        ],
    );
    assert!(
        rem.status.success(),
        "remember failed: {}",
        String::from_utf8_lossy(&rem.stderr)
    );
    let outcome = parse_json(&rem);
    assert_eq!(outcome["reviewState"], "pending");
    let id = outcome["node"]["id"].as_str().unwrap().to_string();

    // Hidden from search while pending.
    let search = run(&iso, &["search", "CLI_CAPTURE_MARKER", "--json"]);
    assert!(search.status.success());
    let hits = parse_json(&search);
    assert_eq!(hits.as_array().unwrap().len(), 0);

    // Listed in the review queue.
    let list = run(&iso, &["review", "list", "--json"]);
    assert!(list.status.success());
    let items = parse_json(&list);
    assert_eq!(items.as_array().unwrap().len(), 1);
    assert_eq!(items[0]["node"]["id"], id);
    assert_eq!(items[0]["state"], "pending");

    // Approve with evidence, show history.
    let approve = run(
        &iso,
        &[
            "review",
            "approve",
            &id,
            "--reason",
            "checked with test",
            "--evidence",
            "test",
            "--ref",
            "cargo test review",
            "--json",
        ],
    );
    assert!(
        approve.status.success(),
        "approve failed: {}",
        String::from_utf8_lossy(&approve.stderr)
    );
    let approved = parse_json(&approve);
    assert_eq!(approved["state"], "approved");
    assert_eq!(approved["evidenceKind"], "test");
    let show = run(&iso, &["review", "show", &id, "--json"]);
    assert!(show.status.success());
    let shown = parse_json(&show);
    assert_eq!(shown["item"]["state"], "approved");
    let events: Vec<&str> = shown["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["decision"].as_str().unwrap())
        .collect();
    assert_eq!(events, vec!["captured", "approved"]);

    // Now searchable.
    let search = run(&iso, &["search", "CLI_CAPTURE_MARKER", "--json"]);
    let hits = parse_json(&search);
    assert_eq!(hits.as_array().unwrap().len(), 1);

    // A second capture can be rejected and remains hidden.
    let rem2 = run(
        &iso,
        &[
            "remember",
            "--kind",
            "note",
            "--title",
            "Rejected CLI capture",
            "--content",
            "CLI_REJECT_MARKER content",
            "--capture",
            "--json",
        ],
    );
    assert!(rem2.status.success());
    let id2 = parse_json(&rem2)["node"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let reject = run(
        &iso,
        &["review", "reject", &id2, "--reason", "not useful", "--json"],
    );
    assert!(
        reject.status.success(),
        "reject failed: {}",
        String::from_utf8_lossy(&reject.stderr)
    );
    assert_eq!(parse_json(&reject)["state"], "rejected");
    let search = run(&iso, &["search", "CLI_REJECT_MARKER", "--json"]);
    assert_eq!(parse_json(&search).as_array().unwrap().len(), 0);
    let list_rejected = run(&iso, &["review", "list", "--state", "rejected", "--json"]);
    assert_eq!(parse_json(&list_rejected).as_array().unwrap().len(), 1);

    // Approve validation error (bad evidence) leaves state unchanged.
    let rem3 = run(
        &iso,
        &[
            "remember",
            "--kind",
            "fact",
            "--title",
            "Third",
            "--content",
            "THIRD content",
            "--capture",
            "--json",
        ],
    );
    let id3 = parse_json(&rem3)["node"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let bad = run(
        &iso,
        &[
            "review",
            "approve",
            &id3,
            "--reason",
            "because",
            "--evidence",
            "intuition",
            "--ref",
            "x",
        ],
    );
    assert!(!bad.status.success());
    let list_pending = run(&iso, &["review", "list", "--json"]);
    let pending = parse_json(&list_pending);
    assert_eq!(pending.as_array().unwrap().len(), 1);
    assert_eq!(pending[0]["node"]["id"], id3);
    assert!(!Path::new(&iso.data).join("missing").exists());
}

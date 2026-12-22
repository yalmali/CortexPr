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

#[test]
fn cli_evidence_reports_mixed_outcomes_and_gaps() {
    let iso = isolated();
    assert!(run(&iso, &["init"]).status.success());
    let claim = run(
        &iso,
        &[
            "remember",
            "--kind",
            "claim",
            "--title",
            "CLI evidence claim",
            "--content",
            "CLI_EVIDENCE_CLAIM content",
            "--json",
        ],
    );
    assert!(claim.status.success());
    let id = parse_json(&claim)["node"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let source = run(
        &iso,
        &[
            "remember",
            "--kind",
            "source",
            "--title",
            "CLI counter source",
            "--content",
            "CLI_EVIDENCE_COUNTER content",
            "--source-url",
            "https://example.invalid/source",
            "--json",
        ],
    );
    assert!(source.status.success());
    let source_id = parse_json(&source)["node"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    f_store_link(&iso, &source_id, &id, "supports");
    f_store_link(&iso, &source_id, &id, "contradicts");

    let trail = run(&iso, &["evidence", &id, "--json"]);
    assert!(
        trail.status.success(),
        "{}",
        String::from_utf8_lossy(&trail.stderr)
    );
    let json = parse_json(&trail);
    assert_eq!(json["approvedTrustedSupports"].as_array().unwrap().len(), 1);
    assert_eq!(json["approvedContradictions"].as_array().unwrap().len(), 1);
    assert_eq!(json["mixedRecordedOutcomes"], true);
    let text = run(&iso, &["evidence", &id]);
    let out = String::from_utf8_lossy(&text.stdout);
    assert!(out.contains("DISPUTED (approved contradiction)"), "{out}");

    // A bare URL-only node reports its gap.
    let url_only = run(
        &iso,
        &[
            "remember",
            "--kind",
            "fact",
            "--title",
            "CLI url only",
            "--content",
            "URL only content",
            "--source-url",
            "https://example.invalid/only",
            "--json",
        ],
    );
    assert!(url_only.status.success());
    let url_id = parse_json(&url_only)["node"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let gap = run(&iso, &["evidence", &url_id, "--json"]);
    assert!(gap.status.success());
    let gap_json = parse_json(&gap);
    assert!(
        gap_json["gaps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g == "url_only"),
        "{gap_json}"
    );
}

fn f_store_link(iso: &Isolated, from: &str, to: &str, relation: &str) {
    // The CLI has no link subcommand; use the same SQLite database directly to
    // seed an edge for the read-only evidence command test.
    let conn = rusqlite::Connection::open(iso.data.join("cortex.db")).unwrap();
    let project_id: String = conn
        .query_row("SELECT id FROM projects LIMIT 1", [], |r| r.get(0))
        .unwrap();
    let pin: Option<String> = if matches!(relation, "supports" | "contradicts") {
        conn.query_row(
            "SELECT content_hash FROM nodes WHERE id = ?1",
            [from],
            |r| r.get(0),
        )
        .unwrap()
    } else {
        None
    };
    conn.execute(
        "INSERT INTO edges(project_id, from_id, to_id, relation, weight, note, created_at, pinned_hash)
         VALUES (?1, ?2, ?3, ?4, 1.0, NULL, 1, ?5)",
        rusqlite::params![project_id, from, to, relation, pin],
    )
    .unwrap();
}

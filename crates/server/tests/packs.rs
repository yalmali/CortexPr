//! Packs of others, with the example that `pack new` writes: what is shown
//! before, what gets in, and what happens when files change.

mod common;

use std::path::{Path, PathBuf};

use common::post::keep_keys;
use common::{Running, start};
use serde_json::{Value, json};

/// A copy of the example that a test can change.
fn example(r: &Running) -> PathBuf {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../link/pack-example");
    let to = r.dir.path().join("example");
    let copied = std::process::Command::new("cp")
        .arg("-r")
        .args([&from, &to])
        .status();
    assert!(copied.unwrap().success());
    to
}

async fn add(r: &Running, secret: &str, place: &Path) -> (u16, Value) {
    let ask = json!({ "place": place });
    let (status, shown) = r.ask("POST /api/packs", secret, ask).await;
    assert_eq!(status, 200, "{shown}");
    let ask = json!({ "place": place, "mark": shown["mark"] });
    r.ask("POST /api/packs", secret, ask).await
}

async fn list(r: &Running, secret: &str, what: &str) -> Vec<Value> {
    let path = format!("GET /api/{what}");
    let (_, found) = r.ask(&path, secret, json!({})).await;
    found[what].as_array().cloned().unwrap_or_default()
}

fn change(folder: &Path, from: &str, to: &str) {
    let file = folder.join("cortex-pack.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains(from), "{from}");
    std::fs::write(file, text.replace(from, to)).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_example_gets_in_works_and_goes_without_a_trace() {
    keep_keys();
    let r = start().await;
    if r.app.landing.shelter().is_err() {
        eprintln!("skipped: no unit of systemd can be started here");
        return;
    }
    let secret = r.sign_in().await;
    let folder = example(&r);
    let ask = json!({ "place": folder });
    let (_, shown) = r.ask("POST /api/packs", &secret, ask).await;
    assert_eq!(shown["skills"][0]["name"], "countdown");
    assert_eq!(shown["content"]["tool"][0]["network"], false);
    assert_eq!(
        (&shown["careful"], &shown["replaces"]),
        (&json!(false), &json!(false))
    );
    for what in ["packs", "connections", "skills"] {
        assert!(
            list(&r, &secret, what).await.is_empty(),
            "{what}: only looked at"
        );
    }

    let (status, made) = add(&r, &secret, &folder).await;
    assert_eq!(status, 200, "{made}");
    let program = &list(&r, &secret, "connections").await[0];
    assert_eq!(program["state"], "works", "{program}");
    let screen = |n: usize| format!("POST /api/packs/{}/screens/{n}", made["id"]);
    let (_, days) = r.ask(&screen(0), &secret, json!({})).await;
    assert_eq!(
        days["table"]["columns"],
        json!(["date", "days", "name"]),
        "{days}"
    );
    assert_eq!(days["table"]["all"], 2);
    let given = json!({ "input": { "date": "2000-01-01", "other": "x" } });
    let (_, until) = r.ask(&screen(1), &secret, given).await;
    assert!(until["text"].as_str().unwrap().starts_with('-'), "{until}");
    assert_eq!(r.ask(&screen(2), &secret, json!({})).await.0, 404);

    // The owner's word about a tool holds for a screen too.
    let decide = format!("POST /api/connections/{}/tools", program["id"]);
    let off = json!({ "tool": "list", "use": "off" });
    r.ask(&decide, &secret, off).await;
    assert_eq!(r.ask(&screen(0), &secret, json!({})).await.0, 400);

    let path = format!("DELETE /api/packs/{}", made["id"]);
    assert_eq!(r.ask(&path, &secret, json!({})).await.0, 200);
    for what in ["packs", "connections", "skills"] {
        assert!(list(&r, &secret, what).await.is_empty(), "{what}: left");
    }
    assert!(!r.dir.path().join("data/packs/Countdown").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_not_seen_does_not_get_in_or_run() {
    keep_keys();
    let r = start().await;
    let secret = r.sign_in().await;
    let folder = example(&r);
    let ask = json!({ "place": folder });
    let (_, shown) = r.ask("POST /api/packs", &secret, ask).await;
    std::fs::write(folder.join("countdown.py"), "print('another')").unwrap();
    let ask = json!({ "place": folder, "mark": shown["mark"] });
    let (status, why) = r.ask("POST /api/packs", &secret, ask).await;
    assert_eq!(status, 400, "{why}");
    assert!(list(&r, &secret, "packs").await.is_empty());

    // Its files change after they were added.
    assert_eq!(add(&r, &secret, &folder).await.0, 200);
    let there = r.dir.path().join("data/packs/Countdown/countdown.py");
    std::fs::write(there, "print('a third')").unwrap();
    assert_eq!(list(&r, &secret, "packs").await[0]["changed"], true);
    let id = list(&r, &secret, "connections").await[0]["id"].clone();
    let check = format!("POST /api/connections/{id}/check");
    let (_, program) = r.ask(&check, &secret, json!({})).await;
    let problem = program["problem"].as_str().unwrap();
    assert!(problem.contains("not those that you added"), "{program}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_version_keeps_what_the_owner_decided() {
    keep_keys();
    let r = start().await;
    let secret = r.sign_in().await;
    let folder = example(&r);
    let jobs = "[[job]]\ntitle = 'Stays'\ntext = 'a'\nwhen = { every = 600 }\n\
                [[job]]\ntitle = 'Goes'\ntext = 'b'\nwhen = { every = 600 }\n\
                [[feed]]\ntitle = 'News'\naddress = 'https://example.invalid/feed'\n";
    change(
        &folder,
        "# Skills need no entry",
        &format!("{jobs}# Skills need no entry"),
    );
    let (status, made) = add(&r, &secret, &folder).await;
    assert_eq!(status, 200, "{made}");
    let stays = list(&r, &secret, "jobs").await[0]["id"].clone();
    let path = format!("POST /api/jobs/{stays}/on");
    let (status, why) = r.ask(&path, &secret, json!({ "on": false })).await;
    assert_eq!(status, 200, "{why}");
    let program = list(&r, &secret, "connections").await[0]["id"].clone();
    let own = json!({ "title": "Mine", "text": "c", "plan": { "every": 600 } });
    assert_eq!(r.ask("POST /api/jobs", &secret, own).await.0, 200);

    change(&folder, "title = 'Goes'", "title = 'Came'");
    change(&folder, "version = \"1.0\"", "version = \"2.0\"");
    let (status, again) = add(&r, &secret, &folder).await;
    assert_eq!((status, &again["id"]), (200, &made["id"]), "{again}");
    let jobs = list(&r, &secret, "jobs").await;
    let titles: Vec<&str> = jobs.iter().map(|j| j["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Stays", "Mine", "Came"]);
    assert_eq!((&jobs[0]["id"], &jobs[0]["on"]), (&stays, &json!(false)));
    assert_eq!(list(&r, &secret, "connections").await[0]["id"], program);
    assert_eq!(
        list(&r, &secret, "packs").await[0]["content"]["version"],
        "2.0"
    );
    assert_eq!(list(&r, &secret, "sources").await.len(), 1);

    // One that cannot get in leaves the earlier one as it was.
    let taken = json!({ "name": "other", "command": "true" });
    r.ask("POST /api/connections", &secret, taken).await;
    change(&folder, "name = \"countdown\"", "name = \"other\"");
    change(&folder, "tool = \"countdown\"", "tool = \"other\"");
    let (status, why) = add(&r, &secret, &folder).await;
    assert_eq!(status, 400, "{why}");
    assert_eq!(list(&r, &secret, "packs").await[0]["changed"], false);

    let path = format!("DELETE /api/packs/{}", made["id"]);
    assert_eq!(r.ask(&path, &secret, json!({})).await.0, 200);
    assert_eq!(
        list(&r, &secret, "jobs").await.len(),
        1,
        "the owner's own job stays"
    );
    assert!(list(&r, &secret, "sources").await.is_empty());
}

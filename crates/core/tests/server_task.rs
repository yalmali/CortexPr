//! What an agent may send to the user's server, with an invented server.

use std::path::Path;
use std::sync::Mutex;

use cortex_core::mcp::{call_tool, tool_definitions_for};
use cortex_core::server_task::{Order, SERVERS_FILE, set_giver, set_sharer};
use cortex_core::{CorePaths, Result, Store};
use serde_json::json;

static GIVEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn give(_: &Path, order: &Order) -> Result<String> {
    GIVEN.lock().unwrap().push(format!("{order:?}"));
    Ok("server task 1 (home): done".into())
}

fn share(_: &Path, folder: &Path, input: &serde_json::Value) -> Result<String> {
    Ok(format!("{} {input}", folder.display()))
}

#[test]
fn a_task_for_the_server_is_offered_only_with_a_server_and_stays_in_the_project() {
    set_giver(give);
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("shop");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("a.txt"), "a").unwrap();
    std::fs::write(dir.path().join("private.txt"), "p").unwrap();
    std::os::unix::fs::symlink(dir.path().join("private.txt"), root.join("link")).unwrap();
    let project = store.ensure_project_at(&root).unwrap().id;
    let offered = || {
        json!(tool_definitions_for(&store))
            .to_string()
            .contains("own server")
    };
    assert!(!offered());
    std::fs::write(store.paths().root.join(SERVERS_FILE), "[]").unwrap();
    assert!(!offered());
    std::fs::write(store.paths().root.join(SERVERS_FILE), "[{}]").unwrap();
    assert!(offered());

    let ask = |input| call_tool(&store, &project, "task", Some(input));
    let key = format!("sk-ant-api03-{}", "a1B2".repeat(24));
    let done = ask(
        json!({ "action": "server", "task": format!("find it with {key}"),
        "files": ["a.txt"], "into": "." }),
    );
    assert!(done.to_string().contains("task 1 (home): done"), "{done}");
    let given = GIVEN.lock().unwrap().pop().unwrap();
    assert!(
        given.contains("shop/a.txt") && !given.contains(&key),
        "{given}"
    );

    for bad in ["../private.txt", "link", "/etc/passwd", "gone.txt"] {
        let refused = ask(json!({ "action": "server", "task": "x", "files": [bad] }));
        assert_eq!(refused["isError"], true, "{bad}: {refused}");
    }
    let refused = ask(json!({ "action": "server", "task": "x", "into": ".." }));
    assert_eq!(refused["isError"], true);
    assert!(GIVEN.lock().unwrap().is_empty());

    // A step in a project that is shared over the server.
    let step = json!({ "action": "project", "do": "send", "task": format!("New {key}"),
                       "id": 3, "files": ["web"] });
    let refused = ask(step.clone());
    assert!(
        refused.to_string().contains("reaches no server"),
        "{refused}"
    );
    set_sharer(share);
    let done = ask(step).to_string();
    for part in ["shop", "send", "New", "web", "3"] {
        assert!(done.contains(part), "{part}: {done}");
    }
    assert!(!done.contains(&key), "{done}");
}

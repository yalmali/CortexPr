//! Sections of Markdown files and keys of settings files answer a question,
//! as the files are now.

use std::fs;

use cortex_core::mcp::call_tool;
use cortex_core::{CorePaths, Store};
use serde_json::json;

#[test]
fn documents_answer_with_the_right_lines() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("proj");
    fs::create_dir_all(root.join("docs")).unwrap();
    let write = |path: &str, text: &str| fs::write(root.join(path), text).unwrap();
    write(
        "docs/guide.md",
        "# Shop\n\n## Backup\nEvery night a copy goes to the second disk.\n\n## Prices\nPrices are kept without tax.\n",
    );
    write(
        "config.yaml",
        "server:\n  port: 8080\n  host: local\ntoken: KEY\n",
    );
    let key = format!("sk-ant-api03-{}", "aB3dE6gH".repeat(8));
    let text = fs::read_to_string(root.join("config.yaml")).unwrap();
    write("config.yaml", &text.replace("KEY", &key));
    write("package-lock.json", "{\"backup\": \"night copy disk\"}");
    write("secret.txt", "backup night copy disk");
    let project = store.ensure_project_at(&root).unwrap().id;
    let ask = |query: &str| {
        let args = json!({"query": query, "kind": "document"});
        let answer = call_tool(&store, &project, "search", Some(args));
        answer["content"][0]["text"].as_str().unwrap().to_string()
    };

    let answer = ask("where does the backup copy go at night");
    assert!(answer.starts_with("- docs/guide.md:3-5 Backup"), "{answer}");
    assert!(answer.contains("Every night a copy goes"), "{answer}");
    assert!(
        !answer.contains("lock") && !answer.contains("secret.txt"),
        "{answer}"
    );
    assert!(ask("server port").starts_with("- config.yaml:2-2 server.port"));
    let answer = ask("config token");
    assert!(!answer.contains("aB3dE6gH"), "a key was shown: {answer}");
    assert!(ask("who won the football cup").starts_with("no matches"));
    // One of several words is no answer.
    assert!(ask("night train to Paris").starts_with("no matches"));

    write(
        "docs/guide.md",
        "# Shop\n\nNew text.\n\n## Backup\nNight copies go to the cloud.\n",
    );
    let answer = ask("where does the backup copy go at night");
    assert!(answer.starts_with("- docs/guide.md:5-6 Backup"), "{answer}");
}

//! Host hook behaviour: skill routing per prompt, per-session de-duplication,
//! silence on chit-chat, and the session-start brief.

use std::fs;
use std::path::Path;

use cortex_core::CorePaths;
use cortex_core::Store;
use cortex_core::hooks::run_claude_hook;
use cortex_core::skills::SkillRoot;
use serde_json::json;

fn write_skill(root: &Path, dir: &str, desc: &str, body: &str) {
    let d = root.join(dir);
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("SKILL.md"),
        format!("---\nname: {dir}\ndescription: {desc}\n---\n{body}\n"),
    )
    .unwrap();
}

fn setup() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let host = dir.path().join("host");
    write_skill(
        &host,
        "xlsx",
        "Create, edit and analyze spreadsheets with formulas and charts.",
        "# Excel workbooks\nUse when the user works with .xlsx files.",
    );
    write_skill(
        &host,
        "systematic-debugging",
        "Use when encountering any bug, test failure, or unexpected behavior, before proposing fixes.",
        "# Find the root cause first\nReproduce, isolate, then fix.",
    );
    write_skill(
        &host,
        "helm-chart-builder",
        "Create and review Helm charts for Kubernetes services.",
        "# Helm\nvalues.yaml and templates.",
    );
    write_skill(
        &host,
        "brainstorming",
        "Explore requirements and design before writing code.",
        "# Brainstorm\nAsk questions one at a time.",
    );
    store
        .sync_skills_from_roots(&[SkillRoot::new(&host, "global", "claude")])
        .unwrap();
    (dir, store)
}

fn context(out: &Option<serde_json::Value>) -> String {
    out.as_ref()
        .map(|v| {
            v["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .unwrap_or_default()
}

#[test]
fn prompt_routes_turkish_and_english_and_dedupes_per_session() {
    let (_d, store) = setup();
    let out = run_claude_hook(
        &store,
        "user-prompt-submit",
        &json!({"session_id": "s1", "prompt": "excel tablosundaki formülleri düzelt"}),
    )
    .unwrap();
    let text = context(&out);
    assert!(text.contains("- xlsx:"), "{text}");
    assert!(!text.contains("helm"), "{text}");
    assert_eq!(
        out.unwrap()["hookSpecificOutput"]["hookEventName"],
        "UserPromptSubmit"
    );

    // Same skill again in the same session: nothing new to say.
    let again = run_claude_hook(
        &store,
        "user-prompt-submit",
        &json!({"session_id": "s1", "prompt": "fix the spreadsheet formulas in budget.xlsx"}),
    )
    .unwrap();
    assert!(again.is_none(), "{again:?}");

    // Another session hears about it again.
    let other = run_claude_hook(
        &store,
        "user-prompt-submit",
        &json!({"session_id": "s2", "prompt": "fix the spreadsheet formulas in budget.xlsx"}),
    )
    .unwrap();
    assert!(context(&other).contains("- xlsx:"));

    let dbg = run_claude_hook(
        &store,
        "user-prompt-submit",
        &json!({"session_id": "s1", "prompt": "the login test fails, find the root cause of the bug"}),
    )
    .unwrap();
    assert!(context(&dbg).contains("systematic-debugging"), "{dbg:?}");
}

#[test]
fn chit_chat_and_slash_commands_stay_silent() {
    let (_d, store) = setup();
    for p in [
        "merhaba nasılsın",
        "thanks, looks good",
        "/clear",
        "rename foo to bar in main.rs",
        "",
    ] {
        let out = run_claude_hook(
            &store,
            "user-prompt-submit",
            &json!({"session_id": "s1", "prompt": p}),
        )
        .unwrap();
        assert!(out.is_none(), "{p}: {out:?}");
    }
}

#[test]
fn session_start_brief_lists_decisions_and_skill_count() {
    let (d, store) = setup();
    let project_dir = d.path().join("proj");
    fs::create_dir_all(&project_dir).unwrap();
    let project = store.ensure_project_at(&project_dir).unwrap();
    store
        .remember(
            &project.id,
            serde_json::from_value(json!({
                "kind": "decision",
                "title": "Use SQLite WAL for the local store",
                "content": "Chosen for crash safety and single-file backups."
            }))
            .unwrap(),
        )
        .unwrap();
    let out = run_claude_hook(
        &store,
        "session-start",
        &json!({"session_id": "s9", "cwd": project_dir.display().to_string(), "source": "startup"}),
    )
    .unwrap();
    let text = context(&out);
    assert!(text.contains("Use SQLite WAL"), "{text}");
    assert!(text.contains("4 skills indexed"), "{text}");
    assert!(text.len() <= cortex_core::hooks::HOOK_MAX_CHARS + 4);
    assert_eq!(
        out.unwrap()["hookSpecificOutput"]["hookEventName"],
        "SessionStart"
    );
}

#[test]
fn unknown_event_is_an_error() {
    let (_d, store) = setup();
    assert!(run_claude_hook(&store, "pre-tool-use", &json!({})).is_err());
}

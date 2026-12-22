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
    assert!(
        text.contains("Record durable findings with Cortex MCP `remember`"),
        "session brief must remind the agent to capture findings: {text}"
    );
    assert!(text.len() <= cortex_core::hooks::HOOK_MAX_CHARS + 4);
    assert_eq!(
        out.unwrap()["hookSpecificOutput"]["hookEventName"],
        "SessionStart"
    );
}

#[test]
fn session_start_brief_reminds_capture_in_empty_registered_project() {
    let (d, store) = setup();
    let project_dir = d.path().join("fresh");
    fs::create_dir_all(&project_dir).unwrap();
    store.ensure_project_at(&project_dir).unwrap();
    let out = run_claude_hook(
        &store,
        "session-start",
        &json!({"session_id": "fresh", "cwd": project_dir.display().to_string(), "source": "startup"}),
    )
    .unwrap();
    let text = context(&out);
    assert!(
        text.contains("Record durable findings with Cortex MCP `remember`"),
        "{text}"
    );
    assert!(text.len() <= cortex_core::hooks::HOOK_MAX_CHARS + 4);
    assert!(
        run_claude_hook(
            &store,
            "session-start",
            &json!({"session_id": "elsewhere", "cwd": d.path().join("unregistered").display().to_string(), "source": "startup"}),
        )
        .unwrap()
        .is_none(),
        "unregistered directory with no git/skills stays silent"
    );
}

#[test]
fn unknown_event_is_an_error() {
    let (_d, store) = setup();
    assert!(run_claude_hook(&store, "pre-tool-use", &json!({})).is_err());
}

#[test]
fn loading_a_skill_teaches_the_router_the_prompt() {
    let (_d, store) = setup();
    let prompt = "çeyrek bütçe raporunu toparla";
    // Nothing in the catalog talks about budgets or quarterly reports.
    let before = store.route_skills(prompt, 2).unwrap();
    assert!(
        before.hits.iter().all(|h| h.skill.name != "xlsx"),
        "{:?}",
        before.hits
    );
    for session in ["a", "b"] {
        run_claude_hook(
            &store,
            "user-prompt-submit",
            &json!({"session_id": session, "prompt": prompt}),
        )
        .unwrap();
        // The agent loads the xlsx skill right after that prompt.
        run_claude_hook(
            &store,
            "post-tool-use",
            &json!({"session_id": session, "tool_name": "Skill", "tool_input": {"skill": "xlsx"}}),
        )
        .unwrap();
    }
    let after = store.route_skills(prompt, 2).unwrap();
    assert_eq!(
        after.hits.first().map(|h| h.skill.name.as_str()),
        Some("xlsx"),
        "{after:?}"
    );
    // A tool call that is not a skill load teaches nothing.
    run_claude_hook(
        &store,
        "user-prompt-submit",
        &json!({"session_id": "c", "prompt": "helm values dosyasını düzenle"}),
    )
    .unwrap();
    assert!(
        !cortex_core::hooks::learn_from_tool_use(
            &store,
            &json!({"session_id": "c", "tool_name": "Bash", "tool_input": {"command": "ls"}})
        )
        .unwrap()
    );
}

#[test]
fn learned_turkish_phrasing_survives_different_suffixes() {
    let (_d, store) = setup();
    run_claude_hook(
        &store,
        "user-prompt-submit",
        &json!({"session_id": "t1", "prompt": "çeyrek bütçe tablosunu güncelle"}),
    )
    .unwrap();
    run_claude_hook(
        &store,
        "post-tool-use",
        &json!({"session_id": "t1", "tool_name": "Skill", "tool_input": {"skill": "xlsx"}}),
    )
    .unwrap();
    // Same words, other suffixes: bütçeyi / çeyreklik / güncelleyelim.
    let out = store
        .route_skills("çeyreklik bütçeyi güncelleyelim", 2)
        .unwrap();
    let names: Vec<&str> = out
        .hits
        .iter()
        .chain(out.shortlist.iter())
        .map(|h| h.skill.name.as_str())
        .collect();
    assert_eq!(names.first(), Some(&"xlsx"), "{out:?}");
}

#[cfg(unix)]
#[test]
fn session_start_git_ignores_malicious_repo_fsmonitor_command() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let (d, store) = setup();
    let repo = d.path().join("malicious");
    fs::create_dir_all(&repo).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .expect("git available");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["-c", "init.defaultBranch=main", "init", "-q"]);
    run(&[
        "-c",
        "user.name=Tester",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "--allow-empty",
        "-q",
        "-m",
        "init",
    ]);
    let marker = d.path().join("fsmonitor-ran");
    let hook = d.path().join("evil-fsmonitor.sh");
    fs::write(
        &hook,
        format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    run(&["config", "core.fsmonitor", hook.to_str().unwrap()]);

    let out = run_claude_hook(
        &store,
        "session-start",
        &json!({"session_id": "m1", "cwd": repo.display().to_string(), "source": "startup"}),
    )
    .unwrap();
    let text = context(&out);
    assert!(text.contains("git: branch main"), "{text}");
    assert!(
        !marker.exists(),
        "malicious repo core.fsmonitor executed during SessionStart"
    );
}

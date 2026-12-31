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
    assert!(run_claude_hook(&store, "notification", &json!({})).is_err());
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

fn session_start(store: &Store, cwd: &Path, extra: serde_json::Value) -> Option<serde_json::Value> {
    let mut input = json!({"session_id": "s1", "cwd": cwd.display().to_string()});
    input
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    run_claude_hook(store, "session-start", &input).unwrap()
}

#[test]
fn stored_prompt_is_redacted_and_owner_only() {
    let (d, store) = setup();
    let secret = format!("sk-{}", "a1B2".repeat(10));
    run_claude_hook(
        &store,
        "user-prompt-submit",
        &json!({"session_id": "s1", "prompt": format!("fix the failing test, my key is {secret}")}),
    )
    .unwrap();
    let dir = d.path().join("data/hooks");
    let files: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert!(
        files
            .iter()
            .any(|p| p.extension().is_some_and(|e| e == "prompt"))
    );
    for path in files {
        assert!(
            !fs::read_to_string(&path).unwrap().contains(&secret),
            "{path:?}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{path:?}");
        }
    }
}

#[test]
fn session_brief_marks_memories_whose_file_changed() {
    let (d, store) = setup();
    let ws = d.path().join("proj");
    fs::create_dir_all(&ws).unwrap();
    fs::write(ws.join("auth.rs"), "fn login() {}\n").unwrap();
    let project = store.ensure_project_at(&ws).unwrap();
    store
        .remember(
            &project.id,
            serde_json::from_value(json!({
                "kind": "decision", "title": "Login uses cookies",
                "content": "Session cookies only.", "filePath": "auth.rs"
            }))
            .unwrap(),
        )
        .unwrap();
    let brief = || context(&session_start(&store, &ws, json!({"source": "startup"})));
    assert!(!brief().contains("STALE"), "{}", brief());
    fs::remove_file(ws.join("auth.rs")).unwrap();
    assert!(brief().contains("Login uses cookies [STALE"), "{}", brief());
}

#[test]
fn resumed_session_with_expired_cache_warns_the_user_only_when_it_costs() {
    let (d, store) = setup();
    let warn = |extra| {
        session_start(&store, d.path(), extra)
            .and_then(|v| v["systemMessage"].as_str().map(str::to_string))
    };
    let text = warn(json!({
        "source": "resume", "prompt_cache_likely_expired": true,
        "context_tokens": 142_500, "estimated_cache_write_usd": 0.888
    }))
    .unwrap();
    assert!(
        text.contains("142k tokens") && text.contains("$0.89"),
        "{text}"
    );
    for quiet in [
        json!({"source": "resume", "prompt_cache_likely_expired": false, "context_tokens": 142_500}),
        json!({"source": "resume", "prompt_cache_likely_expired": true, "context_tokens": 9_000}),
        json!({"source": "startup", "prompt_cache_likely_expired": true, "context_tokens": 142_500}),
        json!({"source": "resume"}),
    ] {
        assert_eq!(warn(quiet.clone()), None, "{quiet}");
    }
}

#[test]
fn compaction_keeps_goal_changed_files_last_check_and_decisions() {
    let (d, store) = setup();
    let ws = d.path().join("proj");
    fs::create_dir_all(&ws).unwrap();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(&ws)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    git(&["init", "-q"]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.invalid",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "start",
    ]);
    fs::write(ws.join("pay ment.rs"), "fn pay() {}\n").unwrap();
    let project = store.ensure_project_at(&ws).unwrap();
    store
        .remember(
            &project.id,
            serde_json::from_value(json!({
                "kind": "decision", "title": "Retry payments three times", "content": "Gateway flaps."
            }))
            .unwrap(),
        )
        .unwrap();
    store
        .record_verification(&project.id, None, "cargo test", None, "fail", None, None)
        .unwrap();
    for prompt in ["Make payment retries reliable", "Now add a test for it"] {
        run_claude_hook(
            &store,
            "user-prompt-submit",
            &json!({"session_id": "s1", "prompt": prompt}),
        )
        .unwrap();
    }
    let before = run_claude_hook(
        &store,
        "pre-compact",
        &json!({"session_id": "s1", "cwd": ws.display().to_string(), "trigger": "auto"}),
    )
    .unwrap()
    .unwrap();
    let before = before.as_str().expect("plain text").to_string();
    let after = context(&session_start(&store, &ws, json!({"source": "compact"})));
    for text in [&before, &after] {
        for part in [
            "Make payment retries reliable",
            "Now add a test for it",
            "pay ment.rs",
            "cargo test = fail",
            "Retry payments three times",
        ] {
            assert!(text.contains(part), "missing {part:?} in:\n{text}");
        }
    }
    assert!(after.len() <= cortex_core::hooks::HOOK_MAX_CHARS + 4);

    // A new session does not inherit the old goal.
    session_start(&store, &ws, json!({"source": "clear"}));
    let fresh = context(&session_start(&store, &ws, json!({"source": "compact"})));
    assert!(!fresh.contains("Make payment"), "{fresh}");
}

#[test]
fn a_new_session_deletes_state_of_sessions_older_than_two_days() {
    let (d, store) = setup();
    let prompt = |id: &str| {
        run_claude_hook(
            &store,
            "user-prompt-submit",
            &json!({"session_id": id, "prompt": "hello there"}),
        )
        .unwrap();
    };
    prompt("old");
    let old = d.path().join("data/hooks/old.goal");
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 24 * 3600);
    fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(past)
        .unwrap();
    prompt("new");
    assert!(!old.exists());
    assert!(d.path().join("data/hooks/new.goal").exists());
}

#[test]
fn long_decisions_do_not_push_dead_ends_out_after_compaction() {
    let (d, store) = setup();
    let ws = d.path().join("proj");
    fs::create_dir_all(&ws).unwrap();
    let project = store.ensure_project_at(&ws).unwrap();
    let save = |kind: &str, title: String| {
        let input = json!({"kind": kind, "title": title, "content": title});
        store
            .remember(&project.id, serde_json::from_value(input).unwrap())
            .unwrap();
    };
    for i in 0..3 {
        save("dead_end", format!("DEAD{i} {}", "word ".repeat(20)));
    }
    for i in 0..5 {
        save("decision", format!("D{i} {}", "word ".repeat(20)));
    }
    for prompt in ["first ", "latest "] {
        let input = json!({"session_id": "s1", "prompt": prompt.repeat(100)});
        run_claude_hook(&store, "user-prompt-submit", &input).unwrap();
    }
    let brief = context(&session_start(&store, &ws, json!({"source": "compact"})));
    assert_eq!(brief.matches("DEAD").count(), 3, "{brief}");
    let input = json!({"session_id": "s1", "cwd": ws, "trigger": "auto"});
    let summary = run_claude_hook(&store, "pre-compact", &input)
        .unwrap()
        .unwrap()
        .to_string();
    assert_eq!(summary.matches("DEAD").count(), 3, "{summary}");
}

#[test]
fn a_word_in_common_is_not_enough_for_a_skill() {
    let (_d, store) = setup();
    for p in [
        "add a services section to the readme",
        "the charts folder is empty, delete it",
        "write the release notes for this version",
    ] {
        let out = run_claude_hook(
            &store,
            "user-prompt-submit",
            &json!({"session_id": "s1", "prompt": p}),
        )
        .unwrap();
        assert!(out.is_none(), "{p}: {out:?}");
    }
    // One vague word may name a skill, but is no reason for its card.
    for p in ["charts", "services"] {
        let out = run_claude_hook(
            &store,
            "user-prompt-submit",
            &json!({"session_id": "s1", "prompt": p}),
        )
        .unwrap();
        assert!(!context(&out).contains("\n- "), "{p}: {out:?}");
    }
}

#[test]
fn the_brief_stays_small_and_repeats_nothing_the_host_already_shows() {
    let (d, store) = setup();
    let root = d.path().join("proj");
    fs::create_dir_all(&root).unwrap();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .current_dir(&root)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(ok.status.success(), "{ok:?}");
    };
    git(&["init", "-q"]);
    git(&[
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "first commit subject",
    ]);
    let project = store.ensure_project_at(&root).unwrap();
    for i in 0..60 {
        for kind in ["decision", "dead_end", "task"] {
            store
                .remember(
                    &project.id,
                    serde_json::from_value(json!({
                        "kind": kind,
                        "title": format!("{kind} number {i} {}", "about one long subject ".repeat(6)),
                        "content": format!("unique {kind} {i} {}", "details of it ".repeat(40)),
                    }))
                    .unwrap(),
                )
                .unwrap();
        }
    }
    let brief = |extra: serde_json::Value| context(&session_start(&store, &root, extra));
    let plain = brief(json!({}));
    assert!(plain.contains("first commit subject"), "{plain}");
    assert!(plain.contains("`remember`"), "{plain}");
    // A fixed number on purpose: every session pays for it.
    assert!(plain.chars().count() <= 2_600, "{}", plain.len());

    // Claude Code shows the branch and the last commits itself, and the
    // instruction file already says how to use Cortex.
    fs::write(
        root.join("CLAUDE.md"),
        cortex_core::integrations::managed_instruction_block(),
    )
    .unwrap();
    let claude = brief(json!({"hook_event_name": "SessionStart"}));
    assert!(claude.contains("decision number"), "{claude}");
    for repeated in ["first commit subject", "- git:", "`remember`"] {
        assert!(!claude.contains(repeated), "{repeated}: {claude}");
    }
}

#[test]
fn host_notifications_are_not_taken_for_the_users_request() {
    let (_d, store) = setup();
    let prompt = |text: &str| {
        run_claude_hook(
            &store,
            "user-prompt-submit",
            &json!({"session_id": "n1", "cwd": "/", "prompt": text}),
        )
        .unwrap()
    };
    prompt("change the colour of the header");

    // The words inside match an installed skill, but nobody asked for it.
    let done = "<task-notification>\n<task-id>b1</task-id>\n<summary>Background command \"fix the excel spreadsheet formulas\" completed</summary>\n</task-notification>";
    assert!(prompt(done).is_none());
    assert!(
        prompt(&format!(
            "[SYSTEM NOTIFICATION - NOT USER INPUT]\nAn automated event.\n\n{done}"
        ))
        .is_none()
    );

    let brief = |source: &str| {
        context(
            &run_claude_hook(
                &store,
                "session-start",
                &json!({"session_id": "n1", "cwd": "/", "source": source}),
            )
            .unwrap(),
        )
    };
    let after = brief("compact");
    assert!(after.contains("change the colour of the header"), "{after}");
    assert!(!after.contains("latest request"), "{after}");
    assert!(!after.contains("spreadsheet"), "{after}");

    // What the user types after a host block still counts, and only that.
    let out = prompt(
        "<system-reminder>\nkubernetes helm charts\n</system-reminder>\nexcel tablosundaki formülleri düzelt",
    );
    assert!(context(&out).contains("xlsx"));
    assert!(!context(&out).contains("helm"));
    let after = brief("compact");
    assert!(
        after.contains("latest request: excel tablosundaki"),
        "{after}"
    );

    // Markup the user wrote is not a host block.
    let out = prompt("<table> excel spreadsheet with formulas and charts");
    assert!(context(&out).contains("xlsx"), "{}", context(&out));
}

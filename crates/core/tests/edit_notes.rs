//! Short notes for the agent: names in the code that match a prompt, and what
//! an edit just did (unknown package, weaker test, copied function, files that
//! usually change together). Few per agent, each once.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use cortex_core::hooks::run_claude_hook;
use cortex_core::{CorePaths, Store};
use serde_json::{Value, json};

struct Env {
    _dir: tempfile::TempDir,
    store: Store,
    root: PathBuf,
    project: String,
}

fn setup(files: &[(&str, &str)]) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("proj");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        write(&root, path, text);
    }
    let project = store.ensure_project_at(&root).unwrap().id;
    store.index_code(&project).unwrap();
    Env {
        _dir: dir,
        store,
        root,
        project,
    }
}

fn write(root: &Path, path: &str, text: &str) {
    let p = root.join(path);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn note(out: Option<Value>) -> String {
    out.map(|v| {
        v["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    })
    .unwrap_or_default()
}

impl Env {
    fn prompt(&self, session: &str, text: &str) -> String {
        note(
            run_claude_hook(
                &self.store,
                "user-prompt-submit",
                &json!({"session_id": session, "cwd": self.root, "prompt": text}),
            )
            .unwrap(),
        )
    }

    /// The host replaces the whole file.
    fn write_file(&self, who: Value, path: &str, text: &str) -> String {
        let old = fs::read_to_string(self.root.join(path)).ok();
        write(&self.root, path, text);
        let mut input = json!({"session_id": "s", "cwd": self.root, "tool_name": "Write",
            "tool_input": {"file_path": self.root.join(path), "content": text},
            "tool_response": {"originalFile": old}});
        for (k, v) in who.as_object().unwrap() {
            input[k] = v.clone();
        }
        note(run_claude_hook(&self.store, "post-tool-use", &input).unwrap())
    }

    fn edit(&self, path: &str, old: &str, new: &str) -> String {
        let file = self.root.join(path);
        let text = fs::read_to_string(&file).unwrap().replacen(old, new, 1);
        fs::write(&file, text).unwrap();
        note(
            run_claude_hook(
                &self.store,
                "post-tool-use",
                &json!({"session_id": "s", "cwd": self.root, "tool_name": "Edit",
                    "tool_input": {"file_path": file, "old_string": old, "new_string": new}}),
            )
            .unwrap(),
        )
    }
}

const ORDERS: &str = "export class OrderStateMachine {\n  next() { return 1; }\n}\nexport function cancelOrder(id: string) { return id; }\nexport function invoiceTotal(a: number) { return a; }\nexport function invoiceNumber(a: number) { return a; }\n";

#[test]
fn a_turkish_prompt_finds_the_names_in_the_code() {
    let e = setup(&[("src/order.ts", ORDERS)]);
    let text = e.prompt("a", "sipariş state machine'ini düzelt");
    assert!(text.contains("OrderStateMachine"), "{text}");
    assert!(text.contains("src/order.ts:1"), "{text}");
    // Said once.
    assert_eq!(e.prompt("a", "sipariş state machine'ini düzelt"), "");
    // One word is enough when it is long and names more than one thing.
    assert!(
        e.prompt("b", "invoice ekranı bozuk")
            .contains("invoiceTotal")
    );
}

#[test]
fn weak_matches_and_known_names_stay_silent() {
    let e = setup(&[("src/order.ts", ORDERS)]);
    for prompt in [
        "merhaba, nasıl gidiyor",
        "deploy to PRODUCTION",
        "what does this do",
        // One short or unique word proves nothing.
        "cancel the subscription mail",
        // The agent already has the exact name.
        "rename OrderStateMachine",
        "/clear",
    ] {
        assert_eq!(e.prompt("s", prompt), "", "{prompt}");
    }
    // An agent that already uses the code index needs no pointer to it.
    run_claude_hook(
        &e.store,
        "post-tool-use",
        &json!({"session_id": "s", "cwd": e.root, "tool_name": "mcp__cortex__code", "tool_input": {"action": "search"}}),
    )
    .unwrap();
    assert_eq!(e.prompt("s", "sipariş state machine'ini düzelt"), "");
}

#[test]
fn an_import_of_an_unknown_package_is_named() {
    let e = setup(&[
        (
            "package.json",
            r#"{"name":"app","dependencies":{"react":"19"},"devDependencies":{"@types/node":"1"}}"#,
        ),
        (
            "package-lock.json",
            r#"{"packages":{"node_modules/scheduler":{}}}"#,
        ),
        ("node_modules/left-pad/package.json", "{}"),
        (
            "tsconfig.json",
            "{\"compilerOptions\":{\"paths\":{\"@app/*\":[\"./src/*\"]}}}",
        ),
        ("src/a.ts", "import React from 'react';\n"),
    ]);
    let fine = "import React from 'react';\nimport { jsx } from 'react/jsx-runtime';\nimport fs from 'node:fs';\nimport path from 'path';\nimport x from './b';\nimport y from '@app/z';\nimport s from 'scheduler';\nimport l from 'left-pad';\n";
    assert_eq!(e.write_file(json!({}), "src/a.ts", fine), "");
    let text = e.write_file(
        json!({}),
        "src/a.ts",
        &format!("{fine}import {{ q }} from '@acme/quick-retry/lib';\n"),
    );
    assert!(text.contains("@acme/quick-retry"), "{text}");
    assert!(!text.contains("left-pad"), "{text}");
}

#[test]
fn python_imports_are_checked_against_modules_and_manifests() {
    let e = setup(&[
        (
            "requirements.txt",
            "requests==2\nPyYAML>=6\n# fastjsonx: too slow\n",
        ),
        ("pkg/util.py", "x = 1\n"),
        ("pkg/main.py", "import os\n"),
    ]);
    let fine = "import os, sys\nimport requests\nimport yaml\nfrom pkg import util\nfrom . import util\nimport util\n";
    assert_eq!(e.write_file(json!({}), "pkg/main.py", fine), "");
    let text = e.write_file(
        json!({}),
        "pkg/main.py",
        &format!("{fine}from fastjsonx import loads\n"),
    );
    assert!(text.contains("fastjsonx"), "{text}");
}

#[test]
fn skipped_tests_and_silenced_checks_are_named() {
    let e = setup(&[(
        "tests/a.test.ts",
        "it('adds', () => { expect(1).toBe(1); expect(2).toBe(2); });\n",
    )]);
    let text = e.edit("tests/a.test.ts", "it('adds'", "it.skip('adds'");
    assert!(text.contains("skip"), "{text}");
    let e = setup(&[(
        "tests/a.test.ts",
        "it('adds', () => { expect(1).toBe(1); expect(2).toBe(2); });\n",
    )]);
    let text = e.edit("tests/a.test.ts", " expect(2).toBe(2);", "");
    assert!(text.contains("assertion"), "{text}");
    // Removing a silencer is good news.
    let e = setup(&[("src/a.ts", "// @ts-ignore\nconst a = 1;\n")]);
    assert_eq!(e.edit("src/a.ts", "// @ts-ignore\n", ""), "");
}

const HASHING: &str = "pub fn short_hash(input: &[u8]) -> String {\n    let digest = blake3::hash(input);\n    let mut out = String::new();\n    for byte in digest.as_bytes().iter().take(6) {\n        out.push_str(&format!(\"{byte:02x}\"));\n    }\n    out\n}\n";

#[test]
fn a_new_copy_of_an_existing_function_is_named() {
    let e = setup(&[("src/hash.rs", HASHING), ("src/lib.rs", "mod hash;\n")]);
    let copy = HASHING
        .replace("short_hash", "id_digest")
        .replace("digest", "sum");
    let text = e.write_file(json!({}), "src/ids.rs", &copy);
    assert!(
        text.contains("short_hash") && text.contains("src/hash.rs:1"),
        "{text}"
    );
    // Something else of the same size is not a copy.
    let e = setup(&[("src/hash.rs", HASHING)]);
    let other = "pub fn parse(input: &str) -> Option<u32> {\n    let mut parts = input.split(':');\n    let head = parts.next()?;\n    if head != \"v\" {\n        return None;\n    }\n    parts.next()?.trim().parse().ok()\n}\n";
    assert_eq!(e.write_file(json!({}), "src/ids.rs", other), "");
    // The same loop around another purpose is not one either.
    let near = "pub fn list_names(input: &[File]) -> String {\n    let mut out = String::new();\n    for file in input.iter().take(6) {\n        out.push_str(&format!(\"{}, \", file.name()));\n    }\n    out\n}\n";
    assert_eq!(e.write_file(json!({}), "src/ids.rs", near), "");
}

#[test]
fn the_same_silencer_in_many_files_is_mentioned_once() {
    let e = setup(&[("a.py", "import x\n"), ("b.py", "import y\n")]);
    let text = e.edit("a.py", "import x\n", "import x  # type: ignore\n");
    assert!(text.contains("silences"), "{text}");
    assert_eq!(
        e.edit("b.py", "import y\n", "import y  # type: ignore\n"),
        ""
    );
}

/// `a.rs` in `all` commits, `b.rs` in the first `both` of them.
fn history(both: usize, all: usize) -> Env {
    let e = setup(&[("a.rs", "fn a() {}\n"), ("b.rs", "fn b() {}\n")]);
    git(&e.root, &["init", "-q"]);
    for i in 0..all {
        write(&e.root, "a.rs", &format!("fn a() {{}}\n// {i}\n"));
        if i < both {
            write(&e.root, "b.rs", &format!("fn b() {{}}\n// {i}\n"));
        }
        git(&e.root, &["add", "a.rs"]);
        if i < both {
            git(&e.root, &["add", "b.rs"]);
        }
        git(&e.root, &["commit", "-qm", "x"]);
    }
    e
}

#[test]
fn only_a_strong_habit_is_worth_a_note() {
    for (both, all, named) in [(4, 4, false), (5, 10, false), (8, 10, true)] {
        let e = history(both, all);
        let last = format!("// {}", all - 1);
        let text = e.edit("a.rs", &last, "// new");
        assert_eq!(text.contains("b.rs"), named, "{both} of {all}: {text}");
    }
}

fn git(root: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(ok.status.success(), "{args:?}: {ok:?}");
}

#[test]
fn files_that_change_together_are_named_and_shown_in_the_plan() {
    let e = setup(&[
        ("a.rs", "fn a() {}\n"),
        ("b.rs", "fn b() {}\n"),
        ("c.rs", "fn c() {}\n"),
    ]);
    git(&e.root, &["init", "-q"]);
    for i in 0..5 {
        write(&e.root, "a.rs", &format!("fn a() {{}}\n// {i}\n"));
        write(&e.root, "b.rs", &format!("fn b() {{}}\n// {i}\n"));
        if i == 0 {
            write(&e.root, "c.rs", "fn c() { }\n");
        }
        git(&e.root, &["add", "-A"]);
        git(&e.root, &["commit", "-qm", "x"]);
    }
    let text = e.edit("a.rs", "// 4", "// 5");
    assert!(text.contains("b.rs") && !text.contains("c.rs"), "{text}");
    let plan = e
        .store
        .code_change_plan(
            &e.project,
            cortex_core::code_index::CodePlanTarget {
                file: Some("a.rs".into()),
                ..Default::default()
            },
            None,
            8,
        )
        .unwrap();
    assert!(plan.contains("b.rs (5 of 5 commits)"), "{plan}");
}

#[test]
fn each_agent_gets_five_notes_and_a_fresh_allowance_after_compaction() {
    let e = setup(&[("package.json", r#"{"name":"app"}"#), ("a.ts", "")]);
    let run = |who: Value, from: usize| {
        (from..from + 8)
            .filter(|i| {
                let text = format!("import x from 'ghost-{i}';\n");
                !e.write_file(who.clone(), "a.ts", &text).is_empty()
            })
            .count()
    };
    assert_eq!(run(json!({}), 0), 5);
    assert_eq!(run(json!({"agent_id": "sub-1"}), 0), 5);
    assert_eq!(run(json!({}), 20), 0);
    run_claude_hook(
        &e.store,
        "session-start",
        &json!({"session_id": "s", "cwd": e.root, "source": "compact"}),
    )
    .unwrap();
    assert_eq!(run(json!({}), 20), 5);
}

#[test]
fn a_context_pack_lists_functions_that_may_already_do_the_job() {
    let mut files = vec![(
        "src/hash.rs".to_string(),
        format!("/// Six hex bytes of a BLAKE3 digest. Not for security.\n{HASHING}"),
    )];
    for i in 0..6 {
        files.push((
            format!("src/h{i}.rs"),
            format!("/// Digest variant number {i}.\npub fn hash_variant_{i}(input: &[u8]) -> usize {{\n{}    input.len()\n}}\n", "    let _ = input.len() * 2 + 17;\n".repeat(30)),
        ));
    }
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let e = setup(&refs);
    let pack = e
        .store
        .build_context_pack(
            &e.project,
            "add a hash variant for the input digest",
            2000,
            &[],
        )
        .unwrap();
    assert!(pack.text.contains("Existing functions"), "{}", pack.text);
    assert!(pack.text.contains("Digest variant number"), "{}", pack.text);
}

#[test]
fn guides_of_installed_packages_need_permission() {
    let e = setup(&[
        (
            "package.json",
            r#"{"dependencies": {"@acme/router": "1", "plain": "1", "outside": "1"}}"#,
        ),
        (
            "node_modules/@acme/router/package.json",
            r#"{"version": "1.2.3"}"#,
        ),
        (
            "node_modules/@acme/router/skills/router/SKILL.md",
            "---\nname: router\n---\nUse it.",
        ),
        (
            "node_modules/@acme/router/skills/router/links/SKILL.md",
            "---\nname: links\n---\nUse it.",
        ),
        ("node_modules/plain/package.json", "{}"),
        (
            "src/a.ts",
            "import { go } from '@acme/router';\nexport const x = 1;\n",
        ),
    ]);
    #[cfg(unix)]
    {
        let away = e.root.parent().unwrap().join("away");
        write(&away, "llms.txt", "# hello");
        std::os::unix::fs::symlink(&away, e.root.join("node_modules/outside")).unwrap();
    }
    let found = e.store.package_guides(&e.project).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        (
            found[0].version.as_str(),
            found[0].allowed,
            found[0].guides.len()
        ),
        ("1.2.3", false, 2)
    );
    assert!(!e.edit("src/a.ts", "x = 1", "x = 2").contains("guide"));

    e.store
        .allow_package_guides(&e.project, "@acme/router", true)
        .unwrap();
    let text = e.edit("src/a.ts", "x = 2", "x = 3");
    assert!(
        text.contains("node_modules/@acme/router/skills/router/SKILL.md"),
        "{text}"
    );
    assert!(text.contains("1.2.3") && text.contains("1 more"), "{text}");
    assert_eq!(e.edit("src/a.ts", "x = 3", "x = 4"), "");
    e.store
        .allow_package_guides(&e.project, "@acme/router", false)
        .unwrap();
    assert!(!e.store.package_guides(&e.project).unwrap()[0].allowed);
    assert!(
        e.store
            .allow_package_guides(&e.project, "../x", true)
            .is_err()
    );
}

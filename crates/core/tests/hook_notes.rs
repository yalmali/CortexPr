//! Opt-in hook notes: one remembered decision/dead end per touched file, and
//! likely tests after a function body changes.

use std::fs;
use std::path::{Path, PathBuf};

use cortex_core::hooks::run_claude_hook;
use cortex_core::model::RememberInput;
use cortex_core::{CorePaths, Store};
use serde_json::{Value, json};

struct Env {
    _dir: tempfile::TempDir,
    store: Store,
    root: PathBuf,
    project: String,
}

fn write(root: &Path, path: &str, text: &str) {
    let p = root.join(path);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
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
    fn remember_file(
        &self,
        kind: &str,
        title: &str,
        path: &str,
        tags: &[&str],
        status: Option<&str>,
        capture: bool,
    ) -> String {
        self.store
            .remember(
                &self.project,
                RememberInput {
                    kind: Some(kind.into()),
                    title: title.into(),
                    content: format!("details about {title}"),
                    file_path: Some(path.into()),
                    tags: tags.iter().map(|t| t.to_string()).collect(),
                    status: status.map(str::to_string),
                    capture,
                    ..Default::default()
                },
            )
            .unwrap()
            .node
            .id
    }

    fn read(&self, session: &str, path: &str) -> String {
        note(
            run_claude_hook(
                &self.store,
                "post-tool-use",
                &json!({
                    "session_id": session,
                    "cwd": self.root,
                    "tool_name": "Read",
                    "tool_input": {"file_path": self.root.join(path)}
                }),
            )
            .unwrap(),
        )
    }

    fn write_file(&self, session: &str, path: &str, text: &str) -> String {
        write(&self.root, path, text);
        note(
            run_claude_hook(
                &self.store,
                "post-tool-use",
                &json!({
                    "session_id": session,
                    "cwd": self.root,
                    "tool_name": "Write",
                    "tool_input": {"file_path": self.root.join(path), "content": text}
                }),
            )
            .unwrap(),
        )
    }

    fn edit(&self, session: &str, path: &str, old: &str, new: &str) -> String {
        let file = self.root.join(path);
        let text = fs::read_to_string(&file).unwrap().replacen(old, new, 1);
        fs::write(&file, text).unwrap();
        note(
            run_claude_hook(
                &self.store,
                "post-tool-use",
                &json!({
                    "session_id": session,
                    "cwd": self.root,
                    "tool_name": "Edit",
                    "tool_input": {
                        "file_path": file,
                        "old_string": old,
                        "new_string": new
                    }
                }),
            )
            .unwrap(),
        )
    }
}

#[test]
fn file_notes_are_off_by_default_then_one_line_once_per_session_and_file() {
    let e = setup(&[
        ("src/a.ts", "export const a = 1;\n"),
        ("src/b.ts", "export const b = 2;\n"),
    ]);
    e.remember_file(
        "decision",
        "Use sqlite for storage",
        "src/a.ts",
        &[],
        None,
        false,
    );
    e.remember_file(
        "dead_end",
        "Do not retry the socket",
        "src/a.ts",
        &[],
        None,
        false,
    );
    e.remember_file(
        "decision",
        "Keep the cache local",
        "src/b.ts",
        &[],
        None,
        false,
    );

    assert_eq!(e.read("s1", "src/a.ts"), "", "off by default");
    e.store.set_setting_str("hooks.file_notes", "true").unwrap();

    let first = e.read("s1", "src/a.ts");
    assert!(
        first.contains("dead end") && first.contains("Do not retry"),
        "{first}"
    );
    assert!(
        !first.contains("Use sqlite"),
        "dead end comes first: {first}"
    );
    assert!(!first.contains('\n'), "one line only: {first}");
    assert_eq!(e.read("s1", "src/a.ts"), "", "once per session and file");
    assert!(e.read("s2", "src/a.ts").contains("Do not retry"));

    let decision = e.read("s1", "src/b.ts");
    assert!(
        decision.contains("decision") && decision.contains("Keep the cache local"),
        "{decision}"
    );
}

#[test]
fn file_notes_skip_secret_superseded_stale_and_unapproved_memories() {
    let e = setup(&[
        ("src/secret.ts", "export const s = 1;\n"),
        ("src/old.ts", "export const o = 1;\n"),
        ("src/stale.ts", "export const x = 1;\n"),
        ("src/pending.ts", "export const p = 1;\n"),
    ]);
    e.remember_file(
        "decision",
        "Secret choice",
        "src/secret.ts",
        &["secret"],
        None,
        false,
    );
    e.remember_file(
        "decision",
        "Old choice",
        "src/old.ts",
        &[],
        Some("superseded"),
        false,
    );
    e.remember_file("decision", "Stale choice", "src/stale.ts", &[], None, false);
    e.remember_file(
        "decision",
        "Pending choice",
        "src/pending.ts",
        &[],
        None,
        true,
    );
    write(&e.root, "src/stale.ts", "export const x = 2;\n");
    e.store.set_setting_str("hooks.file_notes", "true").unwrap();
    for path in [
        "src/secret.ts",
        "src/old.ts",
        "src/stale.ts",
        "src/pending.ts",
    ] {
        assert_eq!(e.read("s", path), "", "{path}");
    }
}

#[test]
fn file_notes_count_toward_the_five_note_budget() {
    let files: Vec<(String, String)> = (0..6)
        .map(|i| {
            (
                format!("src/f{i}.ts"),
                format!("export const f{i} = {i};\n"),
            )
        })
        .collect();
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let e = setup(&refs);
    for i in 0..6 {
        e.remember_file(
            "decision",
            &format!("Decision for file {i}"),
            &format!("src/f{i}.ts"),
            &[],
            None,
            false,
        );
    }
    e.store.set_setting_str("hooks.file_notes", "true").unwrap();
    let got = (0..6)
        .filter(|i| !e.read("s", &format!("src/f{i}.ts")).is_empty())
        .count();
    assert_eq!(got, 5, "the normal hint budget applies");
    assert!(
        !e.read("fresh", "src/f5.ts").is_empty(),
        "another session has its own allowance"
    );
}

#[test]
fn file_notes_also_show_after_a_write() {
    let e = setup(&[("src/existing.ts", "export const e = 1;\n")]);
    e.remember_file(
        "decision",
        "New module uses the old API",
        "src/new.ts",
        &[],
        None,
        false,
    );
    e.store.set_setting_str("hooks.file_notes", "true").unwrap();
    let text = e.write_file("s", "src/new.ts", "export const n = 1;\n");
    assert!(text.contains("New module uses the old API"), "{text}");
}

const SOURCE: &str = "export function cancelOrder(id: string) { return id; }\n";

fn test_file(i: usize) -> String {
    format!(
        "import {{ cancelOrder }} from '../src/order';\nexport function testCancelOrder{i}() {{ return cancelOrder('x'); }}\n"
    )
}

#[test]
fn related_tests_are_off_by_default_then_name_at_most_three() {
    let tests: Vec<(String, String)> = (1..=4)
        .map(|i| (format!("tests/t{i}.test.ts"), test_file(i)))
        .collect();
    let mut files: Vec<(String, String)> = vec![("src/order.ts".into(), SOURCE.into())];
    files.extend(tests);
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let e = setup(&refs);

    assert_eq!(
        e.edit("s", "src/order.ts", "return id;", "return id.trim();"),
        "",
        "off by default"
    );
    e.store
        .set_setting_str("hooks.related_tests", "true")
        .unwrap();
    let text = e.edit(
        "s",
        "src/order.ts",
        "return id.trim();",
        "return id.trim().toLowerCase();",
    );
    assert!(text.contains("tests/t1.test.ts"), "{text}");
    assert!(text.contains("cancelOrder"), "{text}");
    assert!(!text.contains('\n'), "one line: {text}");
    assert!(text.matches("tests/t").count() <= 3, "at most 3: {text}");
    assert!(
        cortex_core::util::estimate_tokens(&text) < 100,
        "under 100 tokens: {text}"
    );
}

#[test]
fn related_tests_stay_silent_for_non_function_edits_and_without_tests() {
    let e = setup(&[(
        "src/only.ts",
        "// note\nexport function lonely(id: string) { return id; }\n",
    )]);
    e.store
        .set_setting_str("hooks.related_tests", "true")
        .unwrap();
    assert_eq!(e.edit("s", "src/only.ts", "// note", "// other"), "");
    assert_eq!(
        e.edit("s", "src/only.ts", "return id;", "return id.trim();"),
        "",
        "no tests found stays silent"
    );
}

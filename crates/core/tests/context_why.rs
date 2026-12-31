use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::context::ContextPackOptions;
use cortex_core::model::RememberInput;
use cortex_core::store::Store;
use cortex_core::util::estimate_tokens;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    pid: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    store.set_setting_str("skills.suggest", "false").unwrap();
    store
        .set_setting_str("context.include_code", "false")
        .unwrap();
    Fixture {
        _dir: dir,
        store,
        pid,
    }
}

fn remember(f: &Fixture, title: &str, content: &str, file_path: Option<&str>) -> String {
    f.store
        .remember(
            &f.pid,
            RememberInput {
                kind: Some("fact".into()),
                title: title.into(),
                content: content.into(),
                file_path: file_path.map(str::to_string),
                ..Default::default()
            },
        )
        .unwrap()
        .node
        .id
}

fn line_for<'a>(text: &'a str, id: &str) -> &'a str {
    text.lines()
        .find(|line| line.contains(&format!("[{id}]")))
        .unwrap_or_else(|| panic!("item {id} missing from pack:\n{text}"))
}

#[test]
fn item_names_matched_words_unless_named_by_file() {
    let f = fixture();
    let text_item = remember(
        &f,
        "SQLite WAL concurrency",
        "SQLite WAL lets readers run while a writer commits frames.",
        Some("src/db.rs"),
    );
    let named_item = remember(
        &f,
        "Session cookie lifetime",
        "Cookies expire after 15 minutes of inactivity.",
        Some("src/auth/session.rs"),
    );

    let pack = f
        .store
        .build_context_pack(&f.pid, "sqlite wal", 900, &[])
        .unwrap();
    let line = line_for(&pack.text, &text_item);
    assert!(
        line.contains("[why:sqlite,wal]"),
        "text-matched item must name its words: {line}"
    );

    let pack = f
        .store
        .build_context_pack(&f.pid, "session src/auth/session.rs", 900, &[])
        .unwrap();
    let line = line_for(&pack.text, &named_item);
    assert!(
        !line.contains("[why:"),
        "file-named item must not repeat matched words: {line}"
    );

    let plain = f
        .store
        .build_context_pack_with(
            &f.pid,
            "sqlite wal",
            900,
            &[],
            &ContextPackOptions {
                explain: false,
                ..Default::default()
            },
        )
        .unwrap();
    let explained = f
        .store
        .build_context_pack_with(
            &f.pid,
            "sqlite wal",
            900,
            &[],
            &ContextPackOptions {
                explain: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(plain.text, explained.text);
}

#[test]
fn pack_without_related_memory_says_so_in_one_line() {
    let f = fixture();
    remember(
        &f,
        "Garden almanac",
        "Tomatoes need sun and water in summer.",
        None,
    );
    let pack = f
        .store
        .build_context_pack(&f.pid, "zzzxq plmnb vcxsd qwert", 600, &[])
        .unwrap();
    assert_eq!(pack.items_count, 0);
    assert_eq!(pack.abstain_reason.as_deref(), Some("nothing_known"));
    let lines: Vec<&str> = pack
        .text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert_eq!(lines.len(), 2, "header + one short line: {}", pack.text);
    assert_eq!(lines[1], "No stored memory matched this task.");
}

fn strip_why(text: &str) -> String {
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        let (body, newline) = match line.strip_suffix('\n') {
            Some(body) => (body, "\n"),
            None => (line, ""),
        };
        if let Some(at) = body.find(" [why:") {
            let rest = &body[at..];
            if let Some(close) = rest.find(']') {
                out.push_str(&body[..at]);
                out.push_str(&rest[close + 1..]);
                out.push_str(newline);
                continue;
            }
        }
        out.push_str(line);
    }
    out
}

#[test]
fn why_selected_growth_stays_within_three_percent_average() {
    let f = fixture();
    let filler = "The clinic scheduling service keeps these operational notes for every location. ";
    for (i, word) in ["zephyr", "quartz", "cobalt", "harbor"]
        .into_iter()
        .enumerate()
    {
        let content = format!(
            "{filler}{filler}{word} marker note {i}. {}",
            "Extra stable detail for this record. ".repeat(12)
        );
        remember(&f, &format!("{word} procedure"), &content, None);
    }
    let mut growths = Vec::new();
    for word in ["zephyr", "quartz", "cobalt", "harbor"] {
        let pack = f.store.build_context_pack(&f.pid, word, 900, &[]).unwrap();
        assert!(pack.items_count >= 1, "{}", pack.text);
        assert!(
            pack.text.contains(" [why:"),
            "expected a why suffix: {}",
            pack.text
        );
        let without = strip_why(&pack.text);
        let with_tokens = estimate_tokens(&pack.text);
        let without_tokens = estimate_tokens(&without);
        growths.push((with_tokens as f64 - without_tokens as f64) / without_tokens as f64);
    }
    let average = growths.iter().sum::<f64>() / growths.len() as f64;
    assert!(
        average <= 0.03,
        "average pack growth {:.3} exceeds 3%: {growths:?}",
        average
    );
}

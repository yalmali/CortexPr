//! The pages of this computer, used on a project in a temporary folder.

use std::path::PathBuf;
use std::time::Duration;

use rust_glass::input::{Event, Key};

use super::hand::Hand;
use super::{pump, save};
use crate::here::settings::TABS;
use crate::shell::Page;

const CODE: &str = "/// Adds the tax.\npub fn total_price(net: u64) -> u64 {\n    net + net / 5\n}\n\n\
                    pub fn receipt(net: u64) -> String {\n    format!(\"{}\", total_price(net))\n}\n";

/// A window at `page` with a small project. None without graphics.
fn opened(page: Page) -> Option<(Hand, PathBuf)> {
    let mut hand = Hand::new(Page::Overview)?;
    let root = hand.folder.path().join("shop");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), CODE).unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"shop\"\n").unwrap();
    hand.types("Folder path", root.to_str().unwrap());
    hand.press("Open project");
    hand.misses("Folder path");
    hand.shell.show(page);
    Some((hand, root))
}

fn key(hand: &mut Hand, key: Key) {
    hand.step(&[Event::Key(key)]);
    hand.step(&[]);
}

/// Once everything that moves has come to rest.
fn picture(hand: &mut Hand, name: &str) {
    if std::env::var_os("CORTEX_APP_SHOTS").is_some() {
        pump(&mut hand.head, &mut hand.shell, Duration::from_secs(4));
        save(&mut hand.head, name);
    }
}

/// With `CORTEX_APP_SHOTS` as a folder, pictures of the pages are left there.
#[test]
fn every_page_of_this_computer_is_drawn() {
    let Some(mut hand) = Hand::new(Page::Overview) else {
        return;
    };
    pump(&mut hand.head, &mut hand.shell, Duration::from_millis(400));
    save(&mut hand.head, "Welcome");
    let mut faults = hand.faults("Welcome");
    crate::here::start::demo(&mut hand.shell);
    pump(&mut hand.head, &mut hand.shell, Duration::from_millis(1500));
    for page in [
        Page::Overview,
        Page::Map,
        Page::Ledger,
        Page::Lab,
        Page::Usage,
        Page::Workspace,
        Page::Checkpoints,
        Page::Tools,
    ] {
        hand.shell.show(page);
        pump(&mut hand.head, &mut hand.shell, Duration::from_millis(500));
        save(&mut hand.head, &format!("{page:?}"));
        faults.extend(hand.faults(&format!("{page:?}")));
    }
    for tab in TABS {
        crate::here::settings::go(&mut hand.shell, tab);
        pump(&mut hand.head, &mut hand.shell, Duration::from_millis(500));
        save(&mut hand.head, &format!("Settings-{tab}"));
        faults.extend(hand.faults(tab));
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
    assert!(
        hand.shell.here.project.is_some(),
        "the example did not open"
    );
}

#[test]
fn a_folder_that_is_not_there_is_told() {
    let Some(mut hand) = Hand::new(Page::Overview) else {
        return;
    };
    hand.types("Folder path", "not/whole");
    hand.press("Open project");
    hand.sees("absolute");
    let missing = hand.folder.path().join("missing");
    hand.types("Folder path", missing.to_str().unwrap());
    hand.press("Open project");
    hand.sees("missing");
    assert!(hand.is_seen("Open project"));
}

#[test]
fn a_snapshot_brings_the_files_back() {
    let Some((mut hand, root)) = opened(Page::Checkpoints) else {
        return;
    };
    hand.types("Label", "before the change");
    hand.press("Create checkpoint");
    hand.sees("before the change");
    std::fs::write(root.join("src/lib.rs"), "broken").unwrap();
    std::fs::write(root.join("new.txt"), "new").unwrap();
    hand.press("Rollback…");
    hand.sees("before the change");
    assert_eq!(
        std::fs::read_to_string(root.join("src/lib.rs")).unwrap(),
        "broken"
    );
    hand.press("Roll back now");
    hand.misses("Roll back now");
    assert_eq!(
        std::fs::read_to_string(root.join("src/lib.rs")).unwrap(),
        CODE
    );
    assert!(!root.join("new.txt").exists());
}

#[test]
fn code_is_indexed_found_and_read() {
    let Some((mut hand, _)) = opened(Page::Settings) else {
        return;
    };
    crate::here::settings::go(&mut hand.shell, "code");
    hand.press("Index now");
    hand.types(
        "Search symbols (e.g. estimate_tokens, Store::remember)…",
        "total_price",
    );
    hand.press("Search");
    hand.sees("src/lib.rs:2-4");
    hand.press("Read block");
    hand.sees("format!(\"{}\", total_price(net))");
    hand.press("Refs");
    hand.sees("receipt");
}

#[test]
fn a_memory_is_written_and_found_from_every_page() {
    let Some((mut hand, _)) = opened(Page::Overview) else {
        return;
    };
    crate::here::memory::add(&mut hand.shell);
    hand.types("Title", "Prices are without tax");
    hand.types("Content", "The shop keeps net prices and adds a fifth.");
    hand.press("Save memory");
    hand.misses("Save memory");
    hand.shell.show(Page::Tools);
    hand.shell.here.palette.open = true;
    hand.types("Command palette", "net prices");
    hand.sees("Prices are without tax");
    key(&mut hand, Key::Enter);
    hand.sees("The shop keeps net prices");
}

#[test]
fn a_memory_is_edited_merged_and_deleted() {
    let Some((mut hand, _)) = opened(Page::Overview) else {
        return;
    };
    let write = |hand: &mut Hand, title: &str, content: &str| {
        crate::here::memory::add(&mut hand.shell);
        hand.types("Title", title);
        hand.types("Content", content);
        hand.press("Save memory");
        hand.misses("Save memory");
        hand.sees(content);
    };
    write(&mut hand, "Net prices in the shop", "Prices are kept net.");
    write(&mut hand, "Shop prices", "The shop adds a fifth.");
    hand.press("Edit…");
    hand.types("Title", "Shop prices and tax");
    picture(&mut hand, "Memory-edit");
    hand.press("Save changes");
    hand.misses("Save changes");
    hand.sees("Shop prices and tax");

    hand.press("Merge…");
    hand.types("Search memories to merge", "net prices");
    hand.press("Net prices in the shop");
    hand.sees("The shop adds a fifth.\n\nPrices are kept net.");
    picture(&mut hand, "Memory-merge");
    hand.press("Merge");
    hand.misses("Merge two memories");
    let count = |hand: &Hand| {
        let store = hand.shell.store.lock().unwrap();
        let project = store.list_projects().unwrap()[0].id.clone();
        let found = store.find_memories(&project, "shop prices net", None, 9);
        found.unwrap().hits.len()
    };
    assert_eq!(count(&hand), 1);

    hand.press("Delete…");
    picture(&mut hand, "Memory-delete");
    hand.press("Delete for good");
    hand.misses("Delete for good");
    assert_eq!(count(&hand), 0);
}

#[test]
fn a_person_sees_what_going_back_changes() {
    let Some((mut hand, root)) = opened(Page::Checkpoints) else {
        return;
    };
    hand.press("Create checkpoint");
    hand.sees("Rollback…");
    std::fs::write(root.join("src/lib.rs"), "pub fn other() {}\n").unwrap();
    std::fs::write(root.join("later.txt"), "made later\n").unwrap();
    hand.press("Rollback…");
    hand.press("src/lib.rs");
    hand.sees("- pub fn other() {}");
    hand.press("later.txt");
    hand.sees("- made later");
    picture(&mut hand, "Rollback");
    hand.press("Keep current state");
    assert!(root.join("later.txt").exists());
}

#[test]
fn a_context_is_put_together() {
    let Some((mut hand, _)) = opened(Page::Lab) else {
        return;
    };
    hand.press("Build context pack");
    hand.sees("Describe the task");
    hand.types("Task", "Change how total_price adds the tax");
    hand.press("Build context pack");
    hand.sees("total_price(net: u64)");
}

#[test]
fn a_setting_is_changed_and_reset() {
    let Some((mut hand, _)) = opened(Page::Settings) else {
        return;
    };
    crate::here::settings::go(&mut hand.shell, "features");
    hand.types("Search settings", "retrieval.rrf_k");
    hand.sees("RRF smoothing constant k");
    hand.types("RRF smoothing constant k", "5000");
    hand.sees("A whole number from 1 to 1000.");
    hand.types("RRF smoothing constant k", "70");
    hand.press("Apply");
    hand.press("Reset to default");
    hand.misses("Reset to default");
    let store = hand.shell.store.lock().unwrap();
    let items = store.list_settings().unwrap();
    let k = items.iter().find(|i| i.key == "retrieval.rrf_k").unwrap();
    assert_eq!(k.value, 60);
}

#[test]
fn a_stream_grows_and_is_folded_together() {
    let Some((mut hand, _)) = opened(Page::Settings) else {
        return;
    };
    crate::here::settings::go(&mut hand.shell, "rolling");
    hand.press("Turn on");
    hand.types("Chunk text (uncompacted tail)", "cargo test: 12 passed");
    hand.press("Append to tail");
    hand.sees("cargo test: 12 passed");
    hand.press("Extractive compact");
    hand.press("View raw chunks");
    hand.sees("Raw archived chunks for block #1");
}

/// Two folders of code, a memory about one file and one about nothing.
fn mapped() -> Option<Hand> {
    let (mut hand, root) = opened(Page::Overview)?;
    std::fs::create_dir_all(root.join("web")).unwrap();
    std::fs::write(
        root.join("web/page.py"),
        "def price_page():\n    return tax_text()\n",
    )
    .unwrap();
    std::fs::write(
        root.join("web/texts.py"),
        "def tax_text():\n    return 'with tax'\n",
    )
    .unwrap();
    for (title, file) in [("Prices are net", "src/lib.rs"), ("Open on Sundays", "")] {
        crate::here::memory::add(&mut hand.shell);
        hand.types("Title", title);
        hand.types("Content", &format!("{title}, as the owner said."));
        hand.types("File path", file);
        hand.press("Save memory");
        hand.misses("Save memory");
        hand.press("Close");
    }
    crate::here::settings::go(&mut hand.shell, "code");
    hand.press("Index now");
    hand.sees("Indexed 3 files");
    hand.shell.show(Page::Map);
    hand.sees("Memories as a list");
    Some(hand)
}

#[test]
fn everything_on_the_map_is_in_the_list_too() {
    let Some(mut hand) = mapped() else {
        return;
    };
    hand.press("web");
    hand.press("texts.py");
    hand.sees("tax_text");
    hand.sees("web/page.py");
    hand.sees("No memory links this file yet");
    hand.press("web/page.py");
    hand.sees("price_page");
    // From a file to the memory about it, and on to both layers.
    // The list gives its place to the file as long as that is open.
    hand.press("Close");
    hand.press("src");
    hand.press("lib.rs");
    hand.press("Prices are net");
    hand.sees("Prices are net, as the owner said.");
    hand.press("Close");
    hand.misses("Prices are net, as the owner said.");
}

#[test]
fn the_map_hides_what_is_filtered_and_says_so() {
    let Some(mut hand) = mapped() else {
        return;
    };
    hand.types("Filter indexed files by path", "texts");
    hand.misses("lib.rs");
    hand.sees("texts.py");
    hand.types("Filter indexed files by path", "nowhere");
    hand.sees("No nodes match these filters.");
    hand.press("Clear filters");
    hand.press("src");
    hand.sees("lib.rs");
    hand.types("Search memories", "Sundays");
    hand.misses("Prices are net");
    hand.sees("Open on Sundays");
}

#[test]
fn the_brain_turns_and_a_click_opens_what_is_there() {
    let Some(mut hand) = mapped() else {
        return;
    };
    hand.press("Memory");
    pump(&mut hand.head, &mut hand.shell, Duration::from_millis(300));
    let before = hand.head.pixels();
    hand.press("Turn left");
    pump(&mut hand.head, &mut hand.shell, Duration::from_millis(900));
    assert_ne!(before, hand.head.pixels(), "the picture did not turn");
    let at = crate::here::map::place_of(&hand.shell, "Open on Sundays").unwrap();
    hand.step(&[Event::PointerMoved(at)]);
    hand.step(&[]);
    hand.step(&[Event::PointerDown]);
    hand.step(&[Event::PointerUp]);
    hand.sees("Open on Sundays, as the owner said.");
    key(&mut hand, Key::Escape);
    hand.misses("Open on Sundays, as the owner said.");
}

/// The map of Cortex's own code: many folders, a full list.
#[test]
fn a_large_project_is_drawn() {
    let Some(mut hand) = Hand::new(Page::Overview) else {
        return;
    };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let root = root.canonicalize().unwrap();
    hand.types("Folder path", root.to_str().unwrap());
    hand.press("Open project");
    hand.misses("Folder path");
    crate::here::settings::go(&mut hand.shell, "code");
    hand.press("Index now");
    hand.sees("0 unchanged");
    hand.shell.show(Page::Map);
    hand.sees("Code files");
    let look = |hand: &mut Hand, name: &str| {
        pump(&mut hand.head, &mut hand.shell, Duration::from_millis(1200));
        save(&mut hand.head, name);
    };
    look(&mut hand, "Map-both");
    hand.press("Code");
    hand.press("All");
    look(&mut hand, "Map-code");
    hand.press("link/src");
    look(&mut hand, "Map-folder");
    hand.press("client.rs");
    hand.sees("Used by");
    look(&mut hand, "Map-file");
}

#[test]
fn notes_are_looked_at_and_then_taken_in() {
    let Some((mut hand, root)) = opened(Page::Ledger) else {
        return;
    };
    let notes = root.join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(notes.join("tax.md"), "# Tax rate\n\nA fifth is added.\n").unwrap();
    std::fs::write(notes.join("empty.md"), "# Nothing\n").unwrap();
    hand.press("Take in Markdown notes…");
    hand.types("Folder", notes.to_str().unwrap());
    hand.press("Go");
    hand.press("Take this folder");
    hand.sees("1 note would come in");
    hand.sees("Left out: empty.md (no text)");
    picture(&mut hand, "Import");
    hand.press("Take in");
    hand.misses("Left out: empty.md (no text)");
    hand.press("Tax rate");
    hand.sees("A fifth is added.");
}

#[test]
fn a_document_is_found_and_read() {
    let Some((mut hand, root)) = opened(Page::Tools) else {
        return;
    };
    let text = "# Shop\n\n## Returns\nGoods come back within two weeks.\n";
    std::fs::write(root.join("guide.md"), text).unwrap();
    hand.shell.here.palette.open = true;
    hand.types("Command palette", "goods come back when");
    hand.sees("Returns · guide.md");
    key(&mut hand, Key::Enter);
    hand.sees("guide.md:3-4");
    hand.sees("Goods come back within two weeks.");
    picture(&mut hand, "Document");
}

#[test]
fn usage_is_summed_and_warns_near_the_limit() {
    let Some((mut hand, root)) = opened(Page::Overview) else {
        return;
    };
    let db = root.join("opencode.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE session (id TEXT, parent_id TEXT, title TEXT, directory TEXT, time_updated INTEGER);
         CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER, data TEXT);
         CREATE TABLE part (id TEXT, message_id TEXT, session_id TEXT, time_created INTEGER, data TEXT);
         CREATE TABLE session_v2(
            id TEXT PRIMARY KEY, directory TEXT, cost REAL,
            tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER,
            tokens_cache_read INTEGER, tokens_cache_write INTEGER);
         CREATE TABLE session_message(
            id TEXT PRIMARY KEY, session_id TEXT, type TEXT, time_created INTEGER, data TEXT);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_v2 VALUES ('ses_1', ?1, 0.0, 0, 0, 0, 0, 0)",
        [root.to_string_lossy().to_string()],
    )
    .unwrap();
    let now = crate::when::now_ms();
    for id in 0..20 {
        let time = now - id as i64 * 26 * 3_600_000;
        let data = serde_json::json!({
            "model": {"providerID": "opencode-go", "id": "deepseek-v4.1-flash"},
            "tokens": {
                "input": 200_000 * (id % 5 + 1),
                "output": 9000,
                "reasoning": 0,
                "cache": {"read": 0, "write": 0}
            },
            "finish": "stop"
        });
        conn.execute(
            "INSERT INTO session_message VALUES (?1, 'ses_1', 'assistant', ?2, ?3)",
            rusqlite::params![format!("msg{id}"), time, data.to_string()],
        )
        .unwrap();
    }
    drop(conn);
    hand.shell.here.pages.usage.sources = crate::here::usage::Sources {
        open_code: Some(db),
    };
    hand.shell.show(Page::Usage);
    hand.sees("deepseek-v4.1-flash");
    hand.sees("20 answers");
    hand.types("Monthly limit in US dollars", "much");
    hand.sees("A whole number from 0 to 1,000,000.");
    hand.types("Monthly limit in US dollars", "1");
    hand.press("Save");
    hand.sees("of $1");
    picture(&mut hand, "Usage");
    hand.shell.show(Page::Overview);
    hand.sees("of $1");
    picture(&mut hand, "Usage-warning");
}

#[test]
fn an_allowed_check_runs_and_its_result_is_shown() {
    let Some((mut hand, _root)) = opened(Page::Checkpoints) else {
        return;
    };
    hand.types("Name", "ends badly");
    hand.types("Command", "echo seen by nobody else; exit 3");
    hand.press("Allow this command");
    hand.press("Run");
    hand.sees("seen by nobody else");
    save(&mut hand.head, "Allowed");
    hand.press("No longer allow");
    hand.sees("the command ended with");
}

#[test]
fn an_earlier_session_is_told_step_by_step() {
    let Some((mut hand, root)) = opened(Page::Overview) else {
        return;
    };
    let db = root.join("opencode.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE session (id TEXT, parent_id TEXT, title TEXT, directory TEXT, time_updated INTEGER);
         CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER, data TEXT);
         CREATE TABLE part (id TEXT, message_id TEXT, session_id TEXT, time_created INTEGER, data TEXT);
         CREATE TABLE session_v2(
            id TEXT PRIMARY KEY, directory TEXT, cost REAL,
            tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER,
            tokens_cache_read INTEGER, tokens_cache_write INTEGER);
         CREATE TABLE session_message(
            id TEXT PRIMARY KEY, session_id TEXT, type TEXT, time_created INTEGER, data TEXT);",
    )
    .unwrap();
    let time = crate::when::now_ms();
    conn.execute(
        "INSERT INTO session VALUES ('ses_1', NULL, 'Make the prices net', ?1, ?2)",
        rusqlite::params![root.to_string_lossy().to_string(), time],
    )
    .unwrap();
    let messages = [("m1", "user"), ("m2", "assistant")];
    for (id, role) in messages {
        conn.execute(
            "INSERT INTO message VALUES (?1, 'ses_1', ?2, ?3)",
            rusqlite::params![id, time, serde_json::json!({"role": role}).to_string()],
        )
        .unwrap();
    }
    let parts = [
        (
            "p1",
            "m1",
            serde_json::json!({"type": "text", "text": "Make the prices net"}),
        ),
        (
            "p2",
            "m2",
            serde_json::json!({"type": "text", "text": "I change one file."}),
        ),
        (
            "p3",
            "m2",
            serde_json::json!({"type": "tool", "tool": "edit", "state": {"status": "completed", "input": {"filePath": "src/lib.rs"}}}),
        ),
        (
            "p4",
            "m2",
            serde_json::json!({"type": "tool", "tool": "bash", "state": {"status": "error", "input": {"command": "cargo test"}}}),
        ),
    ];
    for (id, message_id, data) in parts {
        conn.execute(
            "INSERT INTO part VALUES (?1, ?2, 'ses_1', ?3, ?4)",
            rusqlite::params![id, message_id, time, data.to_string()],
        )
        .unwrap();
    }
    drop(conn);
    hand.shell.here.pages.usage.sources = crate::here::usage::Sources {
        open_code: Some(db),
    };
    hand.shell.show(Page::Usage);
    hand.press("Make the prices net");
    hand.sees("1 command");
    hand.sees("1 failed");
    hand.sees("src/lib.rs");
    picture(&mut hand, "Session");
    hand.press("Back to the list");
    hand.misses("1 failed");
}

#[test]
fn a_memory_is_let_into_every_project_and_back() {
    let Some(mut hand) = mapped() else {
        return;
    };
    hand.press("Memory");
    hand.press("Open on Sundays");
    hand.press("Use in every project");
    hand.sees("This memory holds in every project");
    hand.press("Only in this project");
    hand.sees("This memory stays in its own project.");
}

#[test]
fn the_memory_is_replayed_from_its_beginning() {
    let Some(mut hand) = mapped() else {
        return;
    };
    hand.press("Memory");
    hand.press("Play from the beginning");
    pump(&mut hand.head, &mut hand.shell, Duration::from_millis(300));
    hand.misses("Open on Sundays");
    hand.sees("Prices are net");
    picture(&mut hand, "Time");
    pump(&mut hand.head, &mut hand.shell, Duration::from_secs(11));
    hand.sees("Open on Sundays");
    hand.sees("Everything until today");
}

#[test]
fn a_swipe_scrolls_as_fast_as_was_chosen_and_glides_on() {
    use crate::feel::Scrolling;
    use rust_glass::prelude::vec2;
    let Some(mut hand) = Hand::new(Page::Settings) else {
        return;
    };
    let ctx = &mut hand.head.ctx;
    let mut frame = |scrolling: &mut Scrolling, moved: f32| {
        ctx.time += 1.0 / 60.0;
        ctx.dt = 1.0 / 60.0;
        ctx.input.scroll = vec2(0.0, moved);
        scrolling.apply(ctx, 2.0);
        ctx.input.scroll.y
    };
    let mut touchpad = Scrolling::default();
    let swiped: f32 = (0..10).map(|_| frame(&mut touchpad, -12.0)).sum();
    assert_eq!(swiped, -240.0);
    let glided: f32 = (0..300).map(|_| frame(&mut touchpad, 0.0)).sum();
    assert!(glided < -150.0 && glided > -900.0, "{glided}");
    assert_eq!(frame(&mut touchpad, 0.0), 0.0, "it comes to rest");

    // A slow movement stops where the finger stops, and a wheel that clicks
    // does not glide either.
    for moved in [-1.0, -56.0] {
        let mut slow = Scrolling::default();
        for _ in 0..10 {
            frame(&mut slow, moved);
        }
        let after: f32 = (0..100).map(|_| frame(&mut slow, 0.0)).sum();
        assert_eq!(after, 0.0, "{moved}");
    }
}

//! Claude Code usage from local session transcripts: repeated lines count once,
//! cache writes are priced by lifetime, and nothing is written.

use std::path::Path;

use cortex_core::usage::{PriceTable, read_claude_usage};
use cortex_core::{CorePaths, Store};
use serde_json::{Value, json};

fn reply(id: &str, model: &str, cwd: &Path, usage: Value) -> Value {
    json!({
        "type": "assistant", "sessionId": "s1", "requestId": format!("req_{id}"),
        "cwd": cwd, "timestamp": "2026-12-24T10:00:00.000Z", "uuid": "u",
        "message": {"id": id, "role": "assistant", "model": model, "usage": usage,
                    "content": [{"type": "text", "text": "PRIVATE-TEXT"}]}
    })
}

fn write_lines(path: &Path, lines: &[Value]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(path, text).unwrap();
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
}

#[test]
fn a_valid_line_replaces_an_unreadable_one_of_the_same_reply() {
    let dir = tempfile::tempdir().unwrap();
    let line = |input: i64| {
        reply(
            "m1",
            "claude-opus-5-6",
            dir.path(),
            json!({"input_tokens": input, "output_tokens": 1}),
        )
    };
    write_lines(&dir.path().join("p/s.jsonl"), &[line(-4), line(7)]);
    let report = read_claude_usage(dir.path(), None, &PriceTable::builtin().unwrap()).unwrap();
    assert_eq!(report.totals.input_tokens, 7);
    assert_eq!(report.skips.invalid_tokens, 0);
}

#[test]
fn transcripts_are_counted_once_and_priced_by_cache_lifetime() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    let other = dir.path().join("other");
    std::fs::create_dir_all(work.join("sub")).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let projects = dir.path().join("claude/projects");
    let full = json!({
        "input_tokens": 1000, "output_tokens": 500, "cache_read_input_tokens": 100_000,
        "cache_creation_input_tokens": 3000,
        "cache_creation": {"ephemeral_5m_input_tokens": 1000, "ephemeral_1h_input_tokens": 2000}
    });
    let mut partial = full.clone();
    partial["output_tokens"] = json!(1);
    let first = [
        json!({"type": "user", "cwd": work, "message": {"content": "PRIVATE-TEXT"}}),
        // One reply is written once per content block, with the same id.
        reply("m1", "claude-opus-5-6", &work, partial),
        reply("m1", "claude-opus-5-6", &work, full.clone()),
        // The shell moved into a subfolder; the project stays the same.
        reply(
            "m2",
            "claude-haiku-4-5-20251001",
            &work.join("sub"),
            json!({"input_tokens": 1_000_000, "output_tokens": 0}),
        ),
        reply(
            "m3",
            "<synthetic>",
            &work,
            json!({"input_tokens": 0, "output_tokens": 0}),
        ),
        reply(
            "m4",
            "claude-opus-5-6",
            &work,
            json!({"input_tokens": -4, "output_tokens": 1}),
        ),
    ];
    write_lines(&projects.join("-work/s1.jsonl"), &first);
    // A forked session starts with a copy of the first one.
    write_lines(&projects.join("-work/s2.jsonl"), &first);
    write_lines(
        &projects.join("-work/s1/subagents/agent-a.jsonl"),
        &[reply(
            "m5",
            "claude-opus-5-5",
            &work,
            json!({"input_tokens": 1_000_000, "output_tokens": 0, "speed": "fast"}),
        )],
    );
    write_lines(
        &projects.join("-other/s3.jsonl"),
        &[
            // Haiku 5.5 costs five times as much above 100,000 prompt tokens.
            reply(
                "m6",
                "claude-haiku-5-5",
                &other,
                json!({"input_tokens": 100_000, "output_tokens": 0}),
            ),
            reply(
                "m7",
                "claude-haiku-5-5",
                &other,
                json!({"input_tokens": 100_001, "output_tokens": 0}),
            ),
            reply(
                "m8",
                "claude-next",
                &other,
                json!({"input_tokens": 5, "output_tokens": 5}),
            ),
        ],
    );
    std::fs::write(projects.join("-other/broken.jsonl"), "{\"usage\": \n").unwrap();

    let prices = PriceTable::builtin().unwrap();
    let report = read_claude_usage(&projects, None, &prices).unwrap();
    assert_eq!(report.source, "claude-code-transcripts");
    assert_eq!(report.totals.messages, 6);
    assert_eq!(report.skips.malformed_rows, 1);
    assert_eq!(report.skips.invalid_tokens, 1);
    assert_eq!(report.totals.unpriced_messages, 1);
    let cost = |model: &str| {
        let row = report.models.iter().find(|m| m.model == model).unwrap();
        row.totals.computed_cost_usd
    };
    // 1000*$4 + 500*$20 + 100k*$0.20 + 1000*$5 (5 min) + 2000*$8 (1 h), per million.
    close(cost("claude-opus-5-6"), 0.055);
    close(cost("claude-haiku-4-5"), 1.0);
    close(cost("claude-opus-5-5-fast"), 8.0);
    close(cost("claude-haiku-5-5"), 0.01 + 0.0500005);

    let mine = read_claude_usage(&projects, Some(&work), &prices).unwrap();
    assert_eq!(mine.totals.messages, 3, "subfolder and subagent included");
    assert_eq!(mine.projects.len(), 1);
    let text = serde_json::to_string(&report).unwrap();
    assert!(!text.contains("PRIVATE-TEXT"));
}

#[test]
fn a_missing_transcript_folder_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let prices = PriceTable::builtin().unwrap();
    assert!(read_claude_usage(&dir.path().join("none"), None, &prices).is_err());
}

#[test]
fn each_day_has_its_sum_and_the_month_its_limit() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("projects/p");
    std::fs::create_dir_all(&project).unwrap();
    let now = cortex_core::util::now_iso();
    let line = |id: &str, time: &str| {
        let usage = json!({"input_tokens": 1_000_000, "output_tokens": 0});
        let message = json!({"id": id, "model": "claude-opus-5-6", "usage": usage});
        json!({"type": "assistant", "sessionId": "s", "cwd": "/p", "timestamp": time, "message": message})
            .to_string()
    };
    // Noon is the same day in most time zones, and a whole day apart in all.
    let lines = [
        line("a", "2025-03-01T12:00:00.000Z"),
        line("b", "2025-03-02T12:00:00.000Z"),
        line("c", "2025-03-02T12:01:00.000Z"),
        line("d", &now),
    ];
    std::fs::write(project.join("s.jsonl"), lines.join("\n")).unwrap();
    let prices = PriceTable::builtin().unwrap();
    let report = read_claude_usage(&dir.path().join("projects"), None, &prices).unwrap();
    let counts: Vec<u64> = report.days.iter().map(|d| d.messages).collect();
    assert_eq!(counts, [1, 2, 1]);
    let one = report.days[2].cost_usd;
    assert!(one > 0.0 && (report.days[1].cost_usd - 2.0 * one).abs() < 1e-9);

    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let state = |limit: String| {
        store
            .set_setting_str("usage.month_limit_usd", &limit)
            .unwrap();
        let month = store.month_budget(&report.days).unwrap();
        assert!((month.spent_usd - one).abs() < 1e-9 && month.expected_usd >= one);
        month.state()
    };
    assert_eq!(state("0".into()), "none");
    assert_eq!(state("1".into()), "over");
    assert_eq!(state(format!("{}", (one * 1.1).ceil())), "near");
    assert_eq!(state("100000".into()), "ok");
}

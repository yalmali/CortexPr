//! Cheap docs-truth gate (P0-2): numbers stated in docs must match the code.

use std::fs;
use std::path::PathBuf;

use cortex_core::mcp::tool_definitions;
use cortex_core::util::estimate_tokens;
use regex::Regex;
use serde_json::json;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn read_doc(rel: &str) -> String {
    fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

fn parse_num(s: &str) -> usize {
    s.replace(',', "")
        .parse()
        .unwrap_or_else(|_| panic!("bad number {s}"))
}

fn payload_bytes(tools: &[serde_json::Value]) -> usize {
    serde_json::to_string(&json!({ "tools": tools }))
        .unwrap()
        .len()
}

fn find_capture(text: &str, pattern: &str) -> Vec<String> {
    let re = Regex::new(pattern).unwrap();
    re.captures(text)
        .unwrap_or_else(|| panic!("pattern not found in docs: {pattern}"))
        .iter()
        .skip(1)
        .map(|m| m.unwrap().as_str().to_string())
        .collect()
}

#[test]
fn documented_tauri_command_count_matches_code() {
    let lib = read_doc("crates/gui/src/lib.rs");
    let actual = lib.matches("#[tauri::command").count();
    assert!(actual > 0);

    let arch = read_doc("docs/ARCHITECTURE.md");
    let arch_n =
        parse_num(&find_capture(&arch, r"registers (\d[\d,]*) validated async commands")[0]);
    assert_eq!(arch_n, actual, "ARCHITECTURE command count is stale");

    let sec = read_doc("docs/SECURITY.md");
    let sec_n =
        parse_num(&find_capture(&sec, r"call only the (\d[\d,]*) commands registered by")[0]);
    assert_eq!(sec_n, actual, "SECURITY command count is stale");

    let road = read_doc("docs/ROADMAP.md");
    let road_n = parse_num(&find_capture(&road, r"Tauri command count: (\d[\d,]*)")[0]);
    assert_eq!(road_n, actual, "ROADMAP command count is stale");
}

#[test]
fn documented_tool_catalog_bytes_match_code() {
    let readme = read_doc("README.md");
    let all = tool_definitions();
    let all_bytes = payload_bytes(&all);
    let all_tokens = estimate_tokens(&serde_json::to_string(&json!({ "tools": all })).unwrap());

    let no_roll: Vec<_> = all
        .iter()
        .filter(|t| t.get("name").and_then(|n| n.as_str()) != Some("roll"))
        .cloned()
        .collect();
    assert_eq!(no_roll.len(), 11);
    let no_roll_bytes = payload_bytes(&no_roll);

    let core_names = [
        "context_pack",
        "remember",
        "search",
        "link",
        "checkpoint",
        "verify",
        "hygiene",
        "settings",
    ];
    let core: Vec<_> = all
        .iter()
        .filter(|t| {
            t.get("name")
                .and_then(|n| n.as_str())
                .map(|n| core_names.contains(&n))
                .unwrap_or(false)
        })
        .cloned()
        .collect();
    assert_eq!(core.len(), 8);
    let core_bytes = payload_bytes(&core);
    let core_tokens = estimate_tokens(&serde_json::to_string(&json!({ "tools": core })).unwrap());

    let caps = find_capture(
        &readme,
        r"default (\d+)-tool payload = ([\d,]+) bytes JSON ≈([\d,]+) chars/4 tokens; `roll` off = (\d+) tools / ([\d,]+) bytes; disabling code/skills/extensions/rolling gives (\d+) tools = ([\d,]+) bytes ≈([\d,]+) tokens",
    );
    assert_eq!(parse_num(&caps[0]), all.len());
    assert_eq!(parse_num(&caps[1]), all_bytes, "README 12-tool bytes stale");
    assert_eq!(
        parse_num(&caps[2]),
        all_tokens,
        "README 12-tool tokens stale"
    );
    assert_eq!(parse_num(&caps[3]), no_roll.len());
    assert_eq!(
        parse_num(&caps[4]),
        no_roll_bytes,
        "README 11-tool bytes stale"
    );
    assert_eq!(parse_num(&caps[5]), core.len());
    assert_eq!(parse_num(&caps[6]), core_bytes, "README 8-tool bytes stale");
    assert_eq!(
        parse_num(&caps[7]),
        core_tokens,
        "README 8-tool tokens stale"
    );
}

#[test]
fn documented_skill_size_matches_bundled_skill() {
    let skill = read_doc("skills/cortex/SKILL.md");
    let bytes = skill.len();
    let tokens = estimate_tokens(&skill);
    let desc = skill
        .lines()
        .find_map(|l| l.strip_prefix("description:"))
        .expect("frontmatter description")
        .trim();
    let desc_tokens = estimate_tokens(desc);

    let arch = read_doc("docs/ARCHITECTURE.md");
    let caps = find_capture(
        &arch,
        r"`skills/cortex/SKILL\.md` \(([\d,]+) bytes, ~([\d,]+) chars/4 tokens; description ~(\d+) chars/4 tokens\)",
    );
    assert_eq!(
        parse_num(&caps[0]),
        bytes,
        "ARCHITECTURE SKILL.md bytes stale"
    );
    assert_eq!(
        parse_num(&caps[1]),
        tokens,
        "ARCHITECTURE SKILL.md tokens stale"
    );
    assert_eq!(
        parse_num(&caps[2]),
        desc_tokens,
        "ARCHITECTURE description tokens stale"
    );
}

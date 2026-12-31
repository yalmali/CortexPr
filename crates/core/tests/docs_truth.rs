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
    assert_eq!(no_roll.len(), 13);
    let no_roll_bytes = payload_bytes(&no_roll);

    let core_names = [
        "context_pack",
        "remember",
        "search",
        "link",
        "checkpoint",
        "verify",
        "task",
        "workspace",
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
    assert_eq!(core.len(), 10);
    let core_bytes = payload_bytes(&core);
    let core_tokens = estimate_tokens(&serde_json::to_string(&json!({ "tools": core })).unwrap());

    let caps = find_capture(
        &readme,
        r"full (\d+)-tool payload = ([\d,]+) bytes JSON ≈([\d,]+) chars/4 tokens; default, `roll` off = (\d+) tools / ([\d,]+) bytes; disabling code/skills/extensions/rolling gives (\d+) tools = ([\d,]+) bytes ≈([\d,]+) tokens",
    );
    assert_eq!(parse_num(&caps[0]), all.len());
    assert_eq!(parse_num(&caps[1]), all_bytes, "README 14-tool bytes stale");
    assert_eq!(
        parse_num(&caps[2]),
        all_tokens,
        "README 14-tool tokens stale"
    );
    assert_eq!(parse_num(&caps[3]), no_roll.len());
    assert_eq!(
        parse_num(&caps[4]),
        no_roll_bytes,
        "README 13-tool bytes stale"
    );
    assert_eq!(parse_num(&caps[5]), core.len());
    assert_eq!(
        parse_num(&caps[6]),
        core_bytes,
        "README 10-tool bytes stale"
    );
    assert_eq!(
        parse_num(&caps[7]),
        core_tokens,
        "README 10-tool tokens stale"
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

fn claim_docs() -> Vec<(String, String)> {
    let mut out = vec![
        ("README.md".to_string(), read_doc("README.md")),
        ("CHANGELOG.md".to_string(), read_doc("CHANGELOG.md")),
        ("STATUS.md".to_string(), read_doc("STATUS.md")),
    ];
    let dir = repo_root().join("docs");
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".md"))
        .collect();
    names.sort();
    for n in names {
        out.push((format!("docs/{n}"), read_doc(&format!("docs/{n}"))));
    }
    out
}

#[test]
fn readme_byte_figures_for_tool_payload_are_derived_from_code() {
    let all = tool_definitions();
    let no_roll: Vec<_> = all
        .iter()
        .filter(|t| t.get("name").and_then(|n| n.as_str()) != Some("roll"))
        .cloned()
        .collect();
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
    let allowed = [
        payload_bytes(&all),
        payload_bytes(&no_roll),
        payload_bytes(&core),
    ];
    let re = Regex::new(r"([\d,]{4,}) bytes").unwrap();
    let readme = read_doc("README.md");
    for segment in readme.split(['|', ';']) {
        if !segment.contains("tool") || segment.contains("v0.1") {
            continue;
        }
        for cap in re.captures_iter(segment) {
            let n = parse_num(&cap[1]);
            assert!(
                allowed.contains(&n),
                "README tool payload figure {n} is not derived from code: {segment}"
            );
        }
    }
}

#[test]
fn readme_states_no_fixed_test_count_outside_phase_history() {
    let re = Regex::new(r"\b\d{2,3} tests\b").unwrap();
    for (name, text) in claim_docs() {
        if name != "README.md" {
            continue;
        }
        for line in text.lines() {
            if re.is_match(line) && !line.contains("Phase") {
                panic!("{name}: undated fixed test count (use cargo test --workspace): {line}");
            }
        }
    }
}

#[test]
fn frozen_eval_hash_is_labelled_blake3_not_sha256() {
    let hash = cortex_core::eval::fixture_hash();
    assert!(hash.starts_with("434282fd"), "frozen hash changed: {hash}");
    for (name, text) in claim_docs() {
        for line in text.lines() {
            if line.contains("434282fd") {
                assert!(
                    line.contains("BLAKE3"),
                    "{name}: frozen hash not labelled BLAKE3: {line}"
                );
                assert!(
                    !line.contains("SHA-256"),
                    "{name}: frozen hash labelled SHA-256: {line}"
                );
            }
            let lower = line.to_lowercase();
            if (lower.contains("eval") || lower.contains("fixture")) && line.contains("SHA-256") {
                panic!("{name}: eval fixture hash labelled SHA-256: {line}");
            }
        }
    }
}

#[test]
fn changelog_has_phase6_entry() {
    assert!(read_doc("CHANGELOG.md").contains("Phase 6"));
}

#[test]
fn no_stale_context_protocol_uri_in_docs() {
    for (name, text) in claim_docs() {
        assert!(
            !text.contains("context://protocol"),
            "{name}: stale URI context://protocol"
        );
    }
}

#[test]
fn integrations_plugin_version_and_behaviour_match_code() {
    let doc = read_doc("docs/INTEGRATIONS.md");
    let version = cortex_core::opencode_plugin::OPENCODE_PLUGIN_VERSION;
    let caps = Regex::new(r"plugin v(\d+\.\d+\.\d+)").unwrap();
    for cap in caps.captures_iter(&doc) {
        assert_eq!(&cap[1], version, "INTEGRATIONS plugin version is stale");
    }
    assert!(
        !doc.contains("execute.before"),
        "INTEGRATIONS still claims a removed execute.before branch"
    );
}

#[test]
fn perf_figures_publish_seed_and_match_ratio() {
    let doc = read_doc("docs/MEASUREMENTS.md");
    let section = doc
        .split("## PERF-1")
        .nth(1)
        .expect("PERF-1 section present");
    assert!(section.contains("seed `20261220`") || section.contains("| 20261220 |"));
    assert!(section.contains("match ratio"));
    assert!(section.contains("0.561"));
}

#[test]
fn documented_setting_count_matches_code() {
    let arch = read_doc("docs/ARCHITECTURE.md");
    let caps = find_capture(&arch, r"`SETTINGS` currently defines (\d+) keys");
    assert_eq!(parse_num(&caps[0]), cortex_core::settings::SETTINGS.len());
}

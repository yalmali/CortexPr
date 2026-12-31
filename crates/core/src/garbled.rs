//! Damaged input for every parser that reads text Cortex did not write:
//! host configs, skill files, source files, shell commands and MCP lines.
//! Nothing may crash, and a config edit must keep what was there.
//!
//! The rounds are deterministic. More of them:
//! `CORTEX_GARBLED_ROUNDS=200000 cargo test --release -p cortex-core --lib garbled`

use serde_json::{Value, json};

use crate::integrations::{self, IntegrationPaths};

const PIECES: &[&str] = &[
    "\"",
    "'",
    "\"\"\"",
    "'''",
    "{",
    "}",
    "[",
    "]",
    "[[",
    "]]",
    ",",
    ":",
    "=",
    "\\",
    "\\u",
    "\\ud800",
    "/*",
    "*/",
    "//",
    "#",
    "\n",
    "\r\n",
    "\r",
    "\t",
    "\0",
    " ",
    "---\n",
    "\n---",
    "|",
    ">",
    "$(",
    "`",
    ";",
    "&&",
    "<<EOF\n",
    "é",
    "İ",
    "ı",
    "😀",
    "\u{202e}",
    "\u{feff}",
    "\u{301}",
    "-1",
    "1e999",
    "null",
    "mcpServers",
    "\"cortex\"",
    "[mcp_servers.cortex]",
    "fn ",
    "def ",
    "class ",
];

struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: usize) -> usize {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % below.max(1)
    }
}

fn damage(seed: &str, dice: &mut Dice) -> String {
    let mut chars: Vec<char> = seed.chars().collect();
    for _ in 0..=dice.roll(5) {
        let at = dice.roll(chars.len() + 1);
        let end = (at + dice.roll(12)).min(chars.len());
        match dice.roll(5) {
            0 => drop(chars.drain(at..end)),
            1 => chars.truncate(at),
            2 => {
                let copy = chars[at..end].to_vec();
                let to = dice.roll(chars.len() + 1);
                chars.splice(to..to, copy);
            }
            _ => drop(chars.splice(at..at, PIECES[dice.roll(PIECES.len())].chars())),
        }
    }
    chars.into_iter().collect()
}

/// Runs `check` on damaged copies of `seeds` and names the input that failed.
fn each(seeds: &[&str], check: impl Fn(&str) + std::panic::RefUnwindSafe) {
    let rounds = std::env::var("CORTEX_GARBLED_ROUNDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(3_000);
    let mut dice = Dice(0x5EED_2026);
    for round in 0..rounds {
        let text = damage(seeds[round % seeds.len()], &mut dice);
        if std::panic::catch_unwind(|| check(&text)).is_err() {
            panic!("round {round} failed on {text:?}");
        }
    }
}

const JSON_CONFIGS: &[&str] = &[
    "{\n  // servers\n  \"mcpServers\": {\n    \"other\": { \"command\": \"x\", \"args\": [\"a\", 1, null], },\n  },\n  \"theme\": \"dark\"\n}\n",
    "{\"mcpServers\":{\"cortex\":{\"command\":\"cortex\",\"args\":[\"mcp\"]}},\"a\":{\"b\":[{}]}}",
    "{ /* empty */ }",
    "{\"mcp\":{\"servers\":{\"x\":{\"type\":\"local\"}}},\"name\":\"\\u00e7\"}",
];

fn without(value: Option<Value>, key: &str) -> Option<Value> {
    let mut value = value?;
    value.as_object_mut()?.remove(key);
    Some(value)
}

#[test]
fn json_host_config_keeps_everything_else() {
    let entry = json!({"command": "/usr/bin/cortex", "args": ["mcp"]});
    each(JSON_CONFIGS, |text| {
        let Ok((merged, _)) = integrations::host_json_merge(text, "test", &entry) else {
            return;
        };
        let found = integrations::host_json_entry(&merged, "test").expect("merged text parses");
        assert!(found.is_some(), "entry missing after merge: {merged:?}");
        let (again, changed) = integrations::host_json_merge(&merged, "test", &entry).unwrap();
        assert!(!changed && again == merged, "second merge changed the file");
        let (removed, _) = integrations::host_json_remove(&merged, "test").unwrap();
        assert!(
            integrations::host_json_entry(&removed, "test")
                .unwrap()
                .is_none()
        );
        let before = without(integrations::jsonc_value(text), "mcpServers");
        assert_eq!(
            before,
            without(integrations::jsonc_value(&merged), "mcpServers")
        );
        assert_eq!(
            before,
            without(integrations::jsonc_value(&removed), "mcpServers")
        );
    });
}

#[test]
fn opencode_config_accepts_its_own_result() {
    let entry = json!({"type": "local", "command": ["cortex", "mcp"]});
    each(JSON_CONFIGS, |text| {
        let Ok((merged, _)) = integrations::merge_opencode_mcp_entry(text, "cortex", &entry) else {
            return;
        };
        let (_, changed) =
            integrations::merge_opencode_mcp_entry(&merged, "cortex", &entry).unwrap();
        assert!(!changed, "second merge changed the file");
        integrations::remove_opencode_mcp_entry(&merged, "cortex").unwrap();
    });
}

#[test]
fn codex_config_accepts_its_own_result() {
    let dir = tempfile::tempdir().unwrap();
    let paths = IntegrationPaths::custom(dir.path(), dir.path());
    let seeds = [
        "model = \"x\"\n# note\n[mcp_servers.other]\ncommand = 'a'\nargs = [\"b\", 1, 2.5, true]\n\n[mcp_servers.cortex]\ncommand = \"cortex\"\nargs = [\"mcp\"]\n",
        "a.b.\"c d\" = { x = 1, y = [ {z = 1979-05-27T07:32:00Z} ] }\n[[list]]\nn = 0x1F\ntext = \"\"\"\nmany\nlines\"\"\"\n",
    ];
    each(&seeds, move |text| {
        let Ok((merged, _)) = integrations::merge_codex_config(text, &paths) else {
            return;
        };
        let (again, changed) = integrations::merge_codex_config(&merged, &paths).unwrap();
        assert!(!changed && again == merged, "second merge changed the file");
    });
}

#[test]
fn claude_hooks_accept_their_own_result() {
    let seed = "{\"hooks\":{\"Stop\":[{\"hooks\":[{\"type\":\"command\",\"command\":\"cortex hook stop\"}]}],\"PreToolUse\":[{\"matcher\":\"Bash\",\"hooks\":[]}]},\"env\":{\"A\":\"b\"}}";
    each(&[seed], |text| {
        let Ok((merged, _)) = crate::hooks::merge_claude_hooks(text, "/usr/bin/cortex") else {
            return;
        };
        let (_, changed) = crate::hooks::merge_claude_hooks(&merged, "/usr/bin/cortex").unwrap();
        assert!(!changed, "second merge changed the file");
        crate::hooks::remove_claude_hooks(&merged).unwrap();
    });
}

#[test]
fn skill_and_source_files_never_crash() {
    each(
        &[
            "---\nname: demo\ndescription: >\n  many\n  lines\ntags: [a, \"b\"]\n---\n# Body\n\n```sh\nx\n```\n",
            "\u{feff}---\r\nname: 'x'\r\n---\r\n",
        ],
        |text| drop(crate::skills::parse_frontmatter(text)),
    );
    each(
        &[
            "/// Doc.\npub fn a<'x>(s: &'x str) -> String { let c = '\"'; r#\"}\"#.into() }\nimpl B { fn c() {} }\n",
            "import { a } from './b';\nexport class C { m = () => `x${a}`; /* } */ }\nexport default function d() {}\n",
            "def a(b):\n    \"\"\"Doc.\"\"\"\n    return b\n\nclass C:\n    def d(self): pass\n",
            "package a\n\nfunc (r *R) B() string { return `}` }\ntype R struct {\n}\n",
        ],
        |text| {
            for name in [
                "a.rs", "a.ts", "a.tsx", "a.py", "a.go", "a.java", "a.c", "a.sh",
            ] {
                for (symbol, _, _) in crate::code_index::symbol_bodies(name, text) {
                    assert!(!symbol.is_empty(), "nameless definition in {name}");
                }
            }
        },
    );
}

#[test]
fn shell_commands_never_crash_and_masking_is_stable() {
    each(
        &[
            "cd 'a b' && FOO=1 cargo test --lib x 2>&1 | tail -5; sh -c \"npm run \\\"build\\\"\"",
            "git commit -m \"$(cat <<'EOF'\nfix\nEOF\n)\" || true",
            concat!(
                "export TOKEN=gh",
                "p_abcdefghijklmnopqrstuvwxyz0123456789 && curl -H \"Authorization: Bearer abc.def.ghi\" x"
            ),
        ],
        |text| {
            let calls = crate::shell::calls(text);
            drop(crate::checks::observe(&calls, text, false));
            let (masked, _) = crate::redact::redact_secrets(text);
            assert_eq!(crate::redact::redact_secrets(&masked).0, masked);
        },
    );
}

#[test]
fn mcp_lines_always_get_a_json_answer_or_none() {
    let dir = tempfile::tempdir().unwrap();
    let store =
        crate::store::Store::open(&crate::config::CorePaths::new(dir.path().join("d"))).unwrap();
    let ws = dir.path().join("w");
    std::fs::create_dir(&ws).unwrap();
    let project = store.ensure_project_at(&ws).unwrap().id;
    let store = std::panic::AssertUnwindSafe(store);
    each(
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"search","arguments":{"query":"a","limit":3}}}"#,
            r#"{"jsonrpc":"2.0","id":"x","method":"tools/call","params":{"name":"settings","arguments":{"action":"status"}}}"#,
            r#"{"jsonrpc":"2.0","id":null,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
        ],
        |text| {
            let store = &store;
            if let Ok(message) = serde_json::from_str::<Value>(text)
                && let Some(answer) = crate::mcp::handle_rpc(store, &project, &message, "1")
            {
                assert_eq!(answer["jsonrpc"], "2.0");
            }
        },
    );
}

/// A stack overflow ends the whole program, so deep nesting must be an error.
#[test]
fn deep_nesting_is_an_error_not_an_overflow() {
    let dir = tempfile::tempdir().unwrap();
    let paths = IntegrationPaths::custom(dir.path(), dir.path());
    let entry = json!({"command": "cortex"});
    let deep = 100_000;
    let json = format!("{{\"a\":{}{}}}", "[".repeat(deep), "]".repeat(deep));
    let objects = format!("{}1{}", "{\"a\":".repeat(deep), "}".repeat(deep));
    for text in [json.as_str(), objects.as_str()] {
        assert!(integrations::host_json_merge(text, "test", &entry).is_err());
        assert!(integrations::merge_opencode_mcp_entry(text, "cortex", &entry).is_err());
        assert!(crate::hooks::merge_claude_hooks(text, "cortex").is_err());
    }
    let toml = format!("a = {}{}\n", "[".repeat(deep), "]".repeat(deep));
    assert!(integrations::merge_codex_config(&toml, &paths).is_err());
    let toml = format!("a = {}1{}\n", "{b=".repeat(deep), "}".repeat(deep));
    assert!(integrations::merge_codex_config(&toml, &paths).is_err());

    drop(crate::shell::calls(&"$(".repeat(deep)));
    drop(crate::shell::calls(&"sh -c \"".repeat(deep / 10)));
    drop(crate::code_index::symbol_bodies(
        "a.rs",
        &"fn a() {".repeat(deep / 10),
    ));
    drop(crate::code_index::symbol_bodies(
        "a.ts",
        &"class A {".repeat(deep / 10),
    ));
}

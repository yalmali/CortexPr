//! The MCP server stays open for as long as the host does, often several at
//! once, so its memory has a ceiling.
#![cfg(target_os = "linux")]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::json;

const MAX_MB: u64 = 80;

#[test]
fn the_server_stays_small_after_indexing_and_searching() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    for file in 0..300 {
        let text: String = (0..40)
            .map(|n| format!("export function handle{file}_{n}(a: number) {{\n  return handle{file}_0(a + {n});\n}}\n"))
            .collect();
        fs::write(repo.join(format!("src/part{file}.ts")), text).unwrap();
    }
    let mut server = Command::new(env!("CARGO_BIN_EXE_cortex"))
        .arg("--project-dir")
        .arg(&repo)
        .arg("mcp")
        .env("CORTEX_HOME", dir.path().join("data"))
        .env("HOME", dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = server.stdin.take().unwrap();
    let mut output = BufReader::new(server.stdout.take().unwrap());
    let mut call = |method: &str, params: serde_json::Value| {
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(input, "{message}").unwrap();
        let mut answer = String::new();
        output.read_line(&mut answer).unwrap();
        assert!(!answer.contains("\"isError\":true"), "{answer}");
        answer
    };
    call(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}}),
    );
    call(
        "tools/call",
        json!({"name": "code", "arguments": {"action": "index"}}),
    );
    for _ in 0..20 {
        let found = call(
            "tools/call",
            json!({"name": "code", "arguments": {"action": "search", "query": "handle12_3"}}),
        );
        assert!(found.contains("part12.ts"), "{found}");
    }
    let status = fs::read_to_string(format!("/proc/{}/status", server.id())).unwrap();
    let peak_kb: u64 = status
        .lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))
        .and_then(|l| l.split_whitespace().next()?.parse().ok())
        .unwrap();
    server.kill().unwrap();
    server.wait().unwrap();
    assert!(
        peak_kb / 1024 <= MAX_MB,
        "the server used {} MB",
        peak_kb / 1024
    );
    eprintln!("peak: {} MB", peak_kb / 1024);
}

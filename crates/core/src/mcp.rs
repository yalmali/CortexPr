//! Minimal, dependency-free MCP stdio server (JSON-RPC 2.0, newline-delimited).
//!
//! Exposes seven compact tools plus the Cortex protocol as an MCP resource.
//! Tool descriptions are deliberately terse because every tool schema is paid
//! for in the host's context when it is not using Code Mode.

use std::io::{BufRead, Write};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::{CortexError, Result};
use crate::hygiene::format_report_compact;
use crate::integrations::SKILL_MD;
use crate::model::{NodeKind, RememberInput};
use crate::redact::sanitize_untrusted;
use crate::store::Store;
use crate::util::{estimate_tokens, iso_from_ms, truncate_chars, truncate_words};

pub const MCP_PROTOCOL_DEFAULT: &str = "2025-11-25";
/// Protocol revisions this server accepts. OpenCode 2.5+ negotiates 2025-11-25;
/// older clients commonly use 2025-06-18 / 2025-03-26 / 2024-11-05.
const SUPPORTED_PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
pub const SERVER_NAME: &str = "cortex";
/// Upper bound for a single JSON-RPC line on stdin (4 MiB). Tool arguments are
/// individually bounded by the core, so legitimate requests are far smaller.
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;

const SERVER_INSTRUCTIONS: &str = "Cortex MCP: start tasks with context_pack; remember findings; verified needs evidence; checkpoint before risky edits and verify after checks (failed steps auto-rollback).";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContextPackArgs {
    task: String,
    #[serde(default)]
    budget_tokens: Option<u32>,
    #[serde(default)]
    focus_files: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RememberArgs {
    kind: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    confidence: Option<f64>,
    #[serde(default)]
    source_url: Option<String>,
    #[serde(default)]
    file_path: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    evidence_ids: Vec<String>,
    #[serde(default)]
    contradicts_ids: Vec<String>,
    #[serde(default)]
    meta: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    query: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkArgs {
    from_id: String,
    to_id: String,
    relation: String,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckpointArgs {
    action: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    checkpoint_id: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    remove_created: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyArgs {
    name: String,
    result: String,
    #[serde(default)]
    checkpoint_id: Option<String>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    auto_revert: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HygieneArgs {
    action: String,
}

/// Tool definitions returned by `tools/list`. Descriptions and schemas are kept
/// terse on purpose: every byte here is paid for in the host's context when it
/// does not use Code Mode.
pub fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "context_pack",
            "description": "Budgeted context pack for a task: relevant facts, decisions, dead ends, files, claims. Start here.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task": { "type": "string", "description": "One-line goal + relevant file paths." },
                    "budget_tokens": { "type": "integer", "minimum": 300, "maximum": 8000, "default": 1200 },
                    "focus_files": { "type": "array", "items": { "type": "string" }, "description": "Workspace-relative paths to prioritise." }
                },
                "required": ["task"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "destructiveHint": false }
        }),
        json!({
            "name": "remember",
            "description": "Save durable project knowledge. verified/derived needs source_url or evidence_ids.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["fact","decision","dead_end","file","symbol","source","claim","idea","task","note"] },
                    "title": { "type": "string", "description": "Short title, <=300 chars." },
                    "content": { "type": "string", "description": "Focused content, usually <=150 words." },
                    "summary": { "type": "string" },
                    "status": { "type": "string", "description": "Kind-specific; invalid values return the allowed list." },
                    "confidence": { "type": "number", "minimum": 0, "maximum": 1 },
                    "source_url": { "type": "string", "description": "Primary http/https source URL." },
                    "file_path": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "evidence_ids": { "type": "array", "items": { "type": "string" }, "description": "Supporting node ids." },
                    "contradicts_ids": { "type": "array", "items": { "type": "string" }, "description": "Contradicted node ids." },
                    "meta": { "type": "object", "description": "Structured extras, e.g. idea scores." }
                },
                "required": ["kind", "content"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false }
        }),
        json!({
            "name": "search",
            "description": "Hybrid keyword+vector search over project memory; compact hits with ids.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "kind": { "type": "string", "enum": ["fact","decision","dead_end","file","symbol","source","claim","idea","task","note"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 25, "default": 8 }
                },
                "required": ["query"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "destructiveHint": false }
        }),
        json!({
            "name": "link",
            "description": "Create an explicit edge between two nodes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "from_id": { "type": "string" },
                    "to_id": { "type": "string" },
                    "relation": { "type": "string", "enum": ["supports","contradicts","derived_from","supersedes","references","relates_to","part_of","blocks","fixes","dead_end_for","touches","similar_to"] },
                    "note": { "type": "string" }
                },
                "required": ["from_id", "to_id", "relation"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false }
        }),
        json!({
            "name": "checkpoint",
            "description": "Workspace checkpoints: create a snapshot before risky edits, list, rollback (restores files, removes new files; reversible).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["create","list","rollback"] },
                    "label": { "type": "string" },
                    "checkpoint_id": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 10 },
                    "remove_created": { "type": "boolean", "default": true }
                },
                "required": ["action"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true }
        }),
        json!({
            "name": "verify",
            "description": "Record a check after edits; fail/error with checkpoint_id auto-rolls back that checkpoint.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "result": { "type": "string", "enum": ["pass","fail","error"] },
                    "checkpoint_id": { "type": "string" },
                    "command": { "type": "string" },
                    "notes": { "type": "string" },
                    "auto_revert": { "type": "boolean", "default": true }
                },
                "required": ["name", "result"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true }
        }),
        json!({
            "name": "hygiene",
            "description": "Scan workspace for junk/secrets/untracked files; clean deletes only high-confidence junk files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["scan","clean"] }
                },
                "required": ["action"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true }
        }),
    ]
}

/// Token estimate of the entire tools/list payload (for budget reporting).
pub fn tool_list_tokens() -> usize {
    let payload = json!({ "tools": tool_definitions() });
    estimate_tokens(&payload.to_string())
}

fn tool_result(text: String, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error
    })
}

fn tool_error(msg: impl AsRef<str>) -> Value {
    tool_result(format!("Error: {}", msg.as_ref()), true)
}

fn parse_args<T: for<'de> Deserialize<'de>>(args: Option<Value>) -> std::result::Result<T, String> {
    let value = args.unwrap_or_else(|| json!({}));
    serde_json::from_value::<T>(value).map_err(|e| format!("invalid arguments: {e}"))
}

fn require_checkpoint_id(args: &CheckpointArgs) -> std::result::Result<String, String> {
    args.checkpoint_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .ok_or_else(|| "checkpoint_id is required for rollback".to_string())
}

/// Dispatch a `tools/call` for the given project. Never panics on user input.
pub fn call_tool(store: &Store, project_id: &str, name: &str, args: Option<Value>) -> Value {
    let result: std::result::Result<String, CortexError> = match name {
        "context_pack" => parse_args::<ContextPackArgs>(args)
            .map_err(CortexError::invalid)
            .and_then(|a| {
                if a.focus_files.len() > 50 {
                    return Err(CortexError::invalid("focus_files is limited to 50 paths"));
                }
                if a.focus_files.iter().any(|f| f.chars().count() > 512 || f.contains('\0')) {
                    return Err(CortexError::invalid(
                        "each focus_files entry must be at most 512 chars and contain no NUL",
                    ));
                }
                let budget = a.budget_tokens.map(|b| b as usize).unwrap_or(0);
                let pack = store.build_context_pack(project_id, &a.task, budget, &a.focus_files)?;
                Ok(pack.text)
            }),
        "remember" => parse_args::<RememberArgs>(args)
            .map_err(CortexError::invalid)
            .and_then(|a| {
                let input = RememberInput {
                    kind: Some(a.kind),
                    title: a.title,
                    content: a.content,
                    summary: a.summary,
                    status: a.status,
                    confidence: a.confidence,
                    source_url: a.source_url,
                    file_path: a.file_path,
                    tags: a.tags,
                    evidence_ids: a.evidence_ids,
                    contradicts_ids: a.contradicts_ids,
                    meta: a.meta,
                };
                let outcome = store.remember(project_id, input)?;
                let mut out = if outcome.deduped {
                    format!(
                        "deduped: existing [{}] {}/{} — {}",
                        outcome.node.id,
                        outcome.node.kind.as_str(),
                        outcome.node.status,
                        truncate_words(&sanitize_untrusted(&outcome.node.title).0, 100)
                    )
                } else {
                    format!(
                        "saved [{}] {}/{} conf={:.2} — {}",
                        outcome.node.id,
                        outcome.node.kind.as_str(),
                        outcome.node.status,
                        outcome.node.confidence.unwrap_or(0.5),
                        truncate_words(&sanitize_untrusted(&outcome.node.title).0, 100)
                    )
                };
                if outcome.redacted {
                    out.push_str("\nnote: secret-like text was redacted before saving");
                }
                if outcome.edges_added > 0 {
                    out.push_str(&format!("\nedges: +{}", outcome.edges_added));
                }
                if !outcome.similar.is_empty() {
                    out.push_str("\nsimilar:");
                    for s in outcome.similar.iter().take(3) {
                        out.push_str(&format!(
                            "\n- [{}] {} ({:.2}) {}",
                            s.id,
                            s.kind,
                            s.score,
                            truncate_words(&s.title, 70)
                        ));
                    }
                }
                Ok(out)
            }),
        "search" => parse_args::<SearchArgs>(args)
            .map_err(CortexError::invalid)
            .and_then(|a| {
                let kind = match a.kind.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(k) => Some(NodeKind::parse(k)?),
                    None => None,
                };
                let limit = a.limit.map(|l| l as usize).unwrap_or(8);
                let hits = store.hybrid_search(project_id, &a.query, kind, limit)?;
                if hits.is_empty() {
                    return Ok("no matches".to_string());
                }
                let mut out = String::new();
                for (idx, hit) in hits.iter().enumerate() {
                    let n = &hit.node;
                    if idx > 0 {
                        out.push('\n');
                    }
                    let (safe_title, title_flagged) = sanitize_untrusted(&n.title);
                    let (safe_text, content_flagged) = sanitize_untrusted(
                        &n.summary.clone().unwrap_or_else(|| n.content.clone()),
                    );
                    if title_flagged || content_flagged {
                        out.push_str("⚠ ");
                    }
                    out.push_str(&format!(
                        "{}. [{}] {}/{} {:.2}: {} — {}",
                        idx + 1,
                        n.id,
                        n.kind.as_str(),
                        n.status,
                        hit.score,
                        truncate_words(&safe_title, 90),
                        truncate_words(&safe_text, 160)
                    ));
                    if let Some(fp) = &n.file_path {
                        out.push_str(&format!(" (file: {})", truncate_chars(fp, 60)));
                    }
                    if let Some(url) = &n.source_url {
                        out.push_str(&format!(" (source: {})", truncate_chars(url, 80)));
                    }
                }
                Ok(out)
            }),
        "link" => parse_args::<LinkArgs>(args)
            .map_err(CortexError::invalid)
            .and_then(|a| {
                let edge = store.link(project_id, &a.from_id, &a.to_id, &a.relation, a.note.as_deref())?;
                Ok(format!(
                    "linked [{}] -{}-> [{}] (w={:.2})",
                    edge.from_id, edge.relation, edge.to_id, edge.weight
                ))
            }),
        "checkpoint" => parse_args::<CheckpointArgs>(args)
            .map_err(CortexError::invalid)
            .and_then(|a| match a.action.trim().to_ascii_lowercase().as_str() {
                "create" => {
                    let cp = store.create_checkpoint(project_id, a.label.as_deref(), "manual")?;
                    let kb = (cp.byte_count as f64) / 1024.0;
                    let note = cp
                        .meta
                        .get("skippedLarge")
                        .and_then(|v| v.as_i64())
                        .filter(|n| *n > 0)
                        .map(|n| format!(" ({} large file(s) skipped)", n))
                        .unwrap_or_default();
                    Ok(format!(
                        "checkpoint [{}] created: {} files, {:.1} KB — {}{}",
                        cp.id, cp.file_count, kb, cp.label, note
                    ))
                }
                "list" => {
                    let limit = a.limit.map(|l| l as usize).unwrap_or(10).clamp(1, 50);
                    let cps = store.list_checkpoints(project_id, limit)?;
                    if cps.is_empty() {
                        return Ok("no checkpoints".to_string());
                    }
                    let mut out = String::new();
                    for (i, cp) in cps.iter().enumerate() {
                        if i > 0 {
                            out.push('\n');
                        }
                        out.push_str(&format!(
                            "[{}] {} {} ({} files, {:.1} KB) {}",
                            cp.id,
                            iso_from_ms(cp.created_at),
                            cp.kind,
                            cp.file_count,
                            cp.byte_count as f64 / 1024.0,
                            cp.label
                        ));
                    }
                    Ok(out)
                }
                "rollback" => {
                    let cid = require_checkpoint_id(&a).map_err(CortexError::invalid)?;
                    let remove_created = a.remove_created.unwrap_or(true);
                    let outcome = store.rollback_checkpoint(project_id, &cid, remove_created)?;
                    let mut out = format!(
                        "rolled back to [{}]: restored {}, unchanged {}, removed {} new file(s), skipped {}; recovery checkpoint [{}]",
                        outcome.checkpoint_id,
                        outcome.restored_count,
                        outcome.unchanged_count,
                        outcome.removed_created_count,
                        outcome.skipped_count,
                        outcome.recovery_checkpoint_id
                    );
                    if !outcome.removed_created_paths.is_empty() {
                        out.push_str("\nremoved:");
                        for p in outcome.removed_created_paths.iter().take(8) {
                            out.push_str(&format!("\n- {p}"));
                        }
                        if outcome.removed_created_count > 8 {
                            out.push_str(&format!(
                                "\n- … and {} more (see GUI checkpoints)",
                                outcome.removed_created_count - 8
                            ));
                        }
                    }
                    if !outcome.errors.is_empty() {
                        out.push_str("\nerrors:");
                        for e in &outcome.errors {
                            out.push_str(&format!("\n- {}", truncate_chars(e, 120)));
                        }
                    }
                    if !outcome.warnings.is_empty() {
                        out.push_str("\nwarnings:");
                        for w in &outcome.warnings {
                            out.push_str(&format!("\n- {}", truncate_chars(w, 160)));
                        }
                    }
                    Ok(out)
                }
                other => Err(CortexError::invalid(format!(
                    "unknown checkpoint action '{other}'; use create, list or rollback"
                ))),
            }),
        "verify" => parse_args::<VerifyArgs>(args)
            .map_err(CortexError::invalid)
            .and_then(|a| {
                let outcome = store.record_verification(
                    project_id,
                    a.checkpoint_id.as_deref(),
                    &a.name,
                    a.command.as_deref(),
                    &a.result,
                    a.notes.as_deref(),
                    a.auto_revert,
                )?;
                let v = &outcome.verification;
                let mut out = format!(
                    "recorded [{}] name=\"{}\" result={}",
                    v.id,
                    truncate_words(&v.name, 60),
                    v.result
                );
                if v.result != "pass" {
                    if let Some(summary) = &v.rollback_summary {
                        out.push_str(&format!("\n{summary}"));
                    } else if a.checkpoint_id.is_none() {
                        out.push_str("\nWARNING: no checkpoint_id was provided, so nothing was rolled back. Revert the failed edits or use a checkpoint before retrying.");
                    } else if a.auto_revert == Some(false) {
                        out.push_str("\nnote: auto_revert=false, checkpoint was NOT rolled back.");
                    }
                }
                Ok(out)
            }),
        "hygiene" => parse_args::<HygieneArgs>(args)
            .map_err(CortexError::invalid)
            .and_then(|a| match a.action.trim().to_ascii_lowercase().as_str() {
                "scan" => {
                    let report = store.hygiene_scan(project_id)?;
                    Ok(format_report_compact(&report))
                }
                "clean" => {
                    let outcome = store.hygiene_clean_junk(project_id)?;
                    let mut out = format!(
                        "cleaned {} junk file(s); failed {}",
                        outcome.removed_count, outcome.failed.len()
                    );
                    for p in outcome.removed.iter().take(20) {
                        out.push_str(&format!("\n- removed {p}"));
                    }
                    if outcome.removed_count > 20 {
                        out.push_str(&format!("\n- … and {} more", outcome.removed_count - 20));
                    }
                    for f in &outcome.failed {
                        out.push_str(&format!("\n- failed: {}", truncate_chars(f, 120)));
                    }
                    Ok(out)
                }
                other => Err(CortexError::invalid(format!(
                    "unknown hygiene action '{other}'; use scan or clean"
                ))),
            }),
        other => {
            return tool_error(format!("unknown tool '{other}'"));
        }
    };
    match result {
        Ok(text) => tool_result(text, false),
        Err(e) => tool_error(e.to_string()),
    }
}

fn rpc_ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn rpc_err(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// Handle a single JSON-RPC message. Returns `None` for notifications and
/// for lifecycle messages that do not expect a reply.
pub fn handle_rpc(store: &Store, project_id: &str, msg: &Value, version: &str) -> Option<Value> {
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let id = msg.get("id").cloned();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);

    // Notifications (no id) never receive a response.
    id.as_ref()?;
    let id = id.unwrap_or(Value::Null);

    match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            // Echo only protocol revisions we actually support; never reflect
            // arbitrary client strings back.
            let protocol = if SUPPORTED_PROTOCOLS.contains(&requested) {
                requested.to_string()
            } else {
                MCP_PROTOCOL_DEFAULT.to_string()
            };
            Some(rpc_ok(
                id,
                json!({
                    "protocolVersion": protocol,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "listChanged": false, "subscribe": false },
                        "prompts": { "listChanged": false }
                    },
                    "serverInfo": { "name": SERVER_NAME, "version": version },
                    "instructions": SERVER_INSTRUCTIONS
                }),
            ))
        }
        "ping" => Some(rpc_ok(id, json!({}))),
        "tools/list" => Some(rpc_ok(id, json!({ "tools": tool_definitions() }))),
        "tools/call" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned();
            if name.is_empty() {
                return Some(rpc_err(id, -32602, "missing tool name"));
            }
            let known = tool_definitions()
                .iter()
                .any(|t| t.get("name").and_then(|n| n.as_str()) == Some(name));
            if !known {
                return Some(rpc_err(id, -32602, &format!("unknown tool '{name}'")));
            }
            Some(rpc_ok(id, call_tool(store, project_id, name, args)))
        }
        "resources/list" => Some(rpc_ok(
            id,
            json!({
                "resources": [{
                    "uri": "cortex://protocol",
                    "name": "Cortex protocol",
                    "description": "Compact agent protocol for memory, context packs, truth rules, checkpoints and hygiene.",
                    "mimeType": "text/markdown"
                }]
            }),
        )),
        "resources/read" => {
            let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            if uri == "cortex://protocol" {
                Some(rpc_ok(
                    id,
                    json!({ "contents": [{ "uri": uri, "mimeType": "text/markdown", "text": SKILL_MD }] }),
                ))
            } else {
                Some(rpc_err(id, -32002, "resource not found"))
            }
        }
        "resources/templates/list" => Some(rpc_ok(id, json!({ "resourceTemplates": [] }))),
        "prompts/list" => Some(rpc_ok(id, json!({ "prompts": [] }))),
        "shutdown" => Some(rpc_ok(id, Value::Null)),
        other => Some(rpc_err(id, -32601, &format!("method not found: {other}"))),
    }
}

/// Read one `\n`-terminated line with a hard byte limit. Returns:
/// - `Ok(None)` on EOF with no bytes,
/// - `Ok(Some(false))` for a complete line within the limit,
/// - `Ok(Some(true))` when the line exceeded `max` (the rest of the line is
///   consumed and discarded so the stream stays in sync).
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max: usize,
) -> std::io::Result<Option<bool>> {
    out.clear();
    let mut too_long = false;
    let mut any = false;
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            if !any {
                return Ok(None);
            }
            if out.last() == Some(&b'\r') {
                out.pop();
            }
            return Ok(Some(too_long));
        }
        any = true;
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            if !too_long {
                if out.len().saturating_add(pos) > max {
                    too_long = true;
                    out.clear();
                } else {
                    out.extend_from_slice(&buf[..pos]);
                }
            }
            reader.consume(pos + 1);
            if out.last() == Some(&b'\r') {
                out.pop();
            }
            return Ok(Some(too_long));
        }
        let len = buf.len();
        if !too_long {
            if out.len().saturating_add(len) > max {
                too_long = true;
                out.clear();
            } else {
                out.extend_from_slice(buf);
            }
        }
        reader.consume(len);
    }
}

/// Run the MCP stdio server loop until stdin closes or an `exit` notification
/// arrives. Logs must go to stderr; stdout carries only protocol messages.
pub fn serve_stdio(
    store: Store,
    project_id: String,
    version: &str,
    mut input: impl BufRead,
    mut output: impl Write,
) -> Result<()> {
    let mut raw = Vec::new();
    loop {
        match read_bounded_line(&mut input, &mut raw, MAX_LINE_BYTES)? {
            None => break,
            Some(true) => {
                let resp = rpc_err(Value::Null, -32600, "invalid request: message too large");
                writeln!(output, "{}", resp)?;
                output.flush()?;
                continue;
            }
            Some(false) => {}
        }
        let line = match std::str::from_utf8(&raw) {
            Ok(s) => s,
            Err(_) => {
                let resp = rpc_err(Value::Null, -32700, "parse error: invalid UTF-8");
                writeln!(output, "{}", resp)?;
                output.flush()?;
                continue;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let resp = rpc_err(Value::Null, -32700, &format!("parse error: {e}"));
                writeln!(output, "{}", resp)?;
                output.flush()?;
                continue;
            }
        };
        if msg.get("method").and_then(|m| m.as_str()) == Some("exit") {
            break;
        }
        if let Some(resp) = handle_rpc(&store, &project_id, &msg, version) {
            writeln!(output, "{}", resp)?;
            output.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CorePaths;
    use crate::model::RememberInput;

    fn test_store() -> (tempfile::TempDir, Store, String) {
        let dir = tempfile::tempdir().unwrap();
        let paths = CorePaths::new(dir.path().join("data"));
        let store = Store::open(&paths).unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let project = store.ensure_project_at(&ws).unwrap();
        (dir, store, project.id)
    }

    #[test]
    fn tool_list_is_compact_seven_tools() {
        let tools = tool_definitions();
        assert_eq!(tools.len(), 7);
        for t in &tools {
            let desc = t["description"].as_str().unwrap();
            assert!(desc.len() < 220, "tool description too long: {desc}");
        }
        let tokens = tool_list_tokens();
        assert!(tokens < 1600, "tools/list is too heavy: {tokens} tokens");
    }

    #[test]
    fn initialize_and_tools_call_roundtrip() {
        let (_dir, store, pid) = test_store();
        let init = handle_rpc(
            &store,
            &pid,
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
            "0.1.0",
        )
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "cortex");

        let resp = handle_rpc(
            &store,
            &pid,
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"remember","arguments":{"kind":"claim","title":"T","content":"C","status":"verified"}}}),
            "0.1.0",
        )
        .unwrap();
        assert_eq!(resp["result"]["isError"], true);
        assert!(
            resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("requires evidence")
        );

        let resp = handle_rpc(
            &store,
            &pid,
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"remember","arguments":{"kind":"fact","title":"SQLite WAL","content":"WAL allows concurrent readers","status":"verified","source_url":"https://sqlite.org/wal.html"}}}),
            "0.1.0",
        )
        .unwrap();
        assert_eq!(resp["result"]["isError"], false);
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("saved [n_"));

        let resp = handle_rpc(
            &store,
            &pid,
            &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"context_pack","arguments":{"task":"enable WAL mode for sqlite concurrency","budget_tokens":500}}}),
            "0.1.0",
        )
        .unwrap();
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("SQLite WAL"), "pack missing fact: {text}");
        assert!(text.contains("https://sqlite.org/wal.html"));
    }

    #[test]
    fn notifications_get_no_reply() {
        let (_dir, store, pid) = test_store();
        let resp = handle_rpc(
            &store,
            &pid,
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            "0.1.0",
        );
        assert!(resp.is_none());
    }

    #[test]
    fn stdio_roundtrip() {
        let (_dir, store, pid) = test_store();
        let ws = store.require_project(&pid).unwrap();
        let _ = ws;
        let input = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n";
        let mut out = Vec::new();
        serve_stdio(store, pid, "0.1.0", &input[..], &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        let first: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(first["id"], 1);
        let second: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(second["result"]["tools"].as_array().unwrap().len(), 7);
    }

    #[test]
    fn oversized_line_is_rejected_without_killing_the_stream() {
        let (_dir, store, pid) = test_store();
        let mut input = Vec::new();
        input.extend(std::iter::repeat_n(b'x', MAX_LINE_BYTES + 128));
        input.push(b'\n');
        input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}\n");
        let mut out = Vec::new();
        serve_stdio(store, pid, "0.1.0", &input[..], &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "expected error + ping response");
        let first: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(first["error"]["code"], -32600);
        let second: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(second["id"], 7);
        assert_eq!(second["result"], json!({}));
    }

    #[test]
    fn remember_dedupes_and_redacts() {
        let (_dir, store, pid) = test_store();
        let input = RememberInput {
            kind: Some("fact".into()),
            title: "Key".into(),
            content: "token sk-abcdef1234567890abcd".into(),
            ..Default::default()
        };
        let out = store.remember(&pid, input.clone()).unwrap();
        assert!(out.redacted);
        assert!(!out.node.content.contains("sk-abcdef"));
        let out2 = store.remember(&pid, input).unwrap();
        assert!(out2.deduped);
        assert_eq!(out.node.id, out2.node.id);
    }
}

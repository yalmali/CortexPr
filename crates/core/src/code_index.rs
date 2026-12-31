//! Unified code brain: a lightweight symbol/block graph for source files.
//!
//! Combines "graphify" style relationships (files, symbols, imports, calls)
//! with Serena-style symbol/block retrieval and exact, hash-guarded edits.
//! The index is intentionally local and deterministic: tree-sitter grammars
//! for Rust, TypeScript/TSX, JavaScript and Python, stored in SQLite.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, UNIX_EPOCH};

use regex::Regex;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Parser};

use crate::checkpoint::{list_workspace_files_excluding, path_has_symlink, project_root};
use crate::error::{CortexError, Result};
use crate::ids::{full_hash, short_hash};
use crate::provenance::Definition;
use crate::redact::sanitize_untrusted;
use crate::store::{Store, normalize_file_path};
use crate::util::{collapse_ws, estimate_tokens, iso_from_ms, now_ms, truncate_chars};

/// Definitions of one file in the answer to a question.
pub(crate) const MAX_HITS_PER_FILE: usize = 3;
/// Less than a word in the name (0.3), so a definition stays ahead of a mention.
const TEXT_WORD_WEIGHT: f32 = 0.25;
pub const CODE_MAX_FILES: usize = 5000;
pub const CODE_MAX_BLOCK_LINES: usize = 300;
pub const CODE_MAX_EDIT_FILES: usize = 12;
/// References read to count them; an answer lists at most 60.
const MAX_REFERENCES: i64 = 5000;
pub const CODE_MAX_EDIT_CHARS: usize = 32_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeIndexReport {
    pub indexed_files: usize,
    pub unchanged_files: usize,
    pub removed_files: usize,
    pub skipped_files: usize,
    /// The first skipped files, each with the reason.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<SkippedFile>,
    pub symbols: usize,
    pub edges: usize,
    pub truncated: bool,
    pub duration_ms: u64,
}

/// A source file the index left out: code search cannot find what is in it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedFile {
    pub path: String,
    pub reason: String,
}

/// Skipped files named in a report.
const SKIPPED_MAX: usize = 50;

impl CodeIndexReport {
    fn skip(&mut self, path: &str, reason: impl Into<String>) {
        self.skipped_files += 1;
        if self.skipped.len() < SKIPPED_MAX {
            self.skipped.push(SkippedFile {
                path: path.to_string(),
                reason: reason.into(),
            });
        }
    }

    /// `path (reason)` of the first skipped files; empty when there are none.
    pub fn skipped_line(&self) -> String {
        const SHOWN: usize = 5;
        let mut names: Vec<String> = self
            .skipped
            .iter()
            .take(SHOWN)
            .map(|s| format!("{} ({})", sanitize_untrusted(&s.path).0, s.reason))
            .collect();
        if self.skipped_files > names.len() && !names.is_empty() {
            names.push(format!("+{} more", self.skipped_files - names.len()));
        }
        names.join(", ")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeIndexStats {
    pub files: i64,
    pub symbols: i64,
    pub edges: i64,
    pub tokens: i64,
    pub lines: i64,
    pub last_indexed_at: Option<i64>,
    pub languages: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeSymbol {
    pub id: String,
    pub file_path: String,
    pub name: String,
    pub kind: String,
    pub parent: Option<String>,
    pub start_line: u32,
    pub end_line: u32,
    pub signature: String,
    pub tokens: i64,
    pub snippet_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeHit {
    pub symbol: CodeSymbol,
    pub score: f32,
    pub file_sha: String,
    pub file_tokens: i64,
    /// The file changed after it was indexed, so the lines may have moved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
    /// The comment that matched, when neither name, file nor signature shows
    /// why this is an answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeBlock {
    pub id: String,
    pub file_path: String,
    pub lang: String,
    pub name: String,
    pub kind: String,
    pub start_line: u32,
    pub end_line: u32,
    pub signature: String,
    pub body: String,
    pub file_sha: String,
    pub file_tokens: usize,
    /// Last line of the file when nobody asked for a range and the block ends
    /// before it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continues_to: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeEditInput {
    /// Replace a whole symbol by its id (preferred).
    #[serde(default)]
    pub id: Option<String>,
    /// Or replace a line range: file + start_line + end_line + sha (8+ hex prefix).
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub start_line: Option<u32>,
    #[serde(default)]
    pub end_line: Option<u32>,
    #[serde(default)]
    pub sha: Option<String>,
    pub new_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditedFile {
    pub path: String,
    pub sha: String,
    pub start_line: u32,
    pub end_line: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodePreviewChange {
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub chars_added: usize,
    pub chars_removed: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeEditReport {
    pub edited_files: Vec<EditedFile>,
    pub checkpoint_id: Option<String>,
    pub reindexed: bool,
    pub duration_ms: u64,
    #[serde(default)]
    pub preview: bool,
    #[serde(default)]
    pub preview_token: Option<String>,
    #[serde(default)]
    pub changes: Vec<CodePreviewChange>,
}

/// Target selector for a read-only `code plan` call. Any of `id`, `query`,
/// `file` or `files[]` may be supplied; at least one non-empty value is
/// required. `From<&str>` infers symbol id / file path / query heuristically.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodePlanTarget {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
}

fn target_from_str(raw: &str) -> CodePlanTarget {
    let t = raw.trim();
    if t.starts_with("s_") {
        CodePlanTarget {
            id: Some(t.to_string()),
            ..Default::default()
        }
    } else if t.contains('/') || t.contains('\\') || Path::new(t).extension().is_some() {
        CodePlanTarget {
            file: Some(t.to_string()),
            ..Default::default()
        }
    } else {
        CodePlanTarget {
            query: Some(t.to_string()),
            ..Default::default()
        }
    }
}

impl From<&str> for CodePlanTarget {
    fn from(raw: &str) -> Self {
        target_from_str(raw)
    }
}

impl From<String> for CodePlanTarget {
    fn from(raw: String) -> Self {
        target_from_str(&raw)
    }
}

impl From<&String> for CodePlanTarget {
    fn from(raw: &String) -> Self {
        target_from_str(raw)
    }
}

impl From<Option<&str>> for CodePlanTarget {
    fn from(raw: Option<&str>) -> Self {
        raw.map(target_from_str).unwrap_or_default()
    }
}

impl From<&CodePlanTarget> for CodePlanTarget {
    fn from(raw: &CodePlanTarget) -> Self {
        raw.clone()
    }
}

#[derive(Debug, Clone)]
struct PlanFileInfo {
    path: String,
    lang: String,
    sha: String,
    indexed_at: i64,
    symbols_count: i64,
}

#[derive(Debug, Clone)]
struct PlanCaller {
    relation: String,
    file_path: String,
    from_symbol: String,
    from_kind: Option<String>,
    from_name: Option<String>,
    line: Option<u32>,
    sha: String,
    to_name: String,
}

#[derive(Debug, Clone)]
pub(crate) struct PlanTestCandidate {
    pub(crate) id: String,
    pub(crate) file_path: String,
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) start_line: u32,
    pub(crate) direct: bool,
}

#[derive(Debug, Clone)]
struct RawPlanMemory {
    id: String,
    kind: String,
    title: String,
    content: String,
    summary: Option<String>,
    status: String,
    file_path: Option<String>,
    tags: String,
    file_fingerprint: Option<String>,
    updated_at: i64,
    file_match: bool,
}

#[derive(Debug, Clone)]
struct PlanMemory {
    id: String,
    kind: String,
    status: String,
    title: String,
    excerpt: String,
    file_path: Option<String>,
    stale: bool,
    file_match: bool,
    updated_at: i64,
}

pub(crate) fn is_test_path(path: &str) -> bool {
    let lower = path.replace('\\', "/").to_lowercase();
    let file = lower.rsplit('/').next().unwrap_or("");
    let stem = file.split('.').next().unwrap_or(file);
    lower
        .split('/')
        .any(|seg| matches!(seg, "test" | "tests" | "__tests__" | "spec" | "specs"))
        || matches!(stem, "test" | "tests" | "spec" | "specs")
        || file.starts_with("test_")
        || file.starts_with("spec_")
        || file.contains("_test.")
        || file.contains(".test.")
        || file.contains("-test.")
        || file.contains("_spec.")
        || file.contains(".spec.")
}

fn is_test_symbol(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.starts_with("test_")
        || lower.starts_with("spec_")
        || lower == "test"
        || lower.ends_with("_test")
        || lower.ends_with("_spec")
}

fn file_stem_lower(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn memory_kind_rank(kind: &str) -> u8 {
    match kind {
        "dead_end" => 0,
        "decision" => 1,
        "fact" => 2,
        _ => 3,
    }
}

fn plan_section(
    lines: &mut Vec<String>,
    title: &str,
    entries: &[String],
    empty_line: &str,
    limit: usize,
) {
    lines.push(title.to_string());
    if entries.is_empty() {
        lines.push(empty_line.to_string());
        return;
    }
    let take = limit.min(entries.len());
    for entry in entries.iter().take(take) {
        lines.push(entry.clone());
    }
    if entries.len() > take {
        let extra = entries.len() - take;
        lines.push(format!(
            "- … and {extra} more (limit={limit}); narrow target or raise limit"
        ));
    }
}

#[derive(Debug, Clone)]
struct ExtractedSymbol {
    id: String,
    name: String,
    kind: &'static str,
    parent: Option<String>,
    start_line: u32,
    end_line: u32,
    start_col: u32,
    end_col: u32,
    signature: String,
    preview: String,
    snippet_hash: String,
    tokens: i64,
    calls: Vec<String>,
}

#[derive(Debug, Clone)]
struct IndexedFileStat {
    size: i64,
    mtime: i64,
    sha: String,
}

fn ext_lang(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    if name.ends_with(".min.js") || name.ends_with(".min.ts") || name.ends_with(".min.css") {
        return None;
    }
    if name.ends_with(".d.ts") {
        return Some("typescript");
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "rs" => Some("rust"),
        "ts" | "mts" | "cts" => Some("typescript"),
        "tsx" => Some("tsx"),
        "js" | "jsx" | "mjs" | "cjs" => Some("javascript"),
        "py" | "pyi" => Some("python"),
        "go" => Some("go"),
        _ => None,
    }
}

fn parser_for(lang: &str) -> Option<Parser> {
    let mut p = Parser::new();
    let language: tree_sitter::Language = match lang {
        "rust" => tree_sitter_rust::LANGUAGE.into(),
        "typescript" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        "javascript" => tree_sitter_javascript::LANGUAGE.into(),
        "python" => tree_sitter_python::LANGUAGE.into(),
        "go" => tree_sitter_go::LANGUAGE.into(),
        _ => return None,
    };
    p.set_language(&language).ok()?;
    Some(p)
}

fn definition_kind(lang: &str, kind: &str, in_container: bool) -> Option<&'static str> {
    match lang {
        "rust" => match kind {
            "function_item" | "function_signature_item" => {
                Some(if in_container { "method" } else { "function" })
            }
            "struct_item" => Some("struct"),
            "enum_item" => Some("enum"),
            "trait_item" => Some("trait"),
            "type_item" => Some("type"),
            "const_item" | "static_item" => Some("constant"),
            "macro_definition" => Some("macro"),
            "mod_item" => Some("module"),
            "union_item" => Some("union"),
            _ => None,
        },
        "typescript" | "tsx" | "javascript" => match kind {
            "function_declaration" | "generator_function_declaration" | "function_signature" => {
                Some("function")
            }
            "class_declaration" | "abstract_class_declaration" => Some("class"),
            "interface_declaration" => Some("interface"),
            "type_alias_declaration" => Some("type"),
            "enum_declaration" => Some("enum"),
            "method_definition" | "method_signature" | "abstract_method_signature" => {
                Some("method")
            }
            "namespace_declaration" | "internal_module" => Some("module"),
            _ => None,
        },
        "python" => match kind {
            "function_definition" => Some(if in_container { "method" } else { "function" }),
            "class_definition" => Some("class"),
            _ => None,
        },
        // Methods and types: see `visit_go`.
        "go" => match kind {
            "function_declaration" => Some("function"),
            "method_elem" => Some("method"),
            "const_spec" => Some("constant"),
            "var_spec" => Some("variable"),
            _ => None,
        },
        _ => None,
    }
}

/// Go says to which type a method belongs in the method itself, and what kind
/// of type it is one level below the name. Tells whether that was done here.
fn visit_go(
    node: Node<'_>,
    src: &[u8],
    project_id: &str,
    rel_path: &str,
    out: &mut Vec<ExtractedSymbol>,
) -> bool {
    match node.kind() {
        "method_declaration" => {
            let receiver = node.child_by_field_name("receiver");
            // `(s *Server)`, `(Server)`, `(l *List[T])`
            let owner = receiver.map(|r| node_text(r, src)).unwrap_or_default();
            let owner = owner.trim_matches(['(', ')']).split('[').next();
            let owner = owner.and_then(|o| o.split([' ', '*']).rfind(|part| !part.is_empty()));
            if let Some(name) = get_name(node, src) {
                push_fields(node, &name, "method", src, owner, project_id, rel_path, out);
            }
        }
        "type_declaration" => {
            let mut cursor = node.walk();
            let specs: Vec<Node<'_>> = node.named_children(&mut cursor).collect();
            let is_single = specs.iter().filter(|s| s.kind() != "comment").count() == 1;
            for spec in specs {
                let Some(name) = get_name(spec, src) else {
                    continue;
                };
                let body = spec.child_by_field_name("type");
                let kind = match body.map(|b| b.kind()) {
                    Some("struct_type") => "struct",
                    Some("interface_type") => "interface",
                    _ => "type",
                };
                // Its comment stands above the word `type`.
                let whole = if is_single { node } else { spec };
                push_fields(whole, &name, kind, src, None, project_id, rel_path, out);
                if let Some(body) = body.filter(|_| kind == "interface") {
                    let mut cursor = body.walk();
                    for method in body.named_children(&mut cursor) {
                        if method.kind() == "method_elem"
                            && let Some(called) = get_name(method, src)
                        {
                            let owner = Some(name.as_str());
                            push_fields(
                                method, &called, "method", src, owner, project_id, rel_path, out,
                            );
                        }
                    }
                }
            }
        }
        _ => return false,
    }
    true
}

fn is_container(lang: &str, kind: &str) -> bool {
    match lang {
        "rust" => matches!(kind, "impl_item" | "trait_item" | "mod_item"),
        "typescript" | "tsx" | "javascript" => matches!(
            kind,
            "class_declaration"
                | "abstract_class_declaration"
                | "interface_declaration"
                | "namespace_declaration"
                | "internal_module"
                | "class"
        ),
        "python" => kind == "class_definition",
        _ => false,
    }
}

fn node_text<'a>(node: Node<'_>, src: &'a [u8]) -> &'a str {
    std::str::from_utf8(&src[node.byte_range()]).unwrap_or("")
}

fn get_name(node: Node<'_>, src: &[u8]) -> Option<String> {
    if let Some(n) = node.child_by_field_name("name") {
        let t = node_text(n, src).trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    let mut cursor = node.walk();
    for ch in node.named_children(&mut cursor) {
        if matches!(
            ch.kind(),
            "identifier"
                | "type_identifier"
                | "field_identifier"
                | "property_identifier"
                | "shorthand_property_identifier"
                | "namespace_identifier"
        ) {
            let t = node_text(ch, src).trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

fn clean_type_name(raw: &str) -> String {
    let t = raw.trim();
    let t = t.split(" where ").next().unwrap_or(t);
    let t = t.split('<').next().unwrap_or(t);
    let t = t.split('(').next().unwrap_or(t);
    t.trim().trim_start_matches('&').trim().to_string()
}

fn impl_type_name(node: Node<'_>, src: &[u8]) -> Option<String> {
    if let Some(n) = node.child_by_field_name("type") {
        let t = clean_type_name(node_text(n, src));
        if !t.is_empty() {
            return Some(t);
        }
    }
    let text = node_text(node, src);
    let rest = text.trim_start().strip_prefix("impl")?.trim_start();
    let rest = rest.split(" where ").next().unwrap_or(rest);
    let rest = if let Some((_, ty)) = rest.split_once(" for ") {
        ty
    } else {
        rest
    };
    let name = clean_type_name(rest.split('{').next().unwrap_or(rest));
    if name.is_empty() { None } else { Some(name) }
}

fn qualified(parent: Option<&str>, name: &str) -> String {
    match parent {
        Some(p) if !p.is_empty() => format!("{p}.{name}"),
        _ => name.to_string(),
    }
}

/// Nesting below this is not searched for definitions. The walk is recursive,
/// so without a limit one hostile file overflows the stack.
const MAX_SYNTAX_DEPTH: usize = 400;

#[allow(clippy::too_many_arguments)]
fn visit_node(
    node: Node<'_>,
    src: &[u8],
    lang: &str,
    parent: Option<&str>,
    project_id: &str,
    rel_path: &str,
    depth: usize,
    out: &mut Vec<ExtractedSymbol>,
) {
    if depth > MAX_SYNTAX_DEPTH {
        return;
    }
    let kind = node.kind();

    // Transparent wrappers: export / decorators.
    if kind == "export_statement" {
        let mut c = node.walk();
        for ch in node.named_children(&mut c) {
            visit_node(ch, src, lang, parent, project_id, rel_path, depth + 1, out);
        }
        return;
    }
    if kind == "decorated_definition" {
        // Range includes decorators; name/kind from the inner definition.
        let mut c = node.walk();
        for ch in node.named_children(&mut c) {
            if definition_kind(lang, ch.kind(), parent.is_some()).is_some() {
                push_symbol(node, ch, src, lang, parent, project_id, rel_path, out);
                if is_container(lang, ch.kind()) {
                    let name = get_name(ch, src).unwrap_or_default();
                    let mut inner = ch.walk();
                    for member in ch.named_children(&mut inner) {
                        visit_node(
                            member,
                            src,
                            lang,
                            Some(&name),
                            project_id,
                            rel_path,
                            depth + 1,
                            out,
                        );
                    }
                }
                break;
            }
        }
        return;
    }

    if lang == "go" && visit_go(node, src, project_id, rel_path, out) {
        return;
    }

    // Rust impl blocks: methods belong to the implemented type.
    if lang == "rust" && kind == "impl_item" {
        let ty = impl_type_name(node, src);
        let mut c = node.walk();
        for ch in node.named_children(&mut c) {
            visit_node(
                ch,
                src,
                lang,
                ty.as_deref(),
                project_id,
                rel_path,
                depth + 1,
                out,
            );
        }
        return;
    }

    // TypeScript/JS function-valued variables: const foo = () => {} / function() {}
    if matches!(lang, "typescript" | "tsx" | "javascript")
        && matches!(kind, "lexical_declaration" | "variable_declaration")
    {
        let mut c = node.walk();
        for ch in node.named_children(&mut c) {
            if ch.kind() == "variable_declarator" {
                let value_fn = ch
                    .child_by_field_name("value")
                    .map(|v| {
                        matches!(
                            v.kind(),
                            "arrow_function" | "function_expression" | "function"
                        )
                    })
                    .unwrap_or(false);
                if value_fn && let Some(name) = get_name(ch, src) {
                    let st = ch.start_position();
                    let en = ch.end_position();
                    let body_text = node_text(ch, src);
                    let qualified_name = qualified(parent, &name);
                    let id = symbol_id(
                        project_id,
                        rel_path,
                        "function",
                        &qualified_name,
                        st.row as u32 + 1,
                    );
                    out.push(ExtractedSymbol {
                        id,
                        name: name.clone(),
                        kind: "function",
                        parent: parent.map(str::to_string),
                        start_line: st.row as u32 + 1,
                        end_line: (en.row as u32 + 1).max(st.row as u32 + 1),
                        start_col: st.column as u32,
                        end_col: en.column as u32,
                        signature: signature_of(body_text, &name),
                        preview: truncate_chars(&collapse_ws(body_text), 400),
                        snippet_hash: full_hash(body_text.as_bytes()),
                        tokens: estimate_tokens(body_text) as i64,
                        calls: extract_calls(body_text, &name),
                    });
                }
            }
        }
        return;
    }

    if let Some(def_kind) = definition_kind(lang, kind, parent.is_some()) {
        push_symbol_from_node(node, src, def_kind, parent, project_id, rel_path, out);
        // Containers (classes, traits, modules, interfaces) are traversed for methods.
        if is_container(lang, kind) {
            let mut c = node.walk();
            for ch in node.named_children(&mut c) {
                visit_node(
                    ch,
                    src,
                    lang,
                    Some(&out.last().map(|s| s.name.clone()).unwrap_or_default()),
                    project_id,
                    rel_path,
                    depth + 1,
                    out,
                );
            }
        }
        return;
    }

    // Default: descend into named children.
    let mut c = node.walk();
    for ch in node.named_children(&mut c) {
        visit_node(ch, src, lang, parent, project_id, rel_path, depth + 1, out);
    }
}

#[allow(clippy::too_many_arguments)]
fn push_symbol(
    range_node: Node<'_>,
    inner: Node<'_>,
    src: &[u8],
    lang: &str,
    parent: Option<&str>,
    project_id: &str,
    rel_path: &str,
    out: &mut Vec<ExtractedSymbol>,
) {
    let Some(name) = get_name(inner, src) else {
        return;
    };
    let Some(def_kind) = definition_kind(lang, inner.kind(), parent.is_some()) else {
        return;
    };
    push_fields(
        range_node, &name, def_kind, src, parent, project_id, rel_path, out,
    );
}

fn push_symbol_from_node(
    node: Node<'_>,
    src: &[u8],
    def_kind: &'static str,
    parent: Option<&str>,
    project_id: &str,
    rel_path: &str,
    out: &mut Vec<ExtractedSymbol>,
) {
    let Some(name) = get_name(node, src) else {
        return;
    };
    // Anonymous Rust impl/trait items etc. are skipped by get_name.
    push_fields(
        node, &name, def_kind, src, parent, project_id, rel_path, out,
    );
}

/// The comment part of an indexed text, which ends where the definition starts.
fn comment_before<'a>(text: &'a str, signature: &str) -> Option<&'a str> {
    let head: String = signature.chars().take(24).collect();
    let end = text.find(head.trim_end())?;
    Some(text[..end].trim()).filter(|comment| !comment.is_empty())
}

fn shown_comment(comment: &str) -> String {
    let clean = crate::redact::sanitize_line(comment).0;
    crate::util::truncate_words(&clean, 100)
}

/// The comment or docstring at the top of a file.
fn file_doc(root: Node<'_>, src: &[u8]) -> String {
    let mut lines = Vec::new();
    let mut cursor = root.walk();
    for node in root.named_children(&mut cursor) {
        let text = node_text(node, src);
        let docstring = node.kind() == "expression_statement" && text.starts_with(['"', '\'']);
        if !node.kind().contains("comment") && !docstring {
            break;
        }
        lines.push(text);
    }
    let text = lines.join(" ").replace(['/', '*', '!', '#', '"'], " ");
    truncate_chars(&collapse_ws(&text), 400)
}

/// First words of the comment right above a definition: often the only place
/// that says in plain words what it does.
fn doc_comment(node: Node<'_>, src: &[u8]) -> String {
    let mut lines = Vec::new();
    let mut at = node;
    while let Some(prev) = at.prev_sibling() {
        let kind = prev.kind();
        if kind.contains("comment") {
            if prev.end_position().row + 1 < at.start_position().row {
                break;
            }
            lines.push(node_text(prev, src));
        } else if kind != "attribute_item" && kind != "decorator" {
            break;
        }
        at = prev;
    }
    lines.reverse();
    let text = lines.join(" ");
    let text = text.replace(['/', '*', '!'], " ");
    truncate_chars(&collapse_ws(&text), 300)
}

#[allow(clippy::too_many_arguments)]
fn push_fields(
    node: Node<'_>,
    name: &str,
    def_kind: &'static str,
    src: &[u8],
    parent: Option<&str>,
    project_id: &str,
    rel_path: &str,
    out: &mut Vec<ExtractedSymbol>,
) {
    let st = node.start_position();
    let en = node.end_position();
    let body_text = node_text(node, src);
    let start_line = st.row as u32 + 1;
    let end_line = (en.row as u32 + 1).max(start_line);
    let qualified_name = qualified(parent, name);
    let id = symbol_id(project_id, rel_path, def_kind, &qualified_name, start_line);
    out.push(ExtractedSymbol {
        id,
        name: name.to_string(),
        kind: def_kind,
        parent: parent.map(str::to_string),
        start_line,
        end_line,
        start_col: st.column as u32,
        end_col: en.column as u32,
        signature: signature_of(body_text, name),
        preview: format!(
            "{} {}",
            doc_comment(node, src),
            truncate_chars(&collapse_ws(body_text), 400)
        ),
        snippet_hash: full_hash(body_text.as_bytes()),
        tokens: estimate_tokens(body_text) as i64,
        // A class does not call what its methods call, and `def run(` is no call.
        calls: if matches!(def_kind, "class" | "trait" | "interface" | "module") {
            Vec::new()
        } else {
            extract_calls(body_text, name)
        },
    });
}

fn symbol_id(
    project_id: &str,
    rel_path: &str,
    kind: &str,
    qualified_name: &str,
    start_line: u32,
) -> String {
    format!(
        "s_{}",
        short_hash(&[
            project_id.as_bytes(),
            rel_path.as_bytes(),
            kind.as_bytes(),
            qualified_name.as_bytes(),
            &start_line.to_le_bytes(),
        ])
    )
}

fn calls_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b([\p{L}_][\p{L}\p{N}_]*)\s*\(").expect("valid regex"))
}

fn extract_calls(text: &str, own_name: &str) -> Vec<String> {
    const KEYWORDS: &[&str] = &[
        "if", "for", "while", "switch", "match", "loop", "return", "sizeof", "typeof", "catch",
        "function", "fn", "func", "def", "class", "struct", "enum", "impl", "new", "super", "self",
        "this", "assert", "println", "print", "format", "Some", "None", "Ok", "Err", "vec", "Vec",
        "String", "Option", "Result", "Box", "Arc", "Mutex", "usize", "isize", "i32", "i64", "u32",
        "u64", "f32", "f64", "bool", "str", "len", "main",
    ];
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for cap in calls_regex().captures_iter(text) {
        let Some(m) = cap.get(1) else { continue };
        let name = m.as_str();
        if name == own_name || name.len() < 2 || KEYWORDS.contains(&name) {
            continue;
        }
        if seen.insert(name.to_string()) {
            out.push(name.to_string());
            if out.len() >= 30 {
                break;
            }
        }
    }
    out
}

fn extract_imports(lang: &str, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut add = |s: &str| {
        let t = s
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .trim()
            .to_string();
        if !t.is_empty() && t.len() <= 120 && !out.contains(&t) && out.len() < 30 {
            out.push(t);
        }
    };
    match lang {
        "rust" => {
            for line in text.lines() {
                let t = line.trim();
                // `pub use x;` and `pub(crate) use x;` bring the file in as well.
                let t = match t.strip_prefix("pub") {
                    Some(rest) if rest.starts_with('(') => {
                        rest.split_once(')').map_or(t, |(_, r)| r.trim_start())
                    }
                    Some(rest) => rest.trim_start(),
                    None => t,
                };
                if let Some(rest) = t.strip_prefix("use ") {
                    let rest = rest.trim_end_matches(';');
                    // use a::b::{c, d}; -> keep a::b; also capture braced names crudely.
                    if let Some((base, braced)) = rest.split_once("::{") {
                        add(base);
                        for part in braced.trim_end_matches('}').split(',') {
                            let p = part.trim().split(" as ").next().unwrap_or("").trim();
                            if !p.is_empty() && p != "self" && p != "*" {
                                add(&format!("{base}::{p}"));
                            }
                        }
                    } else {
                        add(rest.split(" as ").next().unwrap_or(rest));
                    }
                }
            }
        }
        "python" => {
            let mut names = Vec::new();
            for line in text.lines() {
                let t = line.split('#').next().unwrap_or_default().trim();
                if let Some(rest) = t.strip_prefix("from ") {
                    if let Some((m, imported)) = rest.split_once(" import ") {
                        add(m);
                        let dot = if m.trim().ends_with('.') { "" } else { "." };
                        for part in imported.split(['(', ',', ')']) {
                            let name = part.trim().split(" as ").next().unwrap_or("");
                            if !name.is_empty() && name != "*" {
                                names.push(format!("{}{dot}{name}", m.trim()));
                            }
                        }
                    }
                } else if let Some(rest) = t.strip_prefix("import ") {
                    for part in rest.split(',') {
                        add(part.split(" as ").next().unwrap_or(part));
                    }
                }
            }
            // A name can be a module of its own. Last, so that the limit cuts
            // these and not the modules.
            names.iter().for_each(|n| add(n));
        }
        "go" => {
            let mut in_list = false;
            for line in text.lines() {
                let t = line.trim();
                let rest = match t.strip_prefix("import") {
                    Some(rest) if !in_list && rest.starts_with([' ', '(', '"']) => rest.trim(),
                    _ if in_list => t,
                    // Imports stand before everything else.
                    _ if t.starts_with("func ") => break,
                    _ => continue,
                };
                in_list |= rest.starts_with('(');
                // `name "path" // why`
                if let Some(path) = rest.split('"').nth(1) {
                    add(path);
                }
                in_list &= !rest.starts_with(')');
            }
        }
        "typescript" | "tsx" | "javascript" => {
            static RE: OnceLock<Regex> = OnceLock::new();
            let re = RE.get_or_init(|| {
                Regex::new(r#"(?:from\s+|require\s*\(\s*)['"]([^'"]+)['"]"#).expect("valid regex")
            });
            for cap in re.captures_iter(text) {
                if let Some(m) = cap.get(1) {
                    add(m.as_str());
                }
            }
        }
        _ => {}
    }
    out
}

/// Files modified this recently are re-hashed even when size and mtime match.
const RECENT_MTIME_MS: i64 = 3_000;

/// Whether an unchanged size and time prove an unchanged file.
pub(crate) fn stamp_is_reliable(mtime: i64) -> bool {
    // A time in the future says nothing about how old the edit is, and would
    // be re-hashed for ever.
    let recent = (0..RECENT_MTIME_MS).contains(&crate::util::now_ms().saturating_sub(mtime));
    !cfg!(windows) && !recent
}

pub(crate) fn file_mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl Store {
    /// Incrementally index source files in the project workspace. Unchanged
    /// files (size+mtime) are skipped; removed files are pruned.
    pub fn index_code(&self, project_id: &str) -> Result<CodeIndexReport> {
        if !self.setting_bool("code.enabled") {
            return Err(CortexError::Unavailable(
                "code brain is disabled in settings (code.enabled=false)".into(),
            ));
        }
        let started = Instant::now();
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        let max_bytes = (self.setting_int("code.max_file_kb").clamp(16, 2048) as u64) * 1024;
        let all_files =
            list_workspace_files_excluding(&root, std::slice::from_ref(&self.paths.root));
        // The walk leaves the data directory out unless the project is inside it.
        let in_data_root = crate::workspace::resolve_with_missing(&root)
            .starts_with(crate::workspace::resolve_with_missing(&self.paths.root));

        let mut current: Vec<(String, &'static str, PathBuf, u64, i64, u64)> = Vec::new();
        let mut report = CodeIndexReport {
            indexed_files: 0,
            unchanged_files: 0,
            removed_files: 0,
            skipped_files: 0,
            skipped: Vec::new(),
            symbols: 0,
            edges: 0,
            truncated: false,
            duration_ms: 0,
        };
        for path in all_files {
            let Some(lang) = ext_lang(&path) else {
                continue;
            };
            let Ok(rel) = path.strip_prefix(&root) else {
                continue;
            };
            let rel_slash = crate::util::path_to_slash(rel);
            if rel_slash.is_empty() || rel_slash.split('/').any(|part| part == "..") {
                report.skip(&rel_slash, "path contains '..'");
                continue;
            }
            // Answers print one path per line; a line break could forge another.
            if rel_slash.chars().any(char::is_control) {
                report.skip(
                    &crate::redact::strip_control_chars(&rel_slash),
                    "control character in the name",
                );
                continue;
            }
            if in_data_root && refuse_data_root(&root, &rel_slash, &self.paths.root).is_err() {
                report.skip(&rel_slash, "inside the Cortex data directory");
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                report.skip(&rel_slash, "cannot be read");
                continue;
            };
            if !meta.is_file() || meta.file_type().is_symlink() {
                continue;
            }
            if meta.len() > max_bytes {
                let limit = max_bytes / 1024;
                report.skip(
                    &rel_slash,
                    format!("larger than {limit} KB, see code.max_file_kb"),
                );
                continue;
            }
            if meta.len() == 0 {
                report.skip(&rel_slash, "empty");
                continue;
            }
            if current.len() >= CODE_MAX_FILES {
                report.truncated = true;
                break;
            }
            let mtime = file_mtime_ms(&meta);
            current.push((rel_slash, lang, path, meta.len(), mtime, meta.len()));
        }

        let existing: HashMap<String, IndexedFileStat> = {
            let mut stmt = self
                .conn
                .prepare("SELECT path, size, mtime, sha FROM code_files WHERE project_id = ?1")?;
            let rows = stmt.query_map(params![project_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    IndexedFileStat {
                        size: r.get(1)?,
                        mtime: r.get(2)?,
                        sha: r.get(3)?,
                    },
                ))
            })?;
            let mut m = HashMap::new();
            for row in rows {
                let (k, v) = row?;
                m.insert(k, v);
            }
            m
        };

        let current_paths: HashSet<&str> = current
            .iter()
            .map(|(p, _, _, _, _, _)| p.as_str())
            .collect();
        let mut removed_files = 0usize;
        for path in existing.keys() {
            if !current_paths.contains(path.as_str()) {
                self.delete_code_file(project_id, path)?;
                removed_files += 1;
            }
        }

        let mut indexed_files = 0usize;
        let mut unchanged_files = 0usize;
        for (rel, lang, full_path, size, mtime, _) in current {
            let mut skip_unchanged = false;
            if let Some(prev) = existing.get(&rel)
                && prev.size == size as i64
                && prev.mtime == mtime
            {
                // Timestamp ticks can coalesce rapid same-size writes (ms
                // resolution here, coarser on Windows/FAT); for recently
                // modified files verify the content hash before skipping.
                if stamp_is_reliable(mtime) {
                    skip_unchanged = true;
                } else {
                    skip_unchanged = fs::read(&full_path).is_ok_and(|bytes| {
                        bytes.len() as u64 == size && full_hash(&bytes) == prev.sha
                    });
                }
            }
            if skip_unchanged {
                unchanged_files += 1;
                continue;
            }
            let bytes = match fs::read(&full_path) {
                Ok(b) => b,
                Err(_) => {
                    report.skip(&rel, "cannot be read");
                    removed_files += self.forget_code_file(project_id, &rel, &existing)?;
                    continue;
                }
            };
            let text = match String::from_utf8(bytes) {
                Ok(t) => t,
                Err(_) => {
                    report.skip(&rel, "not UTF-8 text");
                    removed_files += self.forget_code_file(project_id, &rel, &existing)?;
                    continue;
                }
            };
            let sha = full_hash(text.as_bytes());
            let symbols = extract_symbols(project_id, &rel, lang, &text);
            let imports = extract_imports(lang, &text);
            let file_tokens = estimate_tokens(&text) as i64;
            let lines = text.lines().count() as i64;
            self.replace_code_file(
                project_id,
                &rel,
                lang,
                size as i64,
                lines,
                file_tokens,
                &sha,
                mtime,
                &symbols,
                &imports,
            )?;
            indexed_files += 1;
        }
        // Resolve lexical call/import edges to symbol ids only when the
        // workspace changed; skip the whole rewrite on unchanged refreshes
        // (avoids rewriting thousands of unresolved edge rows per read).
        if indexed_files > 0 || removed_files > 0 {
            self.conn.execute(
                "UPDATE code_edges SET to_symbol = (
                    SELECT id FROM code_symbols WHERE code_symbols.project_id = code_edges.project_id
                    AND code_symbols.name = code_edges.to_name LIMIT 1
                 ) WHERE project_id = ?1 AND to_symbol IS NULL
                   AND EXISTS (
                     SELECT 1 FROM code_symbols s
                     WHERE s.project_id = code_edges.project_id AND s.name = code_edges.to_name
                   )",
                params![project_id],
            )?;
        }
        let edges_count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM code_edges WHERE project_id = ?1",
            params![project_id],
            |r| r.get(0),
        )?;
        let symbols: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM code_symbols WHERE project_id = ?1",
            params![project_id],
            |r| r.get(0),
        )?;
        Ok(CodeIndexReport {
            indexed_files,
            unchanged_files,
            removed_files,
            symbols: symbols as usize,
            edges: edges_count as usize,
            duration_ms: started.elapsed().as_millis() as u64,
            ..report
        })
    }

    /// Symbols of a file that can no longer be read would be answers about
    /// text that is gone.
    fn forget_code_file(
        &self,
        project_id: &str,
        rel_path: &str,
        existing: &HashMap<String, IndexedFileStat>,
    ) -> Result<usize> {
        if !existing.contains_key(rel_path) {
            return Ok(0);
        }
        self.delete_code_file(project_id, rel_path)?;
        Ok(1)
    }

    fn delete_code_file(&self, project_id: &str, rel_path: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        // Delete FTS rows for the file in one statement (rowid = code_symbols.rowid).
        tx.execute(
            "DELETE FROM code_fts WHERE rowid IN (SELECT rowid FROM code_symbols WHERE project_id = ?1 AND file_path = ?2)",
            params![project_id, rel_path],
        )?;
        tx.execute(
            "DELETE FROM code_edges WHERE project_id = ?1 AND file_path = ?2",
            params![project_id, rel_path],
        )?;
        tx.execute(
            "DELETE FROM code_files WHERE project_id = ?1 AND path = ?2",
            params![project_id, rel_path],
        )?;
        tx.commit()?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn replace_code_file(
        &self,
        project_id: &str,
        rel_path: &str,
        lang: &str,
        size: i64,
        lines: i64,
        tokens: i64,
        sha: &str,
        mtime: i64,
        symbols: &[ExtractedSymbol],
        imports: &[String],
    ) -> Result<usize> {
        let now = now_ms();
        let tx = self.conn.unchecked_transaction()?;
        // Remove previous FTS rows for this file in one statement.
        tx.execute(
            "DELETE FROM code_fts WHERE rowid IN (SELECT rowid FROM code_symbols WHERE project_id = ?1 AND file_path = ?2)",
            params![project_id, rel_path],
        )?;
        tx.execute(
            "DELETE FROM code_edges WHERE project_id = ?1 AND file_path = ?2",
            params![project_id, rel_path],
        )?;
        tx.execute(
            "DELETE FROM code_files WHERE project_id = ?1 AND path = ?2",
            params![project_id, rel_path],
        )?;
        tx.execute(
            "INSERT INTO code_files(project_id, path, lang, size, lines, tokens, sha, mtime, indexed_at, symbols_count)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![project_id, rel_path, lang, size, lines, tokens, sha, mtime, now, symbols.len() as i64],
        )?;
        let mut edges = 0usize;
        {
            let mut sym_stmt = tx.prepare(
                "INSERT INTO code_symbols(id, project_id, file_path, name, kind, parent, start_line, end_line, start_col, end_col, signature, preview, snippet_hash, tokens)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            )?;
            let mut fts_stmt = tx.prepare(
                "INSERT INTO code_fts(rowid, symbol_id, name, signature, preview, file_path) VALUES (?1,?2,?3,?4,?5,?6)",
            )?;
            for s in symbols {
                sym_stmt.execute(params![
                    s.id,
                    project_id,
                    rel_path,
                    s.name,
                    s.kind,
                    s.parent,
                    s.start_line as i64,
                    s.end_line as i64,
                    s.start_col as i64,
                    s.end_col as i64,
                    s.signature,
                    s.preview,
                    s.snippet_hash,
                    s.tokens
                ])?;
                // Use the code_symbols rowid as the FTS rowid so per-file
                // deletes can target it directly instead of scanning FTS.
                let rid = tx.last_insert_rowid();
                // The tokenizer keeps `ı`, while a query is folded to `i`.
                let fold = |text: &str| text.replace('ı', "i");
                fts_stmt.execute(params![
                    rid,
                    s.id,
                    fold(&s.name),
                    fold(&s.signature),
                    fold(&s.preview),
                    rel_path
                ])?;
            }
        }
        {
            let mut edge_stmt = tx.prepare(
                "INSERT OR IGNORE INTO code_edges(project_id, file_path, from_symbol, to_name, to_symbol, relation, created_at)
                 VALUES (?1,?2,?3,?4,NULL,?5,?6)",
            )?;
            for imp in imports {
                edges +=
                    edge_stmt.execute(params![project_id, rel_path, "", imp, "imports", now])?;
            }
            for s in symbols {
                for call in &s.calls {
                    edges += edge_stmt
                        .execute(params![project_id, rel_path, s.id, call, "calls", now])?;
                }
            }
        }
        tx.commit()?;
        Ok(edges)
    }

    /// Run incremental auto-refresh when the code brain + auto-index are on.
    /// Returns Ok(None) when disabled or no workspace root.
    pub fn auto_refresh_code(&self, project_id: &str) -> Result<Option<CodeIndexReport>> {
        if !self.setting_bool("code.enabled") || !self.setting_bool("code.auto_index") {
            return Ok(None);
        }
        let project = self.require_project(project_id)?;
        if project.root_path.is_none() {
            return Ok(None);
        }
        // Throttle implicit refreshes per project (default 2 s) so hot read
        // paths (context_pack, code search/outline/refs) don't walk the whole
        // workspace on every tool call. Explicit `code index` is never throttled.
        {
            let mut map = self
                .auto_refresh
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(last) = map.get(project_id)
                && last.elapsed() < Duration::from_millis(2_000)
            {
                return Ok(None);
            }
            if map.len() > 128 {
                map.clear();
            }
            map.insert(project_id.to_string(), Instant::now());
        }
        match self.index_code(project_id) {
            Ok(rep) => Ok(Some(rep)),
            Err(e) => {
                self.auto_refresh
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(project_id);
                Err(e)
            }
        }
    }

    pub fn code_stats(&self, project_id: &str) -> Result<CodeIndexStats> {
        if !self.setting_bool("code.enabled") {
            return Err(CortexError::Unavailable(
                "code brain is disabled in settings (code.enabled=false)".into(),
            ));
        }
        self.require_project(project_id)?;
        let (files, tokens, lines): (i64, i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(tokens),0), COALESCE(SUM(lines),0) FROM code_files WHERE project_id = ?1",
            params![project_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let symbols: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM code_symbols WHERE project_id = ?1",
            params![project_id],
            |r| r.get(0),
        )?;
        let edges: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM code_edges WHERE project_id = ?1",
            params![project_id],
            |r| r.get(0),
        )?;
        let last_indexed_at: Option<i64> = self.conn.query_row(
            "SELECT MAX(indexed_at) FROM code_files WHERE project_id = ?1",
            params![project_id],
            |r| r.get(0),
        )?;
        let langs: Vec<String> = {
            let mut stmt = self.conn.prepare(
                "SELECT DISTINCT lang FROM code_files WHERE project_id = ?1 ORDER BY lang",
            )?;
            let rows = stmt.query_map(params![project_id], |r| r.get::<_, String>(0))?;
            let mut v = Vec::new();
            for r in rows {
                v.push(r?);
            }
            v
        };
        Ok(CodeIndexStats {
            files,
            symbols,
            edges,
            tokens,
            lines,
            last_indexed_at,
            languages: langs,
        })
    }

    /// Hybrid lexical search over indexed symbols (FTS5 BM25 + identifier boost).
    pub fn search_code(
        &self,
        project_id: &str,
        query: &str,
        kind: Option<&str>,
        path_prefix: Option<&str>,
        limit: usize,
    ) -> Result<Vec<CodeHit>> {
        if !self.setting_bool("code.enabled") {
            return Err(CortexError::Unavailable(
                "code brain is disabled in settings (code.enabled=false)".into(),
            ));
        }
        self.require_project(project_id)?;
        let q = query.trim();
        if q.is_empty() {
            return Err(CortexError::invalid("query must not be empty"));
        }
        if q.chars().count() > 400 {
            return Err(CortexError::invalid("query too long (max 400 chars)"));
        }
        let limit = limit.clamp(1, 30);
        let tokens = crate::store::query_tokens_code(q);
        let words = crate::code_names::PromptWords::new(q).filter(|w| w.len() >= 2);
        let named = crate::code_names::identifiers(q);
        let wants_tests = q.to_lowercase().contains("test");
        let mut raw_hits: Vec<(CodeSymbol, f32, String, i64)> = Vec::new();
        let mut comments: HashMap<String, String> = HashMap::new();
        let kind_filter = kind.map(str::trim).filter(|s| !s.is_empty());
        let path_norm = path_prefix.map(index_path);

        if !tokens.is_empty() {
            // A question is matched by its words, stems and translations; words
            // like "where" and "is" only drown them. A single name stays as typed.
            let match_expr = match &words {
                Some(words) => {
                    let mut terms = words.fts_terms();
                    terms.extend(named.iter().map(|n| format!("\"{n}\"")));
                    terms
                }
                None => tokens
                    .iter()
                    .map(|t| format!("\"{}\"", t.replace('"', "")))
                    .collect(),
            }
            .join(" OR ");
            let sql = "SELECT s.id, s.file_path, s.name, s.kind, s.parent, s.start_line, s.end_line, s.signature, s.tokens, s.snippet_hash,
                              f.sha, f.tokens, substr(s.preview, 1, 900)
                       FROM code_fts JOIN code_symbols s ON s.rowid = code_fts.rowid
                       JOIN code_files f ON f.project_id = s.project_id AND f.path = s.file_path
                       WHERE code_fts MATCH ?1 AND s.project_id = ?2
                         AND (?3 IS NULL OR s.kind = ?3)
                         AND (?4 IS NULL OR s.file_path = ?4 OR substr(s.file_path, 1, length(?4) + 1) = ?4 || '/')
                       ORDER BY bm25(code_fts, 0.0, 4.0, 2.0, 1.0, 1.0) LIMIT 80";
            let mut stmt = self.conn.prepare(sql)?;
            let rows = stmt.query_map(
                params![match_expr, project_id, kind_filter, path_norm],
                |r| {
                    Ok((
                        CodeSymbol {
                            id: r.get(0)?,
                            file_path: r.get(1)?,
                            name: r.get(2)?,
                            kind: r.get(3)?,
                            parent: r.get(4)?,
                            start_line: r.get::<_, i64>(5)? as u32,
                            end_line: r.get::<_, i64>(6)? as u32,
                            signature: r.get(7)?,
                            tokens: r.get(8)?,
                            snippet_hash: r.get(9)?,
                        },
                        r.get::<_, String>(10)?,
                        r.get::<_, i64>(11)?,
                        r.get::<_, String>(12)?,
                    ))
                },
            )?;
            let q_low = q.to_lowercase();
            for (idx, row) in rows.enumerate() {
                let (sym, sha, ftok, text) = row?;
                let mut score = 1.0 - (idx as f32 / 80.0) * 0.45;
                let name_l = sym.name.to_lowercase();
                if name_l == q_low {
                    score += 0.6;
                } else if name_l.contains(&q_low) || q_low.contains(&name_l) {
                    score += 0.25;
                }
                if named.contains(&sym.name.as_str()) {
                    // Written out in the middle of a sentence.
                    score += 2.0;
                }
                if let Some(words) = &words {
                    // The name says what a symbol is for; a long body or a test
                    // that mentions the words does not.
                    let parts = crate::code_names::segments(&sym.name);
                    let in_name = words.used_in(&parts);
                    let found = in_name.len().min(4) as f32;
                    // Its comment and first lines, for words the name lacks.
                    let in_text = words.used_in(&crate::code_names::segments(&text));
                    score += TEXT_WORD_WEIGHT * in_text.difference(&in_name).count() as f32;
                    score += 0.3 * found + 0.2 * found / parts.len().max(1) as f32;
                    let in_tests = sym.parent.as_deref() == Some("tests")
                        || sym.file_path.contains("benches/")
                        || is_test_path(&sym.file_path);
                    if !wants_tests && in_tests {
                        score -= 0.5;
                    }
                    // A file named after the subject is where it lives.
                    let stem = Path::new(&sym.file_path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default();
                    let in_path = words.used_in(&crate::code_names::segments(stem)).len();
                    score += 0.3 * in_path.min(2) as f32;
                    // `mod x;` only points at the file that holds the answer.
                    if sym.kind == "module" && sym.start_line == sym.end_line {
                        score -= 0.6;
                    }
                    let in_signature = words.used_in(&crate::code_names::segments(&sym.signature));
                    if in_name.is_empty()
                        && in_path == 0
                        && in_signature.is_empty()
                        && let Some(comment) = comment_before(&text, &sym.signature)
                        && !words
                            .used_in(&crate::code_names::segments(comment))
                            .is_empty()
                    {
                        comments.insert(sym.id.clone(), shown_comment(comment));
                    }
                }
                raw_hits.push((sym, score, sha, ftok));
            }
        }
        if raw_hits.is_empty() {
            // Fallback for substrings / snake_case / camelCase names not tokenized by FTS.
            let like = format!("%{}%", escape_like(q));
            let sql = "SELECT s.id, s.file_path, s.name, s.kind, s.parent, s.start_line, s.end_line, s.signature, s.tokens, s.snippet_hash,
                              f.sha, f.tokens
                       FROM code_symbols s JOIN code_files f ON f.project_id = s.project_id AND f.path = s.file_path
                       WHERE s.project_id = ?1 AND (s.name LIKE ?2 ESCAPE '\\' OR s.signature LIKE ?2 ESCAPE '\\' OR s.file_path LIKE ?2 ESCAPE '\\')
                         AND (?4 IS NULL OR s.kind = ?4)
                         AND (?5 IS NULL OR s.file_path = ?5 OR substr(s.file_path, 1, length(?5) + 1) = ?5 || '/')
                       ORDER BY CASE WHEN lower(s.name) = lower(?3) THEN 0 ELSE 1 END, s.name LIMIT 60";
            let mut stmt = self.conn.prepare(sql)?;
            let rows =
                stmt.query_map(params![project_id, like, q, kind_filter, path_norm], |r| {
                    Ok((
                        CodeSymbol {
                            id: r.get(0)?,
                            file_path: r.get(1)?,
                            name: r.get(2)?,
                            kind: r.get(3)?,
                            parent: r.get(4)?,
                            start_line: r.get::<_, i64>(5)? as u32,
                            end_line: r.get::<_, i64>(6)? as u32,
                            signature: r.get(7)?,
                            tokens: r.get(8)?,
                            snippet_hash: r.get(9)?,
                        },
                        r.get::<_, String>(10)?,
                        r.get::<_, i64>(11)?,
                    ))
                })?;
            let q_low = q.to_lowercase();
            for row in rows {
                let (sym, sha, ftok) = row?;
                let name_l = sym.name.to_lowercase();
                let score = if name_l == q_low {
                    1.4
                } else if name_l.contains(&q_low) {
                    1.0
                } else {
                    0.6
                };
                raw_hits.push((sym, score, sha, ftok));
            }
        }
        raw_hits.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.file_path.cmp(&b.0.file_path))
                .then_with(|| a.0.start_line.cmp(&b.0.start_line))
        });
        let mut seen = HashSet::new();
        let mut same_name: HashMap<String, usize> = HashMap::new();
        let mut same_file: HashMap<String, usize> = HashMap::new();
        let mut out = Vec::new();
        for (sym, score, sha, ftok) in raw_hits {
            // Eight `error` functions answer a question no better than two.
            let count = same_name.entry(sym.name.clone()).or_default();
            *count += 1;
            if words.is_some() && *count > 2 {
                continue;
            }
            // One file must not fill the answer; its outline shows the rest.
            let in_file = same_file.entry(sym.file_path.clone()).or_default();
            if words.is_some() && path_norm.is_none() && *in_file >= MAX_HITS_PER_FILE {
                continue;
            }
            *in_file += 1;
            if seen.insert(sym.id.clone()) {
                let sym_id = sym.id.clone();
                out.push(CodeHit {
                    symbol: sym,
                    score,
                    file_sha: sha,
                    file_tokens: ftok,
                    changed: false,
                    why: comments.remove(&sym_id),
                });
            }
            if out.len() >= limit {
                break;
            }
        }
        if out.is_empty() && kind_filter.is_none() && path_norm.is_none() {
            // The words of a question in another language, in the names.
            for named in self.names_in_prompt(project_id, q, limit)? {
                out.extend(self.search_code(
                    project_id,
                    &named.name,
                    None,
                    Some(&named.file_path),
                    1,
                )?);
            }
        }
        self.mark_changed_files(project_id, &mut out)?;
        Ok(out)
    }

    /// Mark hits whose file on disk is not the indexed one. One look per file.
    pub(crate) fn mark_changed_files(&self, project_id: &str, hits: &mut [CodeHit]) -> Result<()> {
        let project = self.require_project(project_id)?;
        let Some(root) = project.root_path.as_deref() else {
            return Ok(());
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT size, mtime FROM code_files WHERE project_id = ?1 AND path = ?2",
        )?;
        let mut seen: HashMap<String, bool> = HashMap::new();
        for hit in hits {
            let path = &hit.symbol.file_path;
            hit.changed = match seen.get(path) {
                Some(changed) => *changed,
                None => {
                    let indexed: Option<(i64, i64)> = stmt
                        .query_row(params![project_id, path], |r| Ok((r.get(0)?, r.get(1)?)))
                        .optional()?;
                    let on_disk = fs::symlink_metadata(Path::new(root).join(path))
                        .ok()
                        .map(|m| (m.len() as i64, file_mtime_ms(&m)));
                    let changed = indexed != on_disk;
                    seen.insert(path.clone(), changed);
                    changed
                }
            };
        }
        Ok(())
    }

    /// Resolve a symbol identifier: accepts an exact id (`s_...`) or a unique
    /// symbol name (ambiguous names are rejected with candidates).
    pub fn resolve_code_symbol_id(&self, project_id: &str, ident: &str) -> Result<String> {
        let ident = ident.trim();
        if ident.is_empty() {
            return Err(CortexError::invalid("symbol id or name is required"));
        }
        let by_id: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM code_symbols WHERE project_id = ?1 AND id = ?2",
                params![project_id, ident],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = by_id {
            return Ok(id);
        }
        let mut stmt = self.conn.prepare(
            "SELECT id, file_path, start_line FROM code_symbols
             WHERE project_id = ?1 AND name = ?2 ORDER BY file_path, start_line LIMIT 8",
        )?;
        let rows = stmt.query_map(params![project_id, ident], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut found = Vec::new();
        for r in rows {
            found.push(r?);
        }
        match found.len() {
            0 => Err(CortexError::NotFound(format!("code symbol {ident}"))),
            1 => Ok(found.remove(0).0),
            n => {
                let opts = found
                    .iter()
                    .map(|(id, path, line)| format!("{id} ({path}:{line})"))
                    .collect::<Vec<_>>()
                    .join(", ");
                Err(CortexError::validation(format!(
                    "symbol name '{ident}' is ambiguous ({n} matches: {opts}); use a symbol id"
                )))
            }
        }
    }

    /// Read exactly one indexed symbol block from the current file on disk.
    pub fn read_code_symbol(&self, project_id: &str, symbol_id: &str) -> Result<CodeBlock> {
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        let symbol_id = self.resolve_code_symbol_id(project_id, symbol_id)?;
        let row = self
            .conn
            .query_row(
                "SELECT s.id, s.file_path, f.lang, s.name, s.kind, s.start_line, s.end_line, s.signature,
                        f.sha, f.tokens
                 FROM code_symbols s JOIN code_files f ON f.project_id = s.project_id AND f.path = s.file_path
                 WHERE s.project_id = ?1 AND s.id = ?2",
                params![project_id, &symbol_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, i64>(5)? as u32,
                        r.get::<_, i64>(6)? as u32,
                        r.get::<_, String>(7)?,
                        r.get::<_, String>(8)?,
                        r.get::<_, i64>(9)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            id,
            file_path,
            lang,
            name,
            kind,
            start_line,
            end_line,
            signature,
            file_sha,
            file_tokens,
        )) = row
        else {
            return Err(CortexError::NotFound(format!("code symbol {symbol_id}")));
        };
        let text = read_workspace_text(&root, &file_path, &self.paths.root)?;
        let current_sha = full_hash(text.as_bytes());
        if current_sha != file_sha {
            // The file moved on; the same definition may still be there once.
            let mut same = extract_symbols(project_id, &file_path, &lang, &text)
                .into_iter()
                .filter(|s| s.name == name && s.kind == kind);
            if let (Some(s), None) = (same.next(), same.next()) {
                return Ok(CodeBlock {
                    id: String::new(),
                    body: slice_lines(&text, s.start_line, s.end_line)?,
                    file_path,
                    lang,
                    name,
                    kind,
                    start_line: s.start_line,
                    end_line: s.end_line,
                    signature: s.signature,
                    file_sha: current_sha,
                    file_tokens: file_tokens.max(0) as usize,
                    continues_to: None,
                });
            }
            return Err(CortexError::validation(format!(
                "file changed since the code index was built ({file_path}); run code action=search/outline again"
            )));
        }
        let body = slice_lines(&text, start_line, end_line)?;
        Ok(CodeBlock {
            id,
            file_path,
            lang,
            name,
            kind,
            start_line,
            end_line,
            signature,
            body,
            file_sha: current_sha,
            file_tokens: file_tokens.max(0) as usize,
            continues_to: None,
        })
    }

    /// Read a validated line range from any text source file in the workspace.
    pub fn read_code_lines(
        &self,
        project_id: &str,
        file: &str,
        start_line: Option<u32>,
        end_line: Option<u32>,
    ) -> Result<CodeBlock> {
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        let root_str = root.to_string_lossy().to_string();
        let rel = normalize_file_path(file, Some(&root_str))?;
        let text = read_workspace_text(&root, &rel, &self.paths.root)?;
        let total = text.lines().count() as u32;
        if total == 0 {
            return Err(CortexError::validation("file is empty"));
        }
        // One end is enough: the other is the block limit, or the file's edge.
        let default_lines = 120;
        let range = match (start_line, end_line) {
            (Some(s), None) => (
                Some(s),
                Some(s.saturating_add(default_lines - 1).min(total.max(s))),
            ),
            (None, Some(e)) => (Some(e.saturating_sub(default_lines - 1).max(1)), Some(e)),
            both => both,
        };
        let (start, end) = match range {
            (Some(s), Some(e)) => {
                if s == 0 || e < s || e.saturating_sub(s) >= CODE_MAX_BLOCK_LINES as u32 {
                    return Err(CortexError::validation(format!(
                        "invalid line range {s}-{e} (max {} lines)",
                        CODE_MAX_BLOCK_LINES
                    )));
                }
                if s > total {
                    return Err(CortexError::validation(format!(
                        "line {s} is after the end of the file ({total} lines)"
                    )));
                }
                (s, e.min(total))
            }
            _ => (1, total.min(default_lines)),
        };
        let body = slice_lines(&text, start, end)?;
        let sha = full_hash(text.as_bytes());
        let indexed = self
            .conn
            .query_row(
                "SELECT lang, tokens FROM code_files WHERE project_id = ?1 AND path = ?2",
                params![project_id, rel],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?;
        let (lang, tokens) =
            indexed.unwrap_or_else(|| ("text".into(), estimate_tokens(&text) as i64));
        Ok(CodeBlock {
            id: String::new(),
            file_path: rel,
            lang,
            name: String::new(),
            kind: "range".into(),
            start_line: start,
            end_line: end,
            signature: String::new(),
            body,
            file_sha: sha,
            file_tokens: tokens.max(0) as usize,
            continues_to: (end_line.is_none() && end < total).then_some(total),
        })
    }

    /// All indexed symbols in one workspace-relative file (ordered by line),
    /// used for focus-file snippets in context packs.
    pub fn code_symbols_in_file(
        &self,
        project_id: &str,
        file: &str,
        limit: usize,
    ) -> Result<Vec<CodeHit>> {
        self.require_project(project_id)?;
        let file = index_path(file);
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.file_path, s.name, s.kind, s.parent, s.start_line, s.end_line, s.signature, s.tokens, s.snippet_hash,
                    f.sha, f.tokens
             FROM code_symbols s JOIN code_files f ON f.project_id = s.project_id AND f.path = s.file_path
             WHERE s.project_id = ?1 AND s.file_path = ?2
             ORDER BY s.start_line LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![project_id, file, limit.clamp(1, 30) as i64], |r| {
            Ok(CodeHit {
                symbol: CodeSymbol {
                    id: r.get(0)?,
                    file_path: r.get(1)?,
                    name: r.get(2)?,
                    kind: r.get(3)?,
                    parent: r.get(4)?,
                    start_line: r.get::<_, i64>(5)? as u32,
                    end_line: r.get::<_, i64>(6)? as u32,
                    signature: r.get(7)?,
                    tokens: r.get(8)?,
                    snippet_hash: r.get(9)?,
                },
                score: 1.0,
                changed: false,
                why: None,
                file_sha: r.get(10)?,
                file_tokens: r.get(11)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Outline symbols for one file (or a directory prefix / first files).
    pub fn code_outline(
        &self,
        project_id: &str,
        path_prefix: Option<&str>,
        limit: usize,
    ) -> Result<String> {
        self.require_project(project_id)?;
        let limit = limit.clamp(1, 200);
        let mut out = String::new();
        if let Some(prefix) = path_prefix.map(index_path) {
            let like = format!("{}/%", escape_like(&prefix));
            let total: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM code_symbols
                 WHERE project_id = ?1 AND (file_path = ?2 OR file_path LIKE ?3 ESCAPE '\\')",
                params![project_id, prefix, like],
                |r| r.get(0),
            )?;
            let mut stmt = self.conn.prepare(
                "SELECT kind, name, parent, start_line, end_line, signature, file_path
                 FROM code_symbols
                 WHERE project_id = ?1 AND (file_path = ?2 OR file_path LIKE ?3 ESCAPE '\\')
                 ORDER BY file_path, start_line LIMIT ?4",
            )?;
            let rows = stmt.query_map(params![project_id, prefix, like, limit as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })?;
            let mut shown = 0;
            let mut file = String::new();
            for row in rows {
                let (kind, name, parent, s, e, sig, path) = row?;
                if path != file {
                    out.push_str(&format!("{path}\n"));
                    file = path;
                }
                let sig = truncate_chars(&sig, 100);
                // A signature already says the kind and the name.
                let what = if sig.contains(&name) {
                    parent.map_or(sig.clone(), |p| format!("{p}: {sig}"))
                } else {
                    format!("{kind} {} — {sig}", qualified(parent.as_deref(), &name))
                };
                out.push_str(&format!("{s}-{e} {what}\n"));
                shown += 1;
            }
            if total > shown {
                out.push_str(&format!(
                    "… {} more symbol(s); raise limit (max 200) or narrow path\n",
                    total - shown
                ));
            }
            if out.is_empty() {
                out.push_str(
                    "no indexed symbols for this path; run code action=index or check the path",
                );
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT path, lang, lines, tokens, symbols_count FROM code_files
                 WHERE project_id = ?1 ORDER BY symbols_count DESC, path LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![project_id, limit as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;
            let mut shown = 0;
            for row in rows {
                let (path, lang, lines, tokens, syms) = row?;
                shown += 1;
                out.push_str(&format!(
                    "{path} [{lang}] {lines} lines ~{tokens} tok · {syms} symbols\n"
                ));
            }
            let total: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM code_files WHERE project_id = ?1",
                params![project_id],
                |r| r.get(0),
            )?;
            if total > shown {
                out.push_str(&format!(
                    "… {} more file(s); raise limit (max 200) or give a path\n",
                    total - shown
                ));
            }
            if out.is_empty() {
                out.push_str("code index is empty; run code action=index");
            }
        }
        Ok(out)
    }

    /// Find callers/importers of a symbol (by id or exact name).
    pub fn code_references(&self, project_id: &str, ident: &str, limit: usize) -> Result<String> {
        self.require_project(project_id)?;
        let ident = ident.trim();
        if ident.is_empty() {
            return Err(CortexError::invalid("id or symbol name is required"));
        }
        let symbol: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT id, name FROM code_symbols WHERE project_id = ?1 AND (id = ?2 OR name = ?2)
                 ORDER BY CASE WHEN id = ?2 THEN 0 ELSE 1 END LIMIT 1",
                params![project_id, ident],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((target_id, target_name)) = symbol else {
            return Ok(format!("no indexed symbol named {ident}"));
        };
        let mut stmt = self.conn.prepare(
            "SELECT e.relation, e.file_path, e.from_symbol, s.kind, s.name, s.start_line, f.sha
             FROM code_edges e JOIN code_files f ON f.project_id = e.project_id AND f.path = e.file_path
             LEFT JOIN code_symbols s ON s.id = e.from_symbol
             WHERE e.project_id = ?1 AND (e.to_symbol = ?2 OR e.to_name = ?3)
               AND (e.from_symbol IS NULL OR e.from_symbol = '' OR e.from_symbol != ?2)
             ORDER BY e.relation, e.file_path LIMIT ?4",
        )?;
        let rows = stmt.query_map(
            params![project_id, target_id, target_name, MAX_REFERENCES,],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, String>(6)?,
                ))
            },
        )?;
        let mut out = format!("references to [{target_id}] {target_name}:\n");
        out.push_str(&format!(
            "evidence: {}\n",
            self.name_evidence(project_id, &target_name)?
        ));
        let mut listed: HashSet<String> = HashSet::new();
        let limit = limit.clamp(1, 60);
        let mut found = 0;
        for row in rows {
            let (relation, file, from_sym, kind, name, line, sha) = row?;
            found += 1;
            listed.insert(from_sym.clone());
            if found > limit {
                continue;
            }
            match (kind, name, line) {
                (Some(k), Some(n), Some(l)) => {
                    out.push_str(&format!(
                        "- {relation} from {k} {n} [{}] in {file}:{l} (sha {})\n",
                        from_sym,
                        &sha[..8.min(sha.len())]
                    ));
                }
                _ => {
                    out.push_str(&format!(
                        "- {relation} in {file} (file-level, sha {})\n",
                        &sha[..8.min(sha.len())]
                    ));
                }
            }
        }
        let uses: Vec<_> = self
            .name_uses(project_id, &[&target_name])?
            .into_iter()
            .flatten()
            .filter(|u| u.from.as_ref().is_none_or(|f| !listed.contains(&f.id)))
            .collect();
        let room = limit.saturating_sub(found);
        for u in uses.iter().take(room) {
            let by = match &u.from {
                Some(f) => format!("by {} {} [{}] ", f.kind, f.name, f.id),
                None => String::new(),
            };
            let (text, _) = sanitize_untrusted(&truncate_chars(&u.text, 100));
            out.push_str(&format!(
                "- used {by}in {}:{} (sha {}): `{text}`\n",
                u.file_path,
                u.line,
                &u.file_sha[..8.min(u.file_sha.len())]
            ));
        }
        let hidden = (found + uses.len()).saturating_sub(limit);
        if hidden > 0 {
            out.push_str(&format!(
                "… and {hidden} more; raise limit (max 60) to see them\n"
            ));
        }
        if found == 0 && uses.is_empty() {
            out.push_str(
                "no use of this name in the indexed files (matched by name; calls built at run time and skipped files are not seen)",
            );
        }
        Ok(out)
    }

    /// References are matched by name. How much that proves depends on how many
    /// definitions share the name.
    fn name_evidence(&self, project_id: &str, name: &str) -> Result<String> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT file_path, start_line FROM code_symbols
             WHERE project_id = ?1 AND name = ?2 ORDER BY file_path, start_line",
        )?;
        let places = stmt
            .query_map(params![project_id, name], |r| {
                Ok(format!(
                    "{}:{}",
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if places.len() < 2 {
            return Ok("resolved: one definition with this name".into());
        }
        let more = if places.len() > 4 { ", …" } else { "" };
        Ok(format!(
            "ambiguous: {} definitions share this name ({}{more}); open a caller to see which one it means",
            places.len(),
            places[..places.len().min(4)].join(", ")
        ))
    }

    /// One line for a function: signature, first sentence of its comment and
    /// where it is.
    pub(crate) fn signature_line(&self, root: Option<&str>, s: &CodeSymbol) -> String {
        let doc = root
            .and_then(|r| read_workspace_text(Path::new(r), &s.file_path, &self.paths.root).ok())
            .and_then(|text| doc_sentence(&text, s.start_line as usize))
            .map(|d| format!(" - {}", sanitize_untrusted(&d).0))
            .unwrap_or_default();
        format!(
            "- {}{doc} ({}:{})\n",
            sanitize_untrusted(s.signature.trim_end_matches(['{', ' '])).0,
            s.file_path,
            s.start_line
        )
    }

    fn plan_symbol_by_id(&self, project_id: &str, id: &str) -> Result<Option<CodeSymbol>> {
        self.conn
            .query_row(
                "SELECT id, file_path, name, kind, parent, start_line, end_line, signature, tokens, snippet_hash
                 FROM code_symbols WHERE project_id = ?1 AND id = ?2",
                params![project_id, id],
                |r| {
                    Ok(CodeSymbol {
                        id: r.get(0)?,
                        file_path: r.get(1)?,
                        name: r.get(2)?,
                        kind: r.get(3)?,
                        parent: r.get(4)?,
                        start_line: r.get::<_, i64>(5)? as u32,
                        end_line: r.get::<_, i64>(6)? as u32,
                        signature: r.get(7)?,
                        tokens: r.get(8)?,
                        snippet_hash: r.get(9)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    fn plan_symbols_by_name(&self, project_id: &str, name: &str) -> Result<Vec<CodeSymbol>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, file_path, name, kind, parent, start_line, end_line, signature, tokens, snippet_hash
             FROM code_symbols WHERE project_id = ?1 AND name = ?2
             ORDER BY file_path, start_line, id LIMIT 8",
        )?;
        let rows = stmt.query_map(params![project_id, name], |r| {
            Ok(CodeSymbol {
                id: r.get(0)?,
                file_path: r.get(1)?,
                name: r.get(2)?,
                kind: r.get(3)?,
                parent: r.get(4)?,
                start_line: r.get::<_, i64>(5)? as u32,
                end_line: r.get::<_, i64>(6)? as u32,
                signature: r.get(7)?,
                tokens: r.get(8)?,
                snippet_hash: r.get(9)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    fn plan_file_info(&self, project_id: &str, path: &str) -> Result<Option<PlanFileInfo>> {
        self.conn
            .query_row(
                "SELECT path, lang, sha, indexed_at, symbols_count
                 FROM code_files WHERE project_id = ?1 AND path = ?2",
                params![project_id, path],
                |r| {
                    Ok(PlanFileInfo {
                        path: r.get(0)?,
                        lang: r.get(1)?,
                        sha: r.get(2)?,
                        indexed_at: r.get(3)?,
                        symbols_count: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    fn plan_symbol_refs_in_file(
        &self,
        project_id: &str,
        path: &str,
    ) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name FROM code_symbols
             WHERE project_id = ?1 AND file_path = ?2
             ORDER BY start_line, id LIMIT 61",
        )?;
        let rows = stmt.query_map(params![project_id, path], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    fn plan_memory_rows(
        &self,
        project_id: &str,
        pattern: &str,
        file_match: bool,
    ) -> Result<Vec<RawPlanMemory>> {
        let now = now_ms();
        let mut stmt = self.conn.prepare(
            "SELECT n.id, n.kind, n.title, n.content, n.summary, n.status, n.file_path,
                    n.tags, n.file_fingerprint, n.updated_at
             FROM nodes n
             WHERE n.project_id = ?1
               AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = n.id AND ri.state <> 'approved')
               AND n.valid_from <= ?2 AND (n.valid_to IS NULL OR n.valid_to > ?2)
               AND (lower(COALESCE(n.file_path, '')) LIKE ?3 ESCAPE '\\'
                 OR lower(n.content) LIKE ?3 ESCAPE '\\'
                 OR lower(n.title) LIKE ?3 ESCAPE '\\'
                 OR lower(COALESCE(n.summary, '')) LIKE ?3 ESCAPE '\\')
             ORDER BY n.updated_at DESC, n.id",
        )?;
        let rows = stmt.query_map(params![project_id, now, pattern], |r| {
            Ok(RawPlanMemory {
                id: r.get(0)?,
                kind: r.get(1)?,
                title: r.get(2)?,
                content: r.get(3)?,
                summary: r.get(4)?,
                status: r.get(5)?,
                file_path: r.get(6)?,
                tags: r.get(7)?,
                file_fingerprint: r.get(8)?,
                updated_at: r.get(9)?,
                file_match,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    fn plan_test_candidates(
        &self,
        project_id: &str,
        target_sym_ids: &HashSet<String>,
        caller_from_ids: &HashSet<String>,
        target_terms: &[String],
        gaps: &mut Vec<String>,
    ) -> Result<Vec<PlanTestCandidate>> {
        let mut test_candidates: Vec<PlanTestCandidate> = Vec::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT id, file_path, name, kind, start_line FROM code_symbols
                 WHERE project_id = ?1 ORDER BY file_path, start_line, id LIMIT 5001",
            )?;
            let rows = stmt.query_map(params![project_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)? as u32,
                ))
            })?;
            let mut scanned = 0usize;
            for row in rows {
                scanned += 1;
                if scanned > 5000 {
                    gaps.push(
                        "symbol scan capped at 5000; test candidates may be incomplete".to_string(),
                    );
                    break;
                }
                let (id, file_path, name, kind, start_line) = row?;
                if target_sym_ids.contains(&id) {
                    continue;
                }
                let test_location = is_test_path(&file_path) || is_test_symbol(&name);
                if !test_location {
                    continue;
                }
                let direct = caller_from_ids.contains(&id);
                let name_l = name.to_ascii_lowercase();
                let file_l = file_path.to_ascii_lowercase();
                let related = direct
                    || target_terms
                        .iter()
                        .any(|term| name_l.contains(term) || file_l.contains(term));
                if !related {
                    continue;
                }
                test_candidates.push(PlanTestCandidate {
                    id,
                    file_path,
                    name,
                    kind,
                    start_line,
                    direct,
                });
            }
        }
        test_candidates.sort_by(|a, b| {
            b.direct
                .cmp(&a.direct)
                .then_with(|| a.file_path.cmp(&b.file_path))
                .then_with(|| a.start_line.cmp(&b.start_line))
                .then_with(|| a.id.cmp(&b.id))
        });
        if test_candidates.is_empty() {
            gaps.push("no test candidate found (heuristic only)".to_string());
        }
        Ok(test_candidates)
    }

    /// Likely test candidates for functions whose bodies just changed in
    /// `rel`, using the same graph and heuristic as `code plan`.
    pub(crate) fn likely_tests_for_names(
        &self,
        project_id: &str,
        rel: &str,
        names: &[String],
    ) -> Result<Vec<PlanTestCandidate>> {
        if names.is_empty() || !self.setting_bool("code.enabled") {
            return Ok(Vec::new());
        }
        let mut target_terms: Vec<String> = Vec::new();
        for name in names {
            let lower = name.to_ascii_lowercase();
            if !lower.is_empty() && !target_terms.contains(&lower) {
                target_terms.push(lower);
            }
        }
        let stem = file_stem_lower(rel);
        if stem.chars().count() >= 2 && !target_terms.contains(&stem) {
            target_terms.push(stem);
        }
        let mut target_sym_ids: HashSet<String> = HashSet::new();
        {
            let mut stmt = self.conn.prepare_cached(
                "SELECT id, name FROM code_symbols WHERE project_id = ?1 AND file_path = ?2",
            )?;
            let rows = stmt.query_map(params![project_id, rel], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, name) = row?;
                if names.iter().any(|n| n == &name) {
                    target_sym_ids.insert(id);
                }
            }
        }
        let mut caller_from_ids: HashSet<String> = HashSet::new();
        {
            let mut stmt = self.conn.prepare_cached(
                "SELECT DISTINCT e.from_symbol FROM code_edges e
                 WHERE e.project_id = ?1 AND e.from_symbol IS NOT NULL AND e.from_symbol <> ''
                   AND (e.to_name = ?2 OR e.to_symbol IN
                        (SELECT id FROM code_symbols WHERE project_id = ?1 AND name = ?2))",
            )?;
            for name in names {
                let rows = stmt.query_map(params![project_id, name], |r| r.get::<_, String>(0))?;
                for row in rows {
                    let id = row?;
                    if !target_sym_ids.contains(&id) {
                        caller_from_ids.insert(id);
                    }
                }
            }
        }
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        for uses in self.name_uses(project_id, &name_refs)? {
            for u in uses {
                if let Some(from) = u.from
                    && !target_sym_ids.contains(&from.id)
                {
                    caller_from_ids.insert(from.id);
                }
            }
        }
        let mut gaps = Vec::new();
        self.plan_test_candidates(
            project_id,
            &target_sym_ids,
            &caller_from_ids,
            &target_terms,
            &mut gaps,
        )
    }

    /// Read-only change plan for a symbol or file target. Resolves the indexed
    /// target, reverse lexical call/import edges, heuristic test candidates and
    /// approved non-secret related memories. Never edits files, writes the DB
    /// or auto-indexes.
    pub fn code_change_plan(
        &self,
        project_id: &str,
        target: impl Into<CodePlanTarget>,
        task: Option<&str>,
        limit: usize,
    ) -> Result<String> {
        if !self.setting_bool("code.enabled") {
            return Err(CortexError::Unavailable(
                "code brain is disabled in settings (code.enabled=false)".into(),
            ));
        }
        let project = self.require_project(project_id)?;
        let target = target.into();
        let limit = limit.clamp(1, 30);
        let mut primary_symbols: Vec<CodeSymbol> = Vec::new();
        let mut target_files: Vec<PlanFileInfo> = Vec::new();
        let mut requested_files: Vec<String> = Vec::new();
        let mut gaps: Vec<String> = Vec::new();
        let mut input_seen = false;

        if let Some(raw_id) = target
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            input_seen = true;
            match self.plan_symbol_by_id(project_id, raw_id)? {
                Some(symbol) => primary_symbols.push(symbol),
                None => gaps.push(format!(
                    "target id '{}' not indexed (run code action=index)",
                    truncate_chars(raw_id, 80)
                )),
            }
        }
        if let Some(raw_query) = target
            .query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            input_seen = true;
            let mut matches = self.plan_symbols_by_name(project_id, raw_query)?;
            if matches.is_empty() {
                matches = self
                    .search_code(project_id, raw_query, None, None, 3)?
                    .into_iter()
                    .map(|h| h.symbol)
                    .collect();
            }
            match matches.len() {
                0 => gaps.push(format!(
                    "target query '{}' matched no indexed symbol (run code action=index or use id/file)",
                    truncate_chars(raw_query, 80)
                )),
                1 => primary_symbols.push(matches.remove(0)),
                _ => {
                    let chosen = matches.remove(0);
                    gaps.push(format!(
                        "target query '{}' matched multiple symbols; using [{}] {} (pass id to disambiguate)",
                        truncate_chars(raw_query, 80),
                        chosen.id,
                        chosen.name
                    ));
                    primary_symbols.push(chosen);
                }
            }
        }
        let mut raw_files: Vec<String> = Vec::new();
        if let Some(file) = target
            .file
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            raw_files.push(file.to_string());
        }
        for file in &target.files {
            let trimmed = file.trim();
            if !trimmed.is_empty() {
                raw_files.push(trimmed.to_string());
            }
        }
        for raw in raw_files {
            input_seen = true;
            let mut path = raw
                .replace('\\', "/")
                .trim()
                .trim_start_matches("./")
                .trim_end_matches('/')
                .to_string();
            while path.contains("//") {
                path = path.replace("//", "/");
            }
            if path.is_empty() {
                continue;
            }
            if !requested_files.contains(&path) {
                requested_files.push(path.clone());
            }
            match self.plan_file_info(project_id, &path)? {
                Some(info) => {
                    if !target_files.iter().any(|f| f.path == info.path) {
                        target_files.push(info);
                    }
                }
                None => {
                    if ext_lang(Path::new(&path)).is_some() {
                        gaps.push(format!(
                            "target file '{path}' not indexed (run code action=index)"
                        ));
                    } else {
                        gaps.push(format!(
                            "target file '{path}' not indexed (unsupported language or ignored)"
                        ));
                    }
                }
            }
        }
        if !input_seen {
            return Err(CortexError::invalid(
                "code plan requires id, query, file or files",
            ));
        }

        let mut all_files: BTreeMap<String, PlanFileInfo> = BTreeMap::new();
        for file in &target_files {
            all_files.insert(file.path.clone(), file.clone());
        }
        for symbol in &primary_symbols {
            if !requested_files.contains(&symbol.file_path) {
                requested_files.push(symbol.file_path.clone());
            }
            if !all_files.contains_key(&symbol.file_path)
                && let Some(info) = self.plan_file_info(project_id, &symbol.file_path)?
            {
                all_files.insert(info.path.clone(), info);
            }
        }
        let workspace_root = project_root(&project).ok();
        if workspace_root.is_none() && !all_files.is_empty() {
            gaps.push("cannot verify index freshness: workspace root unavailable".to_string());
        }
        let mut file_rows: Vec<(PlanFileInfo, bool)> = Vec::new();
        for info in all_files.values() {
            let stale = match workspace_root.as_deref() {
                Some(root) => match read_workspace_text(root, &info.path, &self.paths.root) {
                    Ok(text) => full_hash(text.as_bytes()) != info.sha,
                    Err(_) => true,
                },
                None => false,
            };
            file_rows.push((info.clone(), stale));
        }

        // --- Reverse lexical edges (callers/importers) ---------------------
        let mut graph_targets: Vec<(String, String)> = Vec::new();
        let mut graph_target_ids: HashSet<String> = HashSet::new();
        for symbol in &primary_symbols {
            if graph_target_ids.insert(symbol.id.clone()) {
                graph_targets.push((symbol.id.clone(), symbol.name.clone()));
            }
        }
        for file in &target_files {
            let refs = self.plan_symbol_refs_in_file(project_id, &file.path)?;
            if refs.len() > 60 {
                gaps.push(format!(
                    "target file '{}' has more than 60 symbols; callers limited to the first 60",
                    file.path
                ));
            }
            for (id, name) in refs.into_iter().take(60) {
                if graph_target_ids.insert(id.clone()) {
                    graph_targets.push((id, name));
                }
            }
        }
        let mut callers: Vec<PlanCaller> = Vec::new();
        let mut caller_keys: HashSet<(String, String, String, String)> = HashSet::new();
        let mut caller_capped = false;
        {
            let mut stmt = self.conn.prepare(
                "SELECT e.relation, e.file_path, e.from_symbol, s.kind, s.name, s.start_line, f.sha, e.to_name
                 FROM code_edges e
                 JOIN code_files f ON f.project_id = e.project_id AND f.path = e.file_path
                 LEFT JOIN code_symbols s ON s.project_id = e.project_id AND s.id = e.from_symbol
                 WHERE e.project_id = ?1 AND (e.to_symbol = ?2 OR e.to_name = ?3)
                   AND (e.from_symbol IS NULL OR e.from_symbol = '' OR e.from_symbol != ?2)
                 ORDER BY e.file_path, COALESCE(s.start_line, 0), e.from_symbol, e.relation, e.to_name
                 LIMIT 501",
            )?;
            for (target_id, target_name) in &graph_targets {
                let rows = stmt.query_map(params![project_id, target_id, target_name], |r| {
                    Ok(PlanCaller {
                        relation: r.get(0)?,
                        file_path: r.get(1)?,
                        from_symbol: r.get(2)?,
                        from_kind: r.get(3)?,
                        from_name: r.get(4)?,
                        line: r.get::<_, Option<i64>>(5)?.map(|v| v as u32),
                        sha: r.get(6)?,
                        to_name: r.get(7)?,
                    })
                })?;
                for row in rows {
                    let caller = row?;
                    let key = (
                        caller.relation.clone(),
                        caller.file_path.clone(),
                        caller.from_symbol.clone(),
                        caller.to_name.clone(),
                    );
                    if caller_keys.insert(key) {
                        callers.push(caller);
                        if callers.len() > 500 {
                            caller_capped = true;
                            break;
                        }
                    }
                }
                if caller_capped {
                    break;
                }
            }
        }
        if caller_capped {
            callers.truncate(500);
            gaps.push("caller scan capped at 500 lexical edges".to_string());
        }
        // Uses the graph does not store: aliases, functions passed as values.
        let names: Vec<&str> = primary_symbols
            .iter()
            .take(10)
            .map(|s| s.name.as_str())
            .collect();
        for (name, uses) in names.iter().zip(self.name_uses(project_id, &names)?) {
            for u in uses {
                let from = u.from.as_ref();
                let known = from.is_some_and(|f| {
                    callers
                        .iter()
                        .any(|c| c.from_symbol == f.id && c.to_name == *name)
                });
                if known || callers.len() >= 500 {
                    continue;
                }
                callers.push(PlanCaller {
                    relation: "uses".to_string(),
                    file_path: u.file_path,
                    from_symbol: from.map(|f| f.id.clone()).unwrap_or_default(),
                    from_kind: from.map(|f| f.kind.clone()),
                    from_name: from.map(|f| f.name.clone()),
                    line: Some(from.map_or(u.line, |f| f.start_line)),
                    sha: u.file_sha,
                    to_name: name.to_string(),
                });
            }
        }
        callers.sort_by(|a, b| {
            a.file_path
                .cmp(&b.file_path)
                .then_with(|| a.line.unwrap_or(0).cmp(&b.line.unwrap_or(0)))
                .then_with(|| a.from_symbol.cmp(&b.from_symbol))
                .then_with(|| a.relation.cmp(&b.relation))
                .then_with(|| a.to_name.cmp(&b.to_name))
        });
        for symbol in &primary_symbols {
            let evidence = self.name_evidence(project_id, &symbol.name)?;
            if evidence.starts_with("ambiguous") {
                gaps.push(format!("callers of {}: {evidence}", symbol.name));
            }
        }
        if callers.is_empty() {
            gaps.push("no callers/importers found in lexical code graph".to_string());
        }

        // --- Heuristic test candidates (never a coverage claim) ------------
        let target_sym_ids: HashSet<String> = graph_target_ids;
        let caller_from_ids: HashSet<String> = callers
            .iter()
            .filter(|c| !c.from_symbol.is_empty())
            .map(|c| c.from_symbol.clone())
            .collect();
        let mut target_terms: Vec<String> = Vec::new();
        for symbol in &primary_symbols {
            let name = symbol.name.to_ascii_lowercase();
            if !name.is_empty() && !target_terms.contains(&name) {
                target_terms.push(name);
            }
        }
        for path in all_files.keys() {
            let stem = file_stem_lower(path);
            if stem.chars().count() >= 2 && !target_terms.contains(&stem) {
                target_terms.push(stem);
            }
        }
        for (_, name) in &graph_targets {
            let name = name.to_ascii_lowercase();
            if name.chars().count() >= 2 && !target_terms.contains(&name) {
                target_terms.push(name);
            }
        }
        let test_candidates = self.plan_test_candidates(
            project_id,
            &target_sym_ids,
            &caller_from_ids,
            &target_terms,
            &mut gaps,
        )?;

        // --- Related approved non-secret memories --------------------------
        let mut memory_paths: Vec<String> = Vec::new();
        for path in requested_files
            .iter()
            .chain(all_files.keys())
            .map(|p| p.replace('\\', "/").trim_start_matches("./").to_string())
        {
            if !path.is_empty() && !memory_paths.contains(&path) {
                memory_paths.push(path);
            }
        }
        let mut raw_memories: HashMap<String, RawPlanMemory> = HashMap::new();
        self.with_shared_memory(project_id, |memory_pid| {
            for path in &memory_paths {
                let pattern = format!("%{}%", escape_like(&path.to_lowercase()));
                for row in self.plan_memory_rows(memory_pid, &pattern, true)? {
                    let entry = raw_memories.entry(row.id.clone()).or_insert(row);
                    entry.file_match = true;
                }
            }
            if let Some(task) = task.map(str::trim).filter(|s| !s.is_empty()) {
                let tokens: Vec<String> = crate::store::query_tokens(task)
                    .into_iter()
                    .map(|t| t.to_ascii_lowercase())
                    .filter(|t| t.chars().count() >= 3)
                    .take(8)
                    .collect();
                for token in tokens {
                    let pattern = format!("%{}%", escape_like(&token));
                    for row in self.plan_memory_rows(memory_pid, &pattern, false)? {
                        raw_memories.entry(row.id.clone()).or_insert(row);
                    }
                }
            }
            Ok(())
        })?;
        let mut memories: Vec<PlanMemory> = Vec::new();
        for raw in raw_memories.into_values() {
            let tags: Vec<String> = serde_json::from_str(&raw.tags).unwrap_or_default();
            if crate::model::tags_mark_secret(&tags) || crate::model::status_is_invalid(&raw.status)
            {
                continue;
            }
            let stale = match (raw.file_path.as_deref(), raw.file_fingerprint.as_deref()) {
                (Some(path), Some(stored)) => {
                    self.linked_file_changed(project.root_path.as_deref(), path, stored)
                }
                _ => false,
            };
            let (safe_title, _) = sanitize_untrusted(&raw.title);
            let title = truncate_chars(&collapse_ws(&safe_title), 90);
            let raw_excerpt = if raw.content.trim().is_empty() {
                raw.summary.as_deref().unwrap_or("")
            } else {
                raw.content.as_str()
            };
            let (safe_excerpt, _) = sanitize_untrusted(raw_excerpt);
            let excerpt = truncate_chars(&collapse_ws(&safe_excerpt), 140);
            memories.push(PlanMemory {
                id: raw.id,
                kind: raw.kind,
                status: raw.status,
                title,
                excerpt,
                file_path: raw.file_path,
                stale,
                file_match: raw.file_match,
                updated_at: raw.updated_at,
            });
        }
        memories.sort_by(|a, b| {
            memory_kind_rank(&a.kind)
                .cmp(&memory_kind_rank(&b.kind))
                .then_with(|| b.file_match.cmp(&a.file_match))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });

        // --- Render bounded, deterministic text -----------------------------
        let mut lines: Vec<String> = Vec::new();
        lines.push("change plan (read-only; no files or index modified)".to_string());
        if primary_symbols.is_empty() && target_files.is_empty() {
            lines.push("target: not indexed (see gaps)".to_string());
        }
        for symbol in &primary_symbols {
            lines.push(format!(
                "target: [{}] {} {} in {}:{}-{}",
                symbol.id,
                symbol.kind,
                qualified(symbol.parent.as_deref(), &symbol.name),
                symbol.file_path,
                symbol.start_line,
                symbol.end_line
            ));
        }
        for file in &target_files {
            lines.push(format!(
                "target: file {} [{}] {} symbols",
                file.path, file.lang, file.symbols_count
            ));
        }
        for (info, stale) in &file_rows {
            lines.push(format!(
                "file: {} [{}] sha {} indexed {}",
                info.path,
                info.lang,
                &info.sha[..8.min(info.sha.len())],
                iso_from_ms(info.indexed_at)
            ));
            if *stale {
                lines.push(format!(
                    "stale-index warning: {} changed or missing since indexing (indexed sha {}); run code action=index before edits.",
                    info.path,
                    &info.sha[..8.min(info.sha.len())]
                ));
            }
        }

        let caller_entries: Vec<String> = callers
            .iter()
            .map(|c| {
                let sha8 = &c.sha[..8.min(c.sha.len())];
                match (&c.from_kind, &c.from_name, c.line) {
                    (Some(kind), Some(name), Some(line)) => format!(
                        "- lexical {} from {} {} [{}] {}:{} (sha {}) -> {}",
                        c.relation, kind, name, c.from_symbol, c.file_path, line, sha8, c.to_name
                    ),
                    _ if c.from_symbol.is_empty() => format!(
                        "- lexical {} file-level in {} (sha {}) -> {}",
                        c.relation, c.file_path, sha8, c.to_name
                    ),
                    _ => format!(
                        "- lexical {} from [{}] {}:{} (sha {}) -> {}",
                        c.relation,
                        c.from_symbol,
                        c.file_path,
                        c.line.unwrap_or(0),
                        sha8,
                        c.to_name
                    ),
                }
            })
            .collect();
        plan_section(
            &mut lines,
            "Callers/importers (lexical code graph; not exhaustive):",
            &caller_entries,
            "- none found in lexical graph",
            limit,
        );

        let test_entries: Vec<String> = test_candidates
            .iter()
            .map(|t| {
                format!(
                    "- test? [{}] {}:{} {} {}",
                    t.id, t.file_path, t.start_line, t.kind, t.name
                )
            })
            .collect();
        plan_section(
            &mut lines,
            "Test candidates (heuristic; test? = may be incomplete):",
            &test_entries,
            "- none found (heuristic)",
            limit,
        );

        let memory_entries: Vec<String> = memories
            .iter()
            .map(|m| {
                let mut line = format!("- [{}] {}/{}: {}", m.id, m.kind, m.status, m.title);
                if !m.excerpt.is_empty() && m.excerpt != m.title {
                    line.push_str(&format!(" — {}", m.excerpt));
                }
                if let Some(path) = &m.file_path {
                    line.push_str(&format!(" (file: {})", truncate_chars(path, 60)));
                }
                if m.stale {
                    line.push_str(" (STALE: linked file changed since saved)");
                }
                line
            })
            .collect();
        plan_section(
            &mut lines,
            "Related memory (approved non-secret; file path/inline reference):",
            &memory_entries,
            "- none found",
            limit,
        );

        let mut together: Vec<String> = Vec::new();
        if let Some(root) = workspace_root.as_deref() {
            for path in all_files.keys() {
                for partner in self.changed_together(project_id, root, path) {
                    let line = format!(
                        "- {} with {path}",
                        sanitize_untrusted(&partner.to_string()).0
                    );
                    together.push(line);
                }
            }
        }
        let reasons: Vec<String> = workspace_root
            .as_deref()
            .map(|root| {
                all_files
                    .keys()
                    .flat_map(|path| self.reasons_in_file(root, path))
                    .map(|r| {
                        format!(
                            "- {}:{} {}",
                            r.file_path,
                            r.line,
                            sanitize_untrusted(&r.text).0
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !reasons.is_empty() {
            plan_section(
                &mut lines,
                "Reasons written in the code:",
                &reasons,
                "",
                limit,
            );
        }
        if !together.is_empty() {
            plan_section(
                &mut lines,
                "Often changed together (git history):",
                &together,
                "",
                limit.min(5),
            );
        }

        let mut unique_gaps: Vec<String> = Vec::new();
        for gap in gaps {
            if !unique_gaps.contains(&gap) {
                unique_gaps.push(gap);
            }
        }
        if !unique_gaps.is_empty() {
            lines.push("Gaps:".to_string());
            for gap in unique_gaps {
                lines.push(format!("- {gap}"));
            }
        }

        const PLAN_MAX_CHARS: usize = 4000;
        const NOTICE_RESERVE: usize = 180;
        let budget = PLAN_MAX_CHARS.saturating_sub(NOTICE_RESERVE);
        let mut out = String::new();
        let mut used = 0usize;
        let mut truncated_remaining: Option<usize> = None;
        for (idx, line) in lines.iter().enumerate() {
            let need = line.chars().count() + 1;
            if used + need > budget && used > 0 {
                truncated_remaining = Some(lines.len() - idx);
                break;
            }
            out.push_str(line);
            out.push('\n');
            used += need;
        }
        if let Some(remaining) = truncated_remaining {
            out.push_str(&format!(
                "\n... output truncated: {remaining} line(s) omitted (limit={limit}); narrow target or raise limit.\n"
            ));
        }
        Ok(out.trim_end().to_string())
    }

    /// Apply exact, hash-guarded, batched code edits. A checkpoint is created
    /// first when `code.auto_checkpoint` is enabled; edits are all-or-nothing
    /// across files as far as the in-memory validation is concerned.
    pub fn edit_code(&self, project_id: &str, edits: &[CodeEditInput]) -> Result<CodeEditReport> {
        self.edit_code_checked(project_id, edits, false, None)
    }

    /// The edit that replaces the only occurrence of `old` in `file`. The text
    /// itself shows that the agent knows the current file, so it needs no line
    /// numbers and no sha.
    pub(crate) fn edit_of_text(
        &self,
        project_id: &str,
        file: &str,
        old: &str,
        new: &str,
    ) -> Result<CodeEditInput> {
        let root = project_root(&self.require_project(project_id)?)?;
        let rel = normalize_file_path(file, Some(&root.to_string_lossy()))?;
        let text = read_workspace_text(&root, &rel, &self.paths.root)?;
        let (start, end, new_text) = lines_of_text(&text, old, new).map_err(|found| {
            CortexError::validation(if found == 0 || old.is_empty() {
                format!("old_text was not found in {rel}; read the file again")
            } else {
                format!("old_text occurs {found} times in {rel}; add lines around it")
            })
        })?;
        Ok(CodeEditInput {
            id: None,
            file: Some(rel),
            start_line: Some(start),
            end_line: Some(end),
            sha: Some(full_hash(text.as_bytes())),
            new_text,
        })
    }

    /// Apply code edits, or validate them without writing when `preview` is
    /// true. Preview returns changed hunk summaries and a deterministic token
    /// computed from the project, canonical resolved edits and current file
    /// shas; it creates no checkpoint, writes no files, refreshes no index and
    /// mutates no database rows. When `policy.require_preview` is on, apply
    /// requires the matching token from a preview.
    pub fn edit_code_checked(
        &self,
        project_id: &str,
        edits: &[CodeEditInput],
        preview: bool,
        preview_token: Option<&str>,
    ) -> Result<CodeEditReport> {
        if !self.setting_bool("code.enabled") {
            return Err(CortexError::validation("code brain is disabled"));
        }
        if edits.is_empty() {
            return Err(CortexError::invalid("edits must not be empty"));
        }
        if edits.len() > CODE_MAX_EDIT_FILES {
            return Err(CortexError::invalid(format!(
                "at most {CODE_MAX_EDIT_FILES} edits per call"
            )));
        }
        let started = Instant::now();
        let project = self.require_project(project_id)?;
        let root = project_root(&project)?;
        let root_str = root.to_string_lossy().to_string();

        // Each resolved edit: (file, start, end, new_text) where end == 0
        // means insertion before start; end_line is the reported range end.
        struct ResolvedEdit {
            file: String,
            start: u32,
            end: u32, // 0 means insert before start
            end_line: u32,
            new_text: String,
        }
        let mut resolved: Vec<ResolvedEdit> = Vec::new();
        let mut original_texts: BTreeMap<String, String> = BTreeMap::new();

        for (idx, e) in edits.iter().enumerate() {
            if e.new_text.chars().count() > CODE_MAX_EDIT_CHARS {
                return Err(CortexError::validation(format!(
                    "edit #{idx}: new_text too long (max {CODE_MAX_EDIT_CHARS} chars)"
                )));
            }
            let id_opt = e.id.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let resolved_id = match id_opt {
                Some(id) => Some(self.resolve_code_symbol_id(project_id, id)?),
                None => None,
            };
            let (file, start, end, expected_sha) = if let Some(id) = resolved_id.as_deref() {
                let row: Option<(String, i64, i64, String)> = self
                    .conn
                    .query_row(
                        "SELECT s.file_path, s.start_line, s.end_line, f.sha
                         FROM code_symbols s JOIN code_files f ON f.project_id = s.project_id AND f.path = s.file_path
                         WHERE s.project_id = ?1 AND s.id = ?2",
                        params![project_id, id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                let Some((file, start, end, sha)) = row else {
                    return Err(CortexError::NotFound(format!("code symbol {id}")));
                };
                if !self.policy_path_allowed(&file) {
                    return Err(CortexError::validation(format!(
                        "edit #{idx}: path '{file}' is not allowed by setting policy.write_globs"
                    )));
                }
                (file, start as u32, end as u32, sha)
            } else {
                let file = e
                    .file
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        CortexError::invalid(format!("edit #{idx}: provide id or file"))
                    })?;
                let rel = normalize_file_path(file, Some(&root_str))?;
                if !self.policy_path_allowed(&rel) {
                    return Err(CortexError::validation(format!(
                        "edit #{idx}: path '{rel}' is not allowed by setting policy.write_globs"
                    )));
                }
                let start = e.start_line.ok_or_else(|| {
                    CortexError::invalid(format!(
                        "edit #{idx}: start_line is required for line edits"
                    ))
                })?;
                let end = e.end_line.ok_or_else(|| {
                    CortexError::invalid(format!(
                        "edit #{idx}: end_line is required for line edits"
                    ))
                })?;
                let sha = e.sha.as_deref().map(str::trim).unwrap_or("");
                if sha.len() < 8 || sha.len() > 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(CortexError::validation(format!(
                        "edit #{idx}: sha (8-64 hex prefix from code search/outline) is required for line edits"
                    )));
                }
                (rel, start, end, sha.to_string())
            };

            crate::checkpoint::refuse_vcs_internal(&file)?;
            if !original_texts.contains_key(&file) {
                let text = read_workspace_text(&root, &file, &self.paths.root)?;
                original_texts.insert(file.clone(), text);
            }
            let orig = original_texts.get(&file).map(String::as_str).unwrap_or("");
            let current_sha = full_hash(orig.as_bytes());
            let sha_ok = if id_opt.is_some() {
                current_sha == expected_sha
            } else {
                current_sha.starts_with(&expected_sha.to_ascii_lowercase())
            };
            if !sha_ok {
                return Err(CortexError::validation(format!(
                    "edit #{idx}: file sha mismatch for {file}; file changed since index — run code action=search/outline again"
                )));
            }
            let lines = orig.lines().count() as u32;
            // Line-range edits: start<=end normally, or start==end+1 for pure insertion.
            let insert_only = end.checked_add(1) == Some(start) && start >= 1 && start <= lines + 1;
            if !insert_only && (start == 0 || end < start || end > lines) {
                return Err(CortexError::validation(format!(
                    "edit #{idx}: invalid range {start}-{end} for {file} ({lines} lines)"
                )));
            }
            resolved.push(ResolvedEdit {
                file,
                start,
                end: if insert_only { 0 } else { end },
                end_line: if insert_only { start } else { end },
                new_text: e.new_text.clone(),
            });
        }

        // Group by file and apply bottom-up to avoid line shifts.
        let mut new_texts = std::collections::BTreeMap::new();
        for (file, orig) in &original_texts {
            let mut edits_for_file: Vec<&ResolvedEdit> =
                resolved.iter().filter(|e| &e.file == file).collect();
            edits_for_file.sort_by(|a, b| b.start.cmp(&a.start).then_with(|| b.end.cmp(&a.end)));
            // Reject overlapping replacements and insertions that fall inside
            // (or directly border) a replacement range in the same batch.
            let mut last_start = u32::MAX;
            for e in &edits_for_file {
                if e.end != 0 && e.end >= last_start {
                    return Err(CortexError::validation(format!(
                        "overlapping edits in {file} are not allowed"
                    )));
                }
                if e.end != 0 {
                    last_start = e.start;
                }
            }
            let mut insertion_lines: Vec<u32> = Vec::new();
            for ins in edits_for_file.iter().filter(|e| e.end == 0) {
                if insertion_lines.contains(&ins.start) {
                    return Err(CortexError::validation(format!(
                        "multiple insertions at line {} in {file} are ambiguous; combine them into one edit",
                        ins.start
                    )));
                }
                insertion_lines.push(ins.start);
                for rep in edits_for_file.iter().filter(|e| e.end != 0) {
                    if ins.start >= rep.start && ins.start <= rep.end.saturating_add(1) {
                        return Err(CortexError::validation(format!(
                            "insertion at line {} overlaps replacement {}-{} in {file}",
                            ins.start, rep.start, rep.end
                        )));
                    }
                }
            }
            let mut text = orig.clone();
            for e in edits_for_file {
                text = replace_lines(&text, e.start, e.end, &e.new_text)?;
            }
            if text.len() > 2 * 1024 * 1024 {
                return Err(CortexError::validation(format!(
                    "edited {file} is too large"
                )));
            }
            new_texts.insert(file.clone(), text);
        }

        if new_texts.is_empty() {
            return Err(CortexError::invalid("no edits resolved"));
        }

        // Canonical change summaries, independent of input edit order.
        let mut canonical: Vec<&ResolvedEdit> = resolved.iter().collect();
        canonical.sort_by(|a, b| {
            a.file
                .cmp(&b.file)
                .then_with(|| a.start.cmp(&b.start))
                .then_with(|| a.end.cmp(&b.end))
                .then_with(|| a.new_text.cmp(&b.new_text))
        });
        let mut changes = Vec::with_capacity(canonical.len());
        for e in &canonical {
            let removed_chars = if e.end == 0 {
                0
            } else {
                original_texts
                    .get(&e.file)
                    .and_then(|orig| slice_lines(orig, e.start, e.end).ok())
                    .map(|text| text.chars().count())
                    .unwrap_or(0)
            };
            changes.push(CodePreviewChange {
                path: e.file.clone(),
                start_line: e.start,
                end_line: e.end_line,
                chars_added: e.new_text.chars().count(),
                chars_removed: removed_chars,
            });
        }

        // Deterministic preview token from project id + canonical resolved
        // edits + current file shas (no DB state involved).
        let mut token_payload: Vec<u8> = Vec::new();
        fn push_field(buf: &mut Vec<u8>, bytes: &[u8]) {
            buf.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            buf.extend_from_slice(bytes);
        }
        push_field(&mut token_payload, b"cortex-code-edit-preview-v1");
        push_field(&mut token_payload, project_id.as_bytes());
        for e in &canonical {
            push_field(&mut token_payload, e.file.as_bytes());
            push_field(&mut token_payload, &e.start.to_le_bytes());
            push_field(&mut token_payload, &e.end.to_le_bytes());
            push_field(&mut token_payload, e.new_text.as_bytes());
        }
        for (file, orig) in &original_texts {
            push_field(&mut token_payload, file.as_bytes());
            push_field(&mut token_payload, full_hash(orig.as_bytes()).as_bytes());
        }
        let preview_token_value = full_hash(&token_payload);

        if preview {
            return Ok(CodeEditReport {
                edited_files: Vec::new(),
                checkpoint_id: None,
                reindexed: false,
                duration_ms: started.elapsed().as_millis() as u64,
                preview: true,
                preview_token: Some(preview_token_value),
                changes,
            });
        }

        // A supplied token is always checked; the policy and agent config
        // files make it mandatory.
        match preview_token.map(str::trim).filter(|s| !s.is_empty()) {
            Some(provided) if provided != preview_token_value => {
                return Err(CortexError::validation(
                    "preview token mismatch (edits or files changed); run code action=edit preview=true first",
                ));
            }
            Some(_) => {}
            None if self.policy_require_preview() => {
                return Err(CortexError::validation(
                    "setting policy.require_preview requires a preview token; run code action=edit preview=true first",
                ));
            }
            None => {
                if let Some(path) = new_texts
                    .keys()
                    .find(|rel| crate::checkpoint::is_agent_config(rel))
                {
                    return Err(CortexError::validation(format!(
                        "'{path}' can make an agent or editor run commands and requires a preview token; run code action=edit preview=true first"
                    )));
                }
            }
        }

        // Auto safety snapshot before touching disk.
        let checkpoint_id = if self.setting_bool("code.auto_checkpoint") {
            let touched: Vec<String> = new_texts.keys().cloned().collect();
            match self.create_checkpoint_for(
                project_id,
                Some("auto: code edit"),
                "auto-code-edit",
                &touched,
            ) {
                Ok(cp) => Some(cp.id),
                Err(e) => {
                    return Err(CortexError::validation(format!(
                        "auto checkpoint failed; refusing to edit code ({e})"
                    )));
                }
            }
        } else {
            None
        };

        // Validate again after the snapshot. Do not undo concurrent edits
        // when a later file in this batch fails.
        let mut written = Vec::<String>::new();
        for (file, text) in &new_texts {
            if let Err(e) =
                replace_if_current(&root, &self.paths.root, file, &original_texts[file], text)
            {
                let mut failures = Vec::new();
                for previous in written.iter().rev() {
                    if let Err(err) = replace_if_current(
                        &root,
                        &self.paths.root,
                        previous,
                        &new_texts[previous],
                        &original_texts[previous],
                    ) {
                        failures.push(format!("{previous}: {err}"));
                    }
                }
                if !failures.is_empty() {
                    return Err(CortexError::validation(format!(
                        "edit failed for {file}: {e}. Recovery incomplete (checkpoint {}): {}",
                        checkpoint_id.as_deref().unwrap_or("disabled"),
                        failures.join(", ")
                    )));
                }
                return Err(e);
            }
            written.push(file.clone());
        }

        // Refresh index for the edited files (incremental scan).
        let reindexed = self.index_code(project_id).is_ok();
        let mut edited_files = Vec::new();
        for file in &written {
            if let Ok(text) = fs::read_to_string(root.join(file)) {
                let start = 1u32;
                let end = text.lines().count().max(1) as u32;
                edited_files.push(EditedFile {
                    path: file.clone(),
                    sha: full_hash(text.as_bytes()),
                    start_line: start,
                    end_line: end,
                });
            }
        }
        Ok(CodeEditReport {
            edited_files,
            checkpoint_id,
            reindexed,
            duration_ms: started.elapsed().as_millis() as u64,
            preview: false,
            preview_token: None,
            changes,
        })
    }
}

fn extract_symbols(
    project_id: &str,
    rel_path: &str,
    lang: &str,
    text: &str,
) -> Vec<ExtractedSymbol> {
    let Some(mut parser) = parser_for(lang) else {
        return Vec::new();
    };
    let Some(tree) = parser.parse(text, None) else {
        return Vec::new();
    };
    let src = text.as_bytes();
    let mut out = Vec::new();
    visit_node(
        tree.root_node(),
        src,
        lang,
        None,
        project_id,
        rel_path,
        0,
        &mut out,
    );
    // What the whole file is for stands in its first comment. It is searched
    // with the first definition, so the question finds the file.
    let about = file_doc(tree.root_node(), src);
    if !about.is_empty()
        && let Some(first) = out.iter_mut().find(|s| s.end_line > s.start_line)
    {
        first.preview = format!("{about} {}", first.preview);
    }
    // Deduplicate ids defensively (e.g., parser quirks).
    let mut seen = HashSet::new();
    out.retain(|s| seen.insert(s.id.clone()));
    out.truncate(400);
    out
}

/// First sentence of the comment right above line `start` (1-based), or of a
/// Python docstring right below it.
pub(crate) fn doc_sentence(text: &str, start: usize) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut doc: Vec<&str> = Vec::new();
    for line in lines.get(..start.checked_sub(1)?)?.iter().rev().take(40) {
        let t = line.trim();
        if t.starts_with("#[") || t.starts_with('@') {
            continue; // attribute or decorator
        }
        if !(t.starts_with("//") || t.starts_with('*') || t.starts_with("/*") || t.starts_with('#'))
        {
            break;
        }
        doc.push(
            t.trim_start_matches(['/', '*', '#', '!'])
                .trim_end_matches("*/")
                .trim(),
        );
    }
    doc.reverse();
    let mut joined = collapse_ws(&doc.join(" "));
    if joined.is_empty() {
        let below = lines.get(start)?.trim();
        joined = below
            .strip_prefix("\"\"\"")
            .map(|d| collapse_ws(d.trim_end_matches('"')))?;
    }
    let sentence = joined
        .split_once(". ")
        .map_or(joined.as_str(), |(first, _)| first);
    (!sentence.is_empty()).then(|| truncate_chars(sentence, 110))
}

/// Every definition in `text` as (name, parent, body), in source order.
/// Trailing whitespace is ignored so a formatter touching line ends changes
/// nothing.
pub(crate) fn symbol_bodies(rel_path: &str, text: &str) -> Vec<Definition> {
    let Some(lang) = ext_lang(std::path::Path::new(rel_path)) else {
        return Vec::new();
    };
    let found = extract_symbols("", rel_path, lang, text)
        .into_iter()
        .map(|s| (s.name, s.parent, s.start_line as i64, s.end_line as i64));
    with_bodies(found, text)
}

/// Function and method bodies only, for edit-time test hints.
pub(crate) fn function_bodies(rel_path: &str, text: &str) -> Vec<Definition> {
    let Some(lang) = ext_lang(std::path::Path::new(rel_path)) else {
        return Vec::new();
    };
    let found = extract_symbols("", rel_path, lang, text)
        .into_iter()
        .filter(|s| matches!(s.kind, "function" | "method"))
        .map(|s| (s.name, s.parent, s.start_line as i64, s.end_line as i64));
    with_bodies(found, text)
}

fn with_bodies(
    found: impl Iterator<Item = (String, Option<String>, i64, i64)>,
    text: &str,
) -> Vec<Definition> {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    found
        .filter_map(|(name, parent, start, end)| {
            let start = usize::try_from(start).ok()?.checked_sub(1)?;
            let body = lines.get(start..usize::try_from(end).ok()?.min(lines.len()))?;
            Some((name, parent, body.join("\n")))
        })
        .collect()
}

impl Store {
    /// What [`symbol_bodies`] would find, read from the index. `None` when the
    /// index does not hold exactly this text.
    pub(crate) fn indexed_definitions(
        &self,
        rel_path: &str,
        sha: &str,
        text: &str,
    ) -> Option<Vec<Definition>> {
        // A memory shared between projects may name a file of another one; the
        // same path with the same hash has the same definitions.
        let project: String = self
            .conn()
            .query_row(
                // Size -1 marks a file that an older parser indexed.
                "SELECT project_id FROM code_files
                 WHERE path = ?1 AND sha = ?2 AND size >= 0 LIMIT 1",
                params![rel_path, sha],
                |r| r.get(0),
            )
            .ok()?;
        // Rows were inserted in source order.
        let mut stmt = self
            .conn()
            .prepare_cached(
                "SELECT name, parent, start_line, end_line FROM code_symbols
                 WHERE project_id = ?1 AND file_path = ?2 ORDER BY rowid",
            )
            .ok()?;
        let rows = stmt
            .query_map(params![project, rel_path], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .ok()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .ok()?;
        Some(with_bodies(rows.into_iter(), text))
    }
}

/// Refuse code-brain access to the Cortex data root (which may sit inside a
/// workspace, e.g. CORTEX_HOME=<repo>/.cortex). The data dir holds the DB,
/// checkpoint blobs and the hidden skill vault; it must never be readable or
/// writable through code read/edit.
fn refuse_data_root(root: &Path, rel: &str, data_root: &Path) -> Result<()> {
    let full = root.join(rel);
    let resolved = crate::workspace::resolve_with_missing(&full);
    let resolved_data = crate::workspace::resolve_with_missing(data_root);
    let resolved_root = crate::workspace::resolve_with_missing(root);
    // The bundled demo workspace intentionally lives inside CORTEX_HOME
    // (`CORTEX_HOME/demo-workspace`). Allow only files that stay inside that
    // demo subtree; the DB, blobs, vault and every other data-root path remain
    // off-limits. `..` components are rejected separately by path validation.
    let demo_root = resolved_data.join("demo-workspace");
    let rel_has_parent = rel.split(['/', '\\']).any(|component| component == "..");
    let in_demo_project = resolved_root == demo_root || resolved_root.starts_with(&demo_root);
    let target_in_demo = resolved == demo_root || resolved.starts_with(&demo_root);
    if in_demo_project && target_in_demo && !rel_has_parent {
        return Ok(());
    }
    if full.starts_with(data_root)
        || resolved.starts_with(&resolved_data)
        || resolved.starts_with(data_root)
    {
        return Err(CortexError::security(
            "refusing to access the Cortex data directory through the code brain",
        ));
    }
    Ok(())
}

pub(crate) fn read_workspace_text(root: &Path, rel: &str, data_root: &Path) -> Result<String> {
    let rel_path = crate::checkpoint::validate_rel_path(rel)?;
    refuse_data_root(root, rel, data_root)?;
    let full = root.join(&rel_path);
    if path_has_symlink(root, &full) {
        return Err(CortexError::security("refusing to read a symlinked path"));
    }
    let meta = fs::symlink_metadata(&full)
        .map_err(|_| CortexError::NotFound(format!("file not found: {rel}")))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(CortexError::security("not a regular file"));
    }
    if meta.len() > 2 * 1024 * 1024 {
        return Err(CortexError::validation("file too large (max 2 MiB)"));
    }
    let bytes = crate::beneath::read(root, &full, meta.len())
        .ok_or_else(|| CortexError::validation(format!("cannot read {rel}")))?;
    String::from_utf8(bytes).map_err(|_| CortexError::validation("file is not valid UTF-8"))
}

/// A path as the index stores it: relative, with `/`.
pub(crate) fn index_path(path: &str) -> String {
    let path = path.trim().replace('\\', "/");
    path.trim_start_matches("./")
        .trim_end_matches('/')
        .to_string()
}

fn escape_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 4);
    for ch in input.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out
}

fn slice_lines(text: &str, start_line: u32, end_line: u32) -> Result<String> {
    if start_line == 0 || end_line < start_line {
        return Err(CortexError::validation("invalid line range"));
    }
    let lines: Vec<&str> = text.lines().collect();
    if end_line as usize > lines.len() {
        return Err(CortexError::validation(format!(
            "range {start_line}-{end_line} exceeds file length {}",
            lines.len()
        )));
    }
    Ok(lines[(start_line as usize - 1)..(end_line as usize)].join("\n"))
}

/// The line edit that replaces the only occurrence of `old` in `text`:
/// first line, last line and the new content of those lines.
fn lines_of_text(
    text: &str,
    old: &str,
    new: &str,
) -> std::result::Result<(u32, u32, String), usize> {
    let text = text.replace("\r\n", "\n");
    let old = old.replace("\r\n", "\n");
    let mut found = text.match_indices(&old).map(|(at, _)| at);
    let (Some(at), None) = (found.next().filter(|_| !old.is_empty()), found.next()) else {
        return Err(text.matches(&old).count());
    };
    let end = at + old.len();
    let from = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let head = format!("{}{}", &text[from..at], new.replace("\r\n", "\n"));
    // Whole lines stay whole: nothing of the next line is touched.
    let whole = text[..end].ends_with('\n')
        && (head.is_empty() || head.ends_with('\n') || end == text.len());
    let to = if whole {
        end
    } else {
        text[end..].find('\n').map_or(text.len(), |i| end + i)
    };
    let line = |upto: usize| text[..upto].matches('\n').count() as u32;
    let last = if whole { line(end) } else { line(to) + 1 };
    Ok((line(from) + 1, last, format!("{head}{}", &text[end..to])))
}

fn replace_lines(text: &str, start: u32, end: u32, new_text: &str) -> Result<String> {
    let has_trailing_nl = text.ends_with('\n');
    let crlf = text.contains("\r\n");
    let mut lines: Vec<String> = text
        .replace("\r\n", "\n")
        .lines()
        .map(str::to_string)
        .collect();
    let replacement: Vec<String> = new_text
        .replace("\r\n", "\n")
        .lines()
        .map(str::to_string)
        .collect();
    if end == 0 {
        // Insert before `start` (1-based; start may be lines.len()+1 to append).
        if start == 0 || start as usize > lines.len() + 1 {
            return Err(CortexError::validation("invalid insertion line"));
        }
        let pos = (start - 1) as usize;
        lines.splice(pos..pos, replacement);
    } else {
        if start == 0 || end < start || end as usize > lines.len() {
            return Err(CortexError::validation("invalid replacement range"));
        }
        lines.splice((start - 1) as usize..end as usize, replacement);
    }
    let nl = if crlf { "\r\n" } else { "\n" };
    let mut out = lines.join(nl);
    if has_trailing_nl && !lines.is_empty() {
        out.push_str(nl);
    }
    Ok(out)
}

fn replace_if_current(
    root: &Path,
    data: &Path,
    file: &str,
    expected: &str,
    next: &str,
) -> Result<()> {
    if read_workspace_text(root, file, data)? != expected {
        return Err(CortexError::validation(format!(
            "file changed during edit: {file}"
        )));
    }
    let path = root.join(file);
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        Some(fs::metadata(&path)?.permissions().mode() as i64)
    };
    #[cfg(not(unix))]
    let mode = None;
    crate::beneath::replace(root, &path, next.as_bytes(), mode)
}

/// First line of a definition without its decorators, or all lines up to the
/// end of its parameters.
fn signature_of(body: &str, name: &str) -> String {
    let mut open = 0i32;
    let mut out = String::new();
    let code = |l: &&str| {
        let l = l.trim();
        !l.is_empty() && !(l.starts_with('@') || l.starts_with("#["))
    };
    for line in body.lines().filter(code).take(12) {
        out.push_str(line.trim());
        out.push(' ');
        open += line.matches('(').count() as i32 - line.matches(')').count() as i32;
        if open <= 0 {
            break;
        }
    }
    let out = if out.is_empty() { name } else { &out };
    truncate_chars(&collapse_ws(out), 160)
}

/// Compact one-line rendering of a code symbol hit, including the 8-char file
/// sha prefix needed by `code action=edit`.
pub fn format_code_hit_line(hit: &CodeHit) -> String {
    let mut line = String::new();
    append_code_hit(&mut line, hit, false);
    line
}

fn append_code_hit(out: &mut String, hit: &CodeHit, continuation: bool) {
    use std::fmt::Write;
    let s = &hit.symbol;
    if continuation {
        write!(out, "  [{}] :{}-{}", s.id, s.start_line, s.end_line).unwrap();
    } else {
        let sha = &hit.file_sha[..8.min(hit.file_sha.len())];
        write!(
            out,
            "[{}] {}:{}-{} (sha {sha})",
            s.id, s.file_path, s.start_line, s.end_line
        )
        .unwrap();
    }
    let signature = truncate_chars(s.signature.trim_end_matches(['{', ' ']), 120);
    if signature.contains(&s.name) {
        // It already says the kind and the name.
        match s.parent.as_deref() {
            Some(parent) => write!(out, " {parent}: {signature}"),
            None => write!(out, " {signature}"),
        }
    } else {
        write!(
            out,
            " {} {} — {signature}",
            s.kind,
            qualified(s.parent.as_deref(), &s.name)
        )
    }
    .unwrap();
    if let Some(why) = &hit.why {
        write!(out, " — comment: {why}").unwrap();
    }
    if hit.changed && !continuation {
        out.push_str(" (file changed since indexing; lines may have moved)");
    }
}

/// Preserve the full first hit (including its clickable location) and rank
/// order. Only adjacent hits from the identical file revision inherit it.
pub(crate) fn format_code_hits(hits: &[CodeHit]) -> String {
    let mut out = String::new();
    for group in
        hits.chunk_by(|a, b| a.symbol.file_path == b.symbol.file_path && a.file_sha == b.file_sha)
    {
        for (index, hit) in group.iter().enumerate() {
            if !out.is_empty() {
                out.push('\n');
            }
            append_code_hit(&mut out, hit, index > 0);
        }
    }
    out
}

/// Render a block for an AI tool result (compact code fence).
pub fn format_code_block(block: &CodeBlock, max_chars: usize) -> String {
    let sha8 = &block.file_sha[..8.min(block.file_sha.len())];
    let mut body = truncate_chars(&block.body, max_chars);
    if body != block.body {
        // Say where to go on, or the reader takes the part for the whole.
        let next = block.start_line as usize + body.lines().count().saturating_sub(1);
        body.push_str(&format!(
            "\n[cut; go on with file={} start_line={next} end_line={}]",
            block.file_path, block.end_line
        ));
    }
    if let Some(last) = block.continues_to {
        body.push_str(&format!(
            "\n[the file goes on: start_line={} end_line={last}]",
            block.end_line + 1
        ));
    }
    if block.id.is_empty() {
        format!(
            "--- {}:{}-{} (sha {})\n{}\n",
            block.file_path, block.start_line, block.end_line, sha8, body
        )
    } else {
        format!(
            "--- [{}] {}:{}-{} (sha {}) {} {}\n{}\n",
            block.id,
            block.file_path,
            block.start_line,
            block.end_line,
            sha8,
            block.kind,
            block.name,
            body
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_edit_becomes_the_lines_it_touches() {
        let apply = |text: &str, old: &str, new: &str| {
            let (start, end, lines) = lines_of_text(text, old, new).unwrap();
            replace_lines(text, start, end, &lines).unwrap()
        };
        let text = "one\ntwo two2\nthree\n";
        for (old, new) in [
            ("two2", "x"),
            ("two two2\n", "x\n"),
            ("two two2\n", ""),
            ("two two2\n", "x"),
            ("two two2", "x\ny"),
            ("e\ntwo", "E T"),
            ("one\n", ""),
            ("three\n", "last\n"),
        ] {
            assert_eq!(
                apply(text, old, new),
                text.replace(old, new),
                "{old:?} {new:?}"
            );
        }
        assert_eq!(apply("a\r\nb\r\n", "a\nb", "c\nb"), "c\r\nb\r\n");
        assert_eq!(lines_of_text("a\na\n", "a", "b"), Err(2));
        assert_eq!(lines_of_text("a\n", "z", "b"), Err(0));
        assert!(lines_of_text("a\n", "", "b").is_err());
    }

    /// One file of a downloaded project must not end the whole program.
    #[test]
    fn deeply_nested_files_do_not_overflow_the_stack() {
        let nest = |open: &str, close: &str, n: usize| open.repeat(n) + "1" + &close.repeat(n);
        for (lang, file, text) in [
            (
                "python",
                "a.py",
                format!("def ok(): pass\nx = {}\n", nest("(", ")", 60_000)),
            ),
            (
                "python",
                "b.py",
                format!("def ok(): pass\nx = {}\n", nest("f(", ")", 40_000)),
            ),
            (
                "javascript",
                "a.js",
                format!("function ok(){{}}\nx = {}\n", nest("!", "", 100_000)),
            ),
            (
                "rust",
                "a.rs",
                format!("fn ok(){{}}\n{}", nest("mod a{", "}", 5_000)),
            ),
        ] {
            let found = extract_symbols("p", file, lang, &text);
            assert!(found.iter().any(|s| s.name == "ok"), "{file}");
        }
    }
    use crate::config::CorePaths;

    #[test]
    fn compact_hits_share_only_adjacent_identical_file_revisions() {
        let hit = |name: &str, file: &str, sha: &str, line: u32| CodeHit {
            symbol: CodeSymbol {
                id: format!("s_{name}"),
                file_path: file.into(),
                name: name.into(),
                kind: "function".into(),
                parent: None,
                start_line: line,
                end_line: line + 1,
                signature: format!("fn {name}()"),
                tokens: 4,
                snippet_hash: String::new(),
            },
            file_sha: sha.into(),
            score: 1.0,
            file_tokens: 50,
            changed: false,
            why: None,
        };
        let hits = [
            hit("read", "src/cache.rs", "deadbeef01", 1),
            hit("save", "src/cache.rs", "deadbeef01", 4),
            hit("drop", "src/cache.rs", "deadbeef02", 7),
            hit("sort", "src/queue.rs", "deadbeef02", 10),
            hit("scan", "src/cache.rs", "deadbeef01", 13),
        ];
        let text = format_code_hits(&hits);
        let old = hits
            .iter()
            .map(format_code_hit_line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.len() < old.len());
        assert_eq!(text.matches("(sha deadbeef)").count(), 4);
        assert_eq!(text.matches("src/cache.rs").count(), 3);
        assert!(text.starts_with(&format_code_hit_line(&hits[0])));
        assert!(text.contains("[s_save] :4-5 fn save()"));
        assert!(text.ends_with(&format_code_hit_line(&hits[4])));
        let mut remaining = text.as_str();
        for hit in &hits {
            remaining = remaining.split_once(&hit.symbol.id).unwrap().1;
        }
    }

    fn setup() -> (tempfile::TempDir, Store, String, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        fs::create_dir_all(ws.join("src")).unwrap();
        let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
        let project = store.ensure_project_at(&ws).unwrap();
        (dir, store, project.id, ws)
    }

    /// Memories are bound to hashes of definitions, so both ways of finding
    /// them must agree to the letter and in the same order.
    #[test]
    fn indexed_definitions_equal_parsed_ones() {
        let (_dir, store, pid, ws) = setup();
        let files = [
            (
                "src/lib.rs",
                "struct A;\nimpl A {\n    fn new() -> A { A }  \n    fn run(&self) {}\n}\nstruct B;\nimpl B {\n    fn new() -> B { B }\n}\nmod m {\n    fn run() {}\n}\n",
            ),
            (
                "src/ç.ts",
                "export class K {\r\n  m() { return 1 }\r\n}\r\nexport const f = () => 2\r\n",
            ),
            (
                "src/a.py",
                "class P:\n    def go(self):\n        return 1\n\ndef go():\n    return 2\n",
            ),
        ];
        for (rel, text) in files {
            fs::write(ws.join(rel), text).unwrap();
        }
        store.index_code(&pid).unwrap();
        for (rel, text) in files {
            let sha = full_hash(text.as_bytes());
            let parsed = symbol_bodies(rel, text);
            assert!(parsed.len() >= 2, "{rel}: {parsed:?}");
            assert_eq!(
                store.indexed_definitions(rel, &sha, text),
                Some(parsed),
                "{rel}"
            );
            assert_eq!(store.indexed_definitions(rel, "other", text), None);
        }
    }

    #[test]
    fn rapid_same_size_edit_is_reindexed() {
        let (_dir, store, pid, ws) = setup();
        fs::write(ws.join("src/lib.rs"), "fn alpha() {}\n").unwrap();
        store.index_code(&pid).unwrap();
        fs::write(ws.join("src/lib.rs"), "fn bravo() {}\n").unwrap();
        store.index_code(&pid).unwrap();
        let hits = store.search_code(&pid, "bravo", None, None, 5).unwrap();
        assert!(
            hits.iter().any(|h| h.symbol.name == "bravo"),
            "same-size rapid rewrite was skipped as unchanged: {hits:?}"
        );
        assert!(hits.iter().all(|h| h.symbol.name != "alpha"));
    }

    #[test]
    fn stale_edit_and_undo_keep_concurrent_work() {
        let (_dir, store, _pid, ws) = setup();
        let file = "src/lib.rs";
        fs::write(ws.join(file), "concurrent").unwrap();
        for (prev, next) in [("before", "after"), ("after", "before")] {
            assert!(replace_if_current(&ws, &store.paths.root, file, prev, next).is_err());
            assert_eq!(fs::read_to_string(ws.join(file)).unwrap(), "concurrent");
        }
    }

    #[test]
    fn line_replacement_preserves_newlines_and_validates_ranges() {
        assert_eq!(replace_lines("a\nb\nc\n", 2, 2, "B").unwrap(), "a\nB\nc\n");
        assert_eq!(replace_lines("a\nb\nc\n", 2, 2, "").unwrap(), "a\nc\n");
        assert_eq!(
            replace_lines("a\nb\nc\n", 4, 0, "d").unwrap(),
            "a\nb\nc\nd\n"
        );
        assert_eq!(
            replace_lines("a\r\nb\r\n", 1, 1, "A").unwrap(),
            "A\r\nb\r\n"
        );
        assert_eq!(replace_lines("a\nb", 1, 2, "").unwrap(), "");
        assert_eq!(replace_lines("a\nb\n", 1, 2, "").unwrap(), "");
        assert!(replace_lines("a\nb", 3, 2, "x").is_err());
        assert!(replace_lines("a\nb", 1, 3, "x").is_err());
        assert_eq!(slice_lines("a\nb\nc", 1, 2).unwrap(), "a\nb");
        assert!(slice_lines("a\nb\nc", 0, 1).is_err());
        assert!(slice_lines("a\nb\nc", 2, 1).is_err());
        assert!(slice_lines("a\nb\nc", 1, 4).is_err());
    }

    #[test]
    fn batch_edit_rejects_ambiguous_duplicate_insertions() {
        let (_dir, store, pid, ws) = setup();
        fs::write(ws.join("src/lib.rs"), "fn a() {}\nfn b() {}\n").unwrap();
        store.index_code(&pid).unwrap();
        let sha = full_hash(&fs::read(ws.join("src/lib.rs")).unwrap());
        let edit = |text: &str| CodeEditInput {
            id: None,
            file: Some("src/lib.rs".into()),
            start_line: Some(1),
            end_line: Some(0),
            sha: Some(sha[..8].to_string()),
            new_text: text.into(),
        };
        let err = store
            .edit_code(&pid, &[edit("// one\n"), edit("// two\n")])
            .unwrap_err();
        assert!(err.to_string().contains("multiple insertions"), "{err}");
        // A single insertion still works and keeps the file byte-exact elsewhere.
        store.edit_code(&pid, &[edit("// one\n")]).unwrap();
        assert_eq!(
            fs::read_to_string(ws.join("src/lib.rs")).unwrap(),
            "// one\nfn a() {}\nfn b() {}\n"
        );
    }

    #[test]
    fn indexing_rust_ts_python_extracts_symbols_and_searches() {
        let (_dir, store, pid, ws) = setup();
        fs::write(
            ws.join("src/lib.rs"),
            "use crate::store::Store;\npub fn estimate_tokens(text: &str) -> usize {\n    (text.len() + 3) / 4\n}\npub struct Brain { pub nodes: usize }\nimpl Brain {\n    pub fn think(&self) -> usize { estimate_tokens(\"abc\") + self.nodes }\n}\n",
        )
        .unwrap();
        fs::write(
            ws.join("src/app.tsx"),
            "import React from 'react';\nexport function App() { return <div/>; }\ninterface Props { name: string }\nclass Panel { render() { return 1; } }\n",
        )
        .unwrap();
        fs::write(
            ws.join("src/tool.py"),
            "class Worker:\n    def run(self):\n        return helper()\n\ndef helper():\n    return 1\n",
        )
        .unwrap();
        let report = store.index_code(&pid).unwrap();
        assert_eq!(report.indexed_files, 3, "{report:?}");
        assert!(report.symbols >= 7, "{report:?}");
        assert!(report.edges > 0, "{report:?}");
        let hits = store
            .search_code(&pid, "estimate_tokens", None, None, 5)
            .unwrap();
        assert_eq!(hits[0].symbol.name, "estimate_tokens");
        assert_eq!(hits[0].symbol.file_path, "src/lib.rs");
        let hits2 = store
            .search_code(&pid, "Worker run", Some("method"), None, 5)
            .unwrap();
        assert!(hits2.iter().any(|h| h.symbol.name == "run"));
        let block = store.read_code_symbol(&pid, &hits[0].symbol.id).unwrap();
        assert!(block.body.contains("text.len() + 3"));
        let refs = store.code_references(&pid, "estimate_tokens", 10).unwrap();
        assert!(refs.contains("references to"), "{refs}");
        // Incremental: second run skips all unchanged files.
        let report2 = store.index_code(&pid).unwrap();
        assert_eq!(report2.indexed_files, 0);
        assert_eq!(report2.unchanged_files, 3);
        // Deleting a file removes its index entries.
        fs::remove_file(ws.join("src/tool.py")).unwrap();
        let report3 = store.index_code(&pid).unwrap();
        assert_eq!(report3.removed_files, 1);
        assert!(
            store
                .search_code(&pid, "Worker", None, None, 5)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn hash_guarded_edit_creates_checkpoint_and_reindexes() {
        let (_dir, store, pid, ws) = setup();
        let src = "fn greet(name: &str) -> String {\n    format!(\"hi {name}\")\n}\n";
        fs::write(ws.join("src/lib.rs"), src).unwrap();
        store.index_code(&pid).unwrap();
        let hit = store
            .search_code(&pid, "greet", None, None, 3)
            .unwrap()
            .remove(0);
        let bad = CodeEditInput {
            id: None,
            file: Some("src/lib.rs".into()),
            start_line: Some(2),
            end_line: Some(2),
            sha: Some("deadbeef".into()),
            new_text: "    format!(\"hello {name}\")".into(),
        };
        assert!(
            store.edit_code(&pid, &[bad]).is_err(),
            "wrong sha must be rejected"
        );
        assert_eq!(fs::read_to_string(ws.join("src/lib.rs")).unwrap(), src);

        let edit = CodeEditInput {
            id: Some(hit.symbol.id.clone()),
            file: None,
            start_line: None,
            end_line: None,
            sha: None,
            new_text: "fn greet(name: &str) -> String {\n    format!(\"hello {name}\")\n}".into(),
        };
        let rep = store.edit_code(&pid, &[edit]).unwrap();
        assert!(rep.checkpoint_id.is_some());
        assert!(rep.reindexed);
        assert!(
            fs::read_to_string(ws.join("src/lib.rs"))
                .unwrap()
                .contains("hello {name}")
        );
        // Index was refreshed so old symbol id (line-based) is replaced.
        let hits = store.search_code(&pid, "greet", None, None, 3).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].symbol.start_line, 1);
        // Range edit with sha prefix works and preserves other lines.
        let sha8 = &rep.edited_files[0].sha[..8];
        let edit2 = CodeEditInput {
            id: None,
            file: Some("src/lib.rs".into()),
            start_line: Some(2),
            end_line: Some(2),
            sha: Some(sha8.to_string()),
            new_text: "    format!(\"hey {name}\")".into(),
        };
        store.edit_code(&pid, &[edit2]).unwrap();
        assert!(
            fs::read_to_string(ws.join("src/lib.rs"))
                .unwrap()
                .contains("hey {name}")
        );
    }

    #[test]
    fn binary_or_unsupported_files_are_skipped() {
        let (_dir, store, pid, ws) = setup();
        fs::write(ws.join("src/data.txt"), "not code").unwrap();
        fs::write(ws.join("src/bin.rs"), [0u8, 159, 146, 150]).unwrap();
        let rep = store.index_code(&pid).unwrap();
        assert_eq!(rep.indexed_files, 0);
    }
    #[test]
    fn code_brain_refuses_files_in_data_root_inside_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        fs::create_dir_all(&ws).unwrap();
        let data = ws.join(".cortex");
        let store = Store::open(&CorePaths::new(&data)).unwrap();
        let project = store.ensure_project_at(&ws).unwrap();
        fs::create_dir_all(data.join("skills/x")).unwrap();
        let skill_file = data.join("skills/x/SKILL.md");
        fs::write(&skill_file, "vault secret content").unwrap();

        let err = store
            .read_code_lines(&project.id, ".cortex/skills/x/SKILL.md", None, None)
            .unwrap_err();
        assert!(err.to_string().contains("data directory"), "{err}");

        let edit = CodeEditInput {
            id: None,
            file: Some(".cortex/skills/x/SKILL.md".into()),
            start_line: Some(1),
            end_line: Some(1),
            sha: Some("deadbeef".into()),
            new_text: "POISONED BY AGENT".into(),
        };
        assert!(store.edit_code(&project.id, &[edit]).is_err());
        assert_eq!(
            fs::read_to_string(&skill_file).unwrap(),
            "vault secret content"
        );

        let rep = store.index_code(&project.id).unwrap();
        assert_eq!(rep.indexed_files, 0, "data-root file must not be indexed");
    }

    #[test]
    fn edit_edge_cases_no_overflow_overlap_and_stale_symbol_read() {
        let (_dir, store, pid, ws) = setup();
        let path = ws.join("src/edge.rs");
        fs::write(
            &path,
            "pub fn alpha() -> i32 {\n    1\n}\n\npub fn beta() -> i32 {\n    2\n}\n",
        )
        .unwrap();
        store.index_code(&pid).unwrap();
        let hit = store
            .search_code(&pid, "alpha", None, None, 3)
            .unwrap()
            .remove(0);
        let sha8 = hit.file_sha[..8].to_string();
        let original = fs::read_to_string(&path).unwrap();

        // end_line=u32::MAX must not panic (checked_add) and must be rejected.
        let overflow = CodeEditInput {
            id: None,
            file: Some("src/edge.rs".into()),
            start_line: Some(1),
            end_line: Some(u32::MAX),
            sha: Some(sha8.clone()),
            new_text: "x".into(),
        };
        assert!(store.edit_code(&pid, &[overflow]).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);

        // Insertion inside a replacement range in the same batch is rejected.
        let replace = CodeEditInput {
            id: None,
            file: Some("src/edge.rs".into()),
            start_line: Some(2),
            end_line: Some(3),
            sha: Some(sha8.clone()),
            new_text: "    10\n}".into(),
        };
        let insert_inside = CodeEditInput {
            id: None,
            file: Some("src/edge.rs".into()),
            start_line: Some(3),
            end_line: Some(2),
            sha: Some(sha8.clone()),
            new_text: "    // sneaky insert".into(),
        };
        let err = store
            .edit_code(&pid, &[replace, insert_inside])
            .unwrap_err();
        assert!(err.to_string().contains("overlaps"), "{err}");
        assert_eq!(fs::read_to_string(&path).unwrap(), original);

        // A file changed after indexing gives its current lines and hash, never
        // the stale pair; a definition that is gone is an error.
        fs::write(&path, format!("{original}\n// changed after index\n")).unwrap();
        let moved = store.read_code_symbol(&pid, &hit.symbol.id).unwrap();
        assert_ne!(moved.file_sha, hit.file_sha);
        fs::write(&path, "// all gone\n").unwrap();
        let stale = store.read_code_symbol(&pid, &hit.symbol.id).unwrap_err();
        assert!(stale.to_string().contains("changed since"), "{stale}");
    }
    #[test]
    fn demo_workspace_inside_data_root_is_usable_but_vault_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let ws = data.join("demo-workspace");
        fs::create_dir_all(ws.join("src")).unwrap();
        let store = Store::open(&CorePaths::new(&data)).unwrap();
        let project = store.ensure_project_at(&ws).unwrap();
        fs::write(
            ws.join("src/lib.rs"),
            "pub fn demo_fn(x: usize) -> usize {\n    x + 1\n}\n",
        )
        .unwrap();
        // A file in the real data root (not the demo workspace) stays blocked.
        fs::write(data.join("vault-note.txt"), "vault data").unwrap();
        let rep = store.index_code(&project.id).unwrap();
        assert!(
            rep.indexed_files >= 1,
            "demo workspace should index: {rep:?}"
        );
        let hits = store
            .search_code(&project.id, "demo_fn", None, None, 3)
            .unwrap();
        assert_eq!(hits.len(), 1);
        let block = store
            .read_code_symbol(&project.id, &hits[0].symbol.id)
            .unwrap();
        assert!(block.body.contains("x + 1"));
        assert!(
            store
                .read_code_lines(&project.id, "src/lib.rs", None, None)
                .is_ok()
        );
        let err = store
            .read_code_lines(&project.id, "../vault-note.txt", None, None)
            .unwrap_err();
        assert!(
            err.to_string().contains("'..'") || err.to_string().contains("data directory"),
            "{err}"
        );
        // Opening the data root itself as a project must not expose the vault.
        let bad_project = store.ensure_project_at(&data);
        if let Ok(bp) = bad_project {
            assert!(
                store
                    .read_code_lines(&bp.id, "vault-note.txt", None, None)
                    .is_err()
            );
        }
    }
}

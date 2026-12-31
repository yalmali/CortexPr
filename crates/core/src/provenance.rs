//! Deterministic, local-only provenance checks for saved memories.
//!
//! A memory may mention local files in inline-code backticks (for example
//! `` `src/lib.rs` `` or `` `crates/core/src/store.rs:42` ``) or carry a
//! `file_path`. When Cortex saves or updates the node it resolves those
//! references against the project root and stores a small provenance record:
//!
//! * `grade = "resolved"` — every checked local reference exists right now.
//! * `grade = "unverifiable"` — at least one reference does not resolve;
//!   `dead_refs` names the missing references.
//!
//! This is a structural check only: it never fetches URLs and it does not claim
//! the content is true. Tiered results stay honest about that limit.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::ids::full_hash;

const MAX_REFS: usize = 32;
const MAX_REF_CHARS: usize = 200;
const MAX_FINGERPRINT_BYTES: u64 = 8 * 1024 * 1024;

/// Stored provenance record for a node. `refs` counts checked local references;
/// `dead_refs` is empty for `resolved` and lists missing paths otherwise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provenance {
    pub grade: String,
    pub refs: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dead_refs: Vec<String>,
}

/// Extract local path-like references written inside inline-code backticks.
/// URLs, shell flags, absolute paths and ordinary identifiers are ignored.
pub fn extract_inline_refs(text: &str) -> Vec<String> {
    let mut refs = BTreeSet::new();
    for (idx, part) in text.split('`').enumerate() {
        if idx % 2 == 0 {
            continue;
        }
        let token = part.trim();
        if token.is_empty() || token.chars().count() > MAX_REF_CHARS {
            continue;
        }
        if token.contains(char::is_whitespace) || token.starts_with('-') {
            continue;
        }
        if token.contains("://") || token.starts_with("mailto:") {
            continue;
        }
        // Accept an optional trailing `:line` or `:line-line` suffix.
        let base = token.split(':').next().unwrap_or(token).trim();
        if base.is_empty() || base.starts_with('/') || base.starts_with('\\') {
            continue;
        }
        let has_slash = base.contains('/') || base.contains('\\');
        let has_known_ext = Path::new(base)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| {
                matches!(
                    e.to_ascii_lowercase().as_str(),
                    "rs" | "ts"
                        | "tsx"
                        | "js"
                        | "jsx"
                        | "mjs"
                        | "cjs"
                        | "json"
                        | "md"
                        | "toml"
                        | "yml"
                        | "yaml"
                        | "py"
                        | "go"
                        | "c"
                        | "h"
                        | "cc"
                        | "cpp"
                        | "hpp"
                        | "sql"
                        | "sh"
                        | "bash"
                        | "zsh"
                        | "css"
                        | "scss"
                        | "html"
                        | "vue"
                        | "svelte"
                        | "lock"
                        | "txt"
                        | "xml"
                        | "ini"
                        | "cfg"
                        | "java"
                        | "kt"
                        | "swift"
                        | "cs"
                        | "rb"
                        | "php"
                )
            })
            .unwrap_or(false);
        if !has_slash && !has_known_ext {
            continue;
        }
        let normalized = base.replace('\\', "/");
        let normalized = normalized.trim_start_matches("./").to_string();
        if normalized.is_empty()
            || normalized.split('/').any(|c| c == ".." || c.is_empty())
            || !normalized.chars().any(|c| c.is_ascii_alphabetic())
        {
            continue;
        }
        refs.insert(normalized);
        if refs.len() >= MAX_REFS {
            break;
        }
    }
    refs.into_iter().collect()
}

/// Resolve a relative path beneath `root`, refusing absolute paths, `..` and
/// any symlink component (directories included) so reads stay inside the
/// workspace. Only a regular final file is accepted.
pub(crate) fn confined_file(
    root: &str,
    reference: &str,
) -> Option<(std::path::PathBuf, fs::Metadata)> {
    if reference.is_empty()
        || reference.contains('\0')
        || reference.contains(':')
        || reference.starts_with('/')
        || reference.starts_with('\\')
        || reference
            .split(['/', '\\'])
            .any(|c| c == ".." || c.contains(':'))
    {
        return None;
    }
    let mut current = std::path::PathBuf::from(root);
    let mut last_meta = None;
    for component in reference
        .split(['/', '\\'])
        .filter(|c| !c.is_empty() && *c != ".")
    {
        if cfg!(windows) && crate::util::windows_component_invalid(component).is_some() {
            return None;
        }
        current.push(component);
        let meta = fs::symlink_metadata(&current).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
        last_meta = Some(meta);
    }
    let meta = last_meta?;
    meta.file_type().is_file().then_some((current, meta))
}

fn reference_resolves(root: &str, reference: &str) -> bool {
    confined_file(root, reference).is_some()
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum QuoteCheck {
    Matched { line: usize },
    NotFound,
    Ambiguous,
    Unavailable,
}

impl crate::store::Store {
    /// [`file_changed_with`], with the code index as a shortcut: parsing a large
    /// file costs more than everything else a search or a session start does.
    pub(crate) fn linked_file_changed(
        &self,
        root_path: Option<&str>,
        file_path: &str,
        stored: &str,
    ) -> bool {
        file_changed_with(root_path, file_path, stored, &|hash, text| {
            self.indexed_definitions(file_path, hash, text)
        })
    }

    /// Check only a node's explicit local file. No source text is returned.
    pub fn check_node_quote(
        &self,
        project_id: &str,
        node_id: &str,
        quote: &str,
        before: &str,
        after: &str,
    ) -> crate::error::Result<QuoteCheck> {
        if quote.trim().is_empty() || quote.len() > 4096 || before.len() > 512 || after.len() > 512
        {
            return Err(crate::error::CortexError::invalid(
                "quote must be nonempty and at most 4096 bytes; before/after are limited to 512 bytes",
            ));
        }
        let project = self.require_project(project_id)?;
        let node = self.get_node_scoped(project_id, node_id)?;
        if crate::model::tags_mark_secret(&node.tags) {
            return Ok(QuoteCheck::Unavailable);
        }
        let (Some(root), Some(relative)) =
            (project.root_path.as_deref(), node.file_path.as_deref())
        else {
            return Ok(QuoteCheck::Unavailable);
        };
        let mut bytes = Vec::new();
        let Some(file) = open_quote_source(root, relative) else {
            return Ok(QuoteCheck::Unavailable);
        };
        if !file
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_FINGERPRINT_BYTES)
            || file
                .take(MAX_FINGERPRINT_BYTES + 1)
                .read_to_end(&mut bytes)
                .is_err()
            || bytes.len() as u64 > MAX_FINGERPRINT_BYTES
        {
            return Ok(QuoteCheck::Unavailable);
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return Ok(QuoteCheck::Unavailable);
        };
        Ok(locate_quote(text, quote, before, after))
    }
}

#[cfg(unix)]
fn open_quote_source(root: &str, relative: &str) -> Option<fs::File> {
    use rustix::fs::{Mode, OFlags, open, openat};

    if relative.is_empty() || relative.starts_with(['/', '\\']) || relative.contains([':', '\0']) {
        return None;
    }
    let mut parts = relative
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .peekable();
    let directory = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut parent = open("/", directory, Mode::empty()).ok()?;
    for component in Path::new(root).strip_prefix("/").ok()?.components() {
        let std::path::Component::Normal(part) = component else {
            return None;
        };
        parent = openat(&parent, part, directory, Mode::empty()).ok()?;
    }
    while let Some(part) = parts.next() {
        if part == ".." {
            return None;
        }
        if parts.peek().is_none() {
            let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            return openat(&parent, part, flags, Mode::empty())
                .ok()
                .map(fs::File::from);
        }
        parent = openat(&parent, part, directory, Mode::empty()).ok()?;
    }
    None
}

#[cfg(windows)]
fn open_quote_source(root: &str, relative: &str) -> Option<fs::File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    if relative.is_empty() || relative.starts_with(['/', '\\']) || relative.contains([':', '\0']) {
        return None;
    }
    let mut path = std::path::PathBuf::from(root);
    for component in relative
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
    {
        if component == ".." || crate::util::windows_component_invalid(component).is_some() {
            return None;
        }
        path.push(component);
    }
    if path == Path::new(root) {
        return None;
    }
    let _directories = crate::config::pin_windows_directories(path.parent()?).ok()?;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    if file.metadata().ok()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return None;
    }
    Some(file)
}

fn locate_quote(text: &str, quote: &str, before: &str, after: &str) -> QuoteCheck {
    let pattern = format!("{before}{quote}{after}");
    let Some(start) = text.find(&pattern) else {
        return QuoteCheck::NotFound;
    };
    // Skip only the first character to detect overlapping occurrences.
    let next = start + pattern.chars().next().expect("nonempty quote").len_utf8();
    if text[next..].contains(&pattern) {
        return QuoteCheck::Ambiguous;
    }
    QuoteCheck::Matched {
        line: text.as_bytes()[..start + before.len()]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            + 1,
    }
}

/// Check the references found in `text` plus an optional explicit `file_path`.
/// Returns `None` when the node mentions no checkable local reference.
pub fn compute_provenance(
    root_path: Option<&str>,
    text: &str,
    file_path: Option<&str>,
) -> Option<Provenance> {
    let mut refs = extract_inline_refs(text);
    if let Some(fp) = file_path.map(str::trim).filter(|s| !s.is_empty()) {
        let normalized = fp.replace('\\', "/");
        let normalized = normalized.trim_start_matches("./").to_string();
        let valid = !normalized.is_empty()
            && !normalized.contains('\0')
            && !normalized.contains(':')
            && !normalized.starts_with('/')
            && !normalized.split('/').any(|c| c == ".." || c.is_empty())
            && normalized.chars().any(|c| c.is_ascii_alphabetic());
        if valid && !refs.contains(&normalized) {
            refs.push(normalized);
        }
    }
    refs.sort();
    refs.dedup();
    refs.truncate(MAX_REFS);
    if refs.is_empty() {
        return None;
    }
    let mut dead_refs = Vec::new();
    match root_path {
        Some(root) if !root.is_empty() => {
            for reference in &refs {
                if !reference_resolves(root, reference) {
                    dead_refs.push(reference.clone());
                }
            }
        }
        _ => dead_refs = refs.clone(),
    }
    Some(Provenance {
        grade: if dead_refs.is_empty() {
            "resolved".to_string()
        } else {
            "unverifiable".to_string()
        },
        refs: refs.len(),
        dead_refs,
    })
}

fn fingerprint_path(
    root: Option<&str>,
    file_path: &str,
) -> Option<(std::path::PathBuf, fs::Metadata)> {
    let root = root.filter(|s| !s.is_empty())?;
    let (path, meta) = confined_file(root, file_path)?;
    (meta.len() <= MAX_FINGERPRINT_BYTES).then_some((path, meta))
}

fn mtime_ns(meta: &fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// BLAKE3 fingerprint of a regular file inside the project workspace, prefixed
/// with its size and mtime so unchanged files can be verified from metadata
/// alone. Returns `None` when missing, a symlink, or larger than the cap.
pub fn file_fingerprint(root_path: Option<&str>, file_path: &str) -> Option<String> {
    let (path, meta) = fingerprint_path(root_path, file_path)?;
    let bytes = fs::read(&path).ok()?;
    Some(format!(
        "v1:{}:{}:{}",
        meta.len(),
        mtime_ns(&meta),
        full_hash(&bytes)
    ))
}

/// Most definitions one memory is bound to.
const MAX_ANCHORS: usize = 8;

/// Fingerprint for a memory linked to `file_path`. When its text names
/// definitions of that file (`` `login` ``, `login()`, `Session::login`), the
/// fingerprint also records a hash of each named definition, so an edit
/// elsewhere in the file does not make the memory stale:
///
/// `v2:<len>:<mtime>:<file hash>:<symbol hash>@<name>|<symbol hash>@<name>`
///
/// A memory that names none keeps the plain file fingerprint.
pub fn memory_fingerprint(root_path: Option<&str>, file_path: &str, text: &str) -> Option<String> {
    let names = named_identifiers(text);
    if names.is_empty() {
        return file_fingerprint(root_path, file_path);
    }
    let (path, meta) = fingerprint_path(root_path, file_path)?;
    let state = file_state(&path, &meta, file_path, true, &|_, _| None)?;
    let plain = format!("v1:{}:{}:{}", meta.len(), mtime_ns(&meta), state.hash);
    let Some(symbols) = state.symbols else {
        return Some(plain);
    };
    let anchors: Vec<String> = names
        .iter()
        .filter_map(|name| Some(format!("{}@{name}", symbols.get(name)?)))
        .take(MAX_ANCHORS)
        .collect();
    if anchors.is_empty() {
        return Some(plain);
    }
    let base = plain.strip_prefix("v1:")?;
    Some(format!("v2:{base}:{}", anchors.join("|")))
}

/// A definition as (name, parent, body).
pub(crate) type Definition = (String, Option<String>, String);

/// Finds the definitions of a text with the given hash without parsing it.
type Lookup<'a> = &'a dyn Fn(&str, &str) -> Option<Vec<Definition>>;

/// Hash per definition name. Overloads count together, and a type covers its
/// methods, which in Rust live outside its body.
fn symbol_hashes(definitions: Vec<Definition>) -> HashMap<String, String> {
    let mut bodies: HashMap<String, Vec<String>> = HashMap::new();
    for (name, parent, body) in definitions {
        if let Some(parent) = parent.filter(|p| *p != name) {
            bodies.entry(parent).or_default().push(body.clone());
        }
        bodies.entry(name).or_default().push(body);
    }
    bodies
        .into_iter()
        .map(|(name, all)| {
            let hash = full_hash(all.join("\0").as_bytes())[..32].to_string();
            (name, hash)
        })
        .collect()
}

/// Current hashes of a linked file.
#[derive(Clone)]
struct FileState {
    len: u64,
    mtime: u128,
    hash: String,
    symbols: Option<Rc<HashMap<String, String>>>,
}

/// Files whose hashes one thread keeps.
const MAX_FILE_STATES: usize = 64;

thread_local! {
    /// Many memories link the same file, and every read checks each of them.
    static FILE_STATES: RefCell<HashMap<PathBuf, FileState>> = RefCell::new(HashMap::new());
}

fn file_state(
    path: &Path,
    meta: &fs::Metadata,
    rel: &str,
    symbols: bool,
    lookup: Lookup,
) -> Option<FileState> {
    let (len, mtime) = (meta.len(), mtime_ns(meta));
    let known = FILE_STATES.with_borrow(|states| states.get(path).cloned());
    if let Some(known) = known
        && (known.len, known.mtime) == (len, mtime)
        && (known.symbols.is_some() || !symbols)
        && !recent_windows_timestamp(mtime)
    {
        return Some(known);
    }
    let bytes = fs::read(path).ok()?;
    let hash = full_hash(&bytes);
    let symbols = symbols.then(|| {
        let text = std::str::from_utf8(&bytes).unwrap_or_default();
        let definitions =
            lookup(&hash, text).unwrap_or_else(|| crate::code_index::symbol_bodies(rel, text));
        Rc::new(symbol_hashes(definitions))
    });
    let state = FileState {
        len,
        mtime,
        hash,
        symbols,
    };
    FILE_STATES.with_borrow_mut(|states| {
        if states.len() >= MAX_FILE_STATES {
            states.clear();
        }
        states.insert(path.to_path_buf(), state.clone());
    });
    Some(state)
}

/// Identifiers a text clearly means as code: inline code, `name()` calls and
/// snake_case or camelCase words. Plain words never count, because "login"
/// in a sentence is not a claim about a function called `login`.
fn named_identifiers(text: &str) -> BTreeSet<String> {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut names = BTreeSet::new();
    for (idx, part) in text.split('`').enumerate() {
        let inline_code = idx % 2 == 1 && !part.contains('\n');
        let mut rest = part;
        while let Some(start) = rest.find(is_ident) {
            let word_on = &rest[start..];
            let end = word_on.find(|c| !is_ident(c)).unwrap_or(word_on.len());
            let (word, after) = word_on.split_at(end);
            let mixed_case = word.chars().skip(1).any(char::is_uppercase)
                && word.chars().any(char::is_lowercase);
            let code_like = inline_code
                || after.starts_with("()")
                || word.trim_matches('_').contains('_')
                || mixed_case;
            if code_like && word.chars().count() >= 2 && word.len() <= MAX_REF_CHARS {
                names.insert(word.to_string());
            }
            rest = after;
        }
    }
    names
}

struct StoredFingerprint<'a> {
    len: u64,
    mtime: u128,
    hash: &'a str,
    /// (symbol hash, name); empty for a whole-file fingerprint.
    anchors: Vec<(&'a str, &'a str)>,
}

fn parse_stored(stored: &str) -> Option<StoredFingerprint<'_>> {
    let mut parts = stored.splitn(5, ':');
    let version = parts.next()?;
    let len = parts.next()?.parse::<u64>().ok()?;
    let mtime = parts.next()?.parse::<u128>().ok()?;
    let hash = parts.next()?;
    let anchors = match (version, parts.next()) {
        ("v1", None) => Vec::new(),
        ("v2", Some(list)) => list
            .split('|')
            .map(|item| item.split_once('@'))
            .collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    Some(StoredFingerprint {
        len,
        mtime,
        hash,
        anchors,
    })
}

/// On Windows, writes within the filesystem timestamp tick (NTFS ~15 ms;
/// FAT/exFAT up to 2 s) can keep the stored mtime even though content and size
/// changed. Near the stored timestamp, require a content-hash check instead of
/// trusting the metadata fast path.
fn recent_windows_timestamp(mtime: u128) -> bool {
    if !cfg!(windows) {
        return false;
    }
    let now_ns = u128::from(crate::util::now_ms().max(0) as u64).saturating_mul(1_000_000);
    now_ns.saturating_sub(mtime) < 3_000_000_000
}

#[cfg(test)]
fn file_changed(root_path: Option<&str>, file_path: &str, stored: &str) -> bool {
    file_changed_with(root_path, file_path, stored, &|_, _| None)
}

/// True when a stored fingerprint no longer matches the file on disk (or the
/// file can no longer be fingerprinted). Nodes without a stored fingerprint are
/// never reported stale. Unchanged size+mtime avoids re-reading the file; when
/// metadata differs the content hash is compared so a pure touch is not stale.
/// A fingerprint bound to definitions is stale only when one of them changed,
/// was renamed or is gone.
fn file_changed_with(
    root_path: Option<&str>,
    file_path: &str,
    stored: &str,
    lookup: Lookup,
) -> bool {
    let Some((path, meta)) = fingerprint_path(root_path, file_path) else {
        return true;
    };
    let Some(stored) = parse_stored(stored) else {
        return true;
    };
    if meta.len() == stored.len
        && mtime_ns(&meta) == stored.mtime
        && !recent_windows_timestamp(stored.mtime)
    {
        return false;
    }
    let Some(state) = file_state(&path, &meta, file_path, !stored.anchors.is_empty(), lookup)
    else {
        return true;
    };
    if state.hash == stored.hash {
        return false;
    }
    let Some(symbols) = state.symbols.filter(|_| !stored.anchors.is_empty()) else {
        return true;
    };
    stored
        .anchors
        .iter()
        .any(|(hash, name)| symbols.get(*name).map(String::as_str) != Some(*hash))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_only_path_like_backtick_tokens() {
        let text = "Check `src/lib.rs`, `crates/core/src/store.rs:42-51`, \
                    `https://example.com/a.rs`, `--flag`, `value`, and `foo/bar`.";
        let refs = extract_inline_refs(text);
        assert_eq!(
            refs,
            vec![
                "crates/core/src/store.rs".to_string(),
                "foo/bar".to_string(),
                "src/lib.rs".to_string()
            ]
        );
        assert!(extract_inline_refs("`not a path` `std::fs`").is_empty());
    }

    #[test]
    fn explicit_file_path_uses_the_same_confinement_rules() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().to_string();
        fs::write(dir.path().join("ok.rs"), "pub fn ok(){}").unwrap();
        assert!(compute_provenance(Some(&root), "", Some("../outside.rs")).is_none());
        assert!(compute_provenance(Some(&root), "", Some("/etc/passwd")).is_none());
        assert!(compute_provenance(Some(&root), "", Some("C:/Windows/x.rs")).is_none());
        assert!(compute_provenance(Some(&root), "", Some("ok.rs\0")).is_none());
        let good = compute_provenance(Some(&root), "", Some("ok.rs")).unwrap();
        assert_eq!(good.grade, "resolved");
    }

    #[test]
    fn windows_reserved_device_refs_never_resolve() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().to_string();
        let prov = compute_provenance(Some(&root), "Check `src/CON.txt`.", None).unwrap();
        assert_eq!(prov.grade, "unverifiable");
        assert_eq!(prov.dead_refs, vec!["src/CON.txt".to_string()]);
    }

    #[test]
    fn rapid_same_size_rewrite_is_stale_even_when_timestamp_tick_matches() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().to_string();
        let path = dir.path().join("rapid.rs");
        fs::write(&path, "let a = 1;\n").unwrap();
        let fp = file_fingerprint(Some(&root), "rapid.rs").unwrap();
        fs::write(&path, "let a = 2;\n").unwrap();
        assert!(
            file_changed(Some(&root), "rapid.rs", &fp),
            "same-size same-tick rewrite must be detected as changed"
        );
    }

    #[test]
    fn memory_naming_a_function_goes_stale_only_when_that_function_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().to_string();
        let write = |text: &str| fs::write(dir.path().join("a.rs"), text).unwrap();
        let original = "fn login() {\n    check();\n}\n\nfn other() {}\n";
        write(original);
        let stale = |fp: &str| file_changed(Some(&root), "a.rs", fp);
        let bound = |text| memory_fingerprint(Some(&root), "a.rs", text).unwrap();
        let named = bound("`login` must call check() first.");
        let plain = bound("The login flow lives here.");
        assert!(named.starts_with("v2:"), "{named}");
        assert!(plain.starts_with("v1:"), "{plain}");
        assert!(!stale(&named) && !stale(&plain));

        // Another function changes and the named one moves down.
        write("// header\nfn other() { new_code(); }\n\nfn login() {\n    check();\n}\n");
        assert!(!stale(&named), "an unrelated edit is not staleness");
        assert!(stale(&plain));

        write(&original.replace("check();", "skip_check();"));
        assert!(stale(&named), "the named function changed");
        write(&original.replace("fn login", "fn sign_in"));
        assert!(stale(&named), "the named function was renamed");
        fs::remove_file(dir.path().join("a.rs")).unwrap();
        assert!(stale(&named), "the file is gone");
        assert!(file_changed(Some(&root), "a.rs", "v3:unknown"));
    }

    #[test]
    fn memory_naming_a_rust_type_follows_its_methods() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().to_string();
        let write = |text: &str| fs::write(dir.path().join("a.rs"), text).unwrap();
        let original =
            "struct Session;\nimpl Session {\n    fn login(&self) { check(); }\n}\nfn other() {}\n";
        write(original);
        let fp = memory_fingerprint(Some(&root), "a.rs", "`Session` checks first.").unwrap();
        write(&original.replace("other() {}", "other() { more(); }"));
        assert!(!file_changed(Some(&root), "a.rs", &fp));
        write(&original.replace("check()", "skip_check()"));
        assert!(file_changed(Some(&root), "a.rs", &fp));
    }

    #[test]
    fn only_code_like_words_name_a_definition() {
        let names = named_identifiers(
            "Login calls `Session::login`, retry() and parse_token; see fooBar. Plain word.",
        );
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(
            names,
            ["Session", "fooBar", "login", "parse_token", "retry"]
        );
    }

    #[test]
    fn resolves_existing_and_reports_dead_references() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "pub fn ok() {}").unwrap();
        let ok = compute_provenance(
            Some(&root.to_string_lossy()),
            "Uses `src/lib.rs` and `src/lib.rs:3`.",
            None,
        )
        .unwrap();
        assert_eq!(ok.grade, "resolved");
        assert_eq!(ok.refs, 1);
        assert!(ok.dead_refs.is_empty());
        let bad = compute_provenance(
            Some(&root.to_string_lossy()),
            "Uses `src/lib.rs` and `src/missing.rs`.",
            None,
        )
        .unwrap();
        assert_eq!(bad.grade, "unverifiable");
        assert_eq!(bad.dead_refs, vec!["src/missing.rs".to_string()]);
        assert!(compute_provenance(Some(&root.to_string_lossy()), "plain text", None).is_none());
    }
}

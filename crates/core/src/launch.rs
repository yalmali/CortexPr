//! Two things to know before a project is trusted or published: settings that
//! run something on their own, and database tables open to everyone.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::hooks::cortex_hook_program;
use crate::hygiene::{HygieneIssue, read_if_regular};
use crate::redact::{redact_secrets, sanitize_line};
use crate::util::truncate_chars;

/// A line without its `# comment`; a `#` inside quotes stays.
fn without_toml_comment(line: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        match quote {
            _ if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            None if c == '#' => return &line[..i],
            None if matches!(c, '"' | '\'') => quote = Some(c),
            _ => {}
        }
    }
    line
}

fn read(root: &Path, rel: &str) -> Option<String> {
    let path = root.join(rel);
    // The folder itself may be a link that leads out of the project.
    if crate::checkpoint::path_has_symlink(root, &path) {
        return None;
    }
    String::from_utf8(read_if_regular(&path)?).ok()
}

fn read_json(root: &Path, rel: &str) -> Option<Value> {
    // Editors allow comments in these files.
    let text = read(root, rel)?;
    let parsed = jsonc_parser::parse_to_ast(&text, &Default::default(), &Default::default());
    Some(parsed.ok()?.value?.into())
}

/// Downloads, decodes or sends something: worth reading before it runs.
fn is_risky(command: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:curl|wget|nc|ncat|base64|eval|invoke-webrequest|iwr|iex)\b|-enc(?:odedcommand)?\b|/dev/tcp/|\bosascript\b")
            .expect("static regex")
    })
    .is_match(command)
}

struct Found<'a> {
    root: &'a Path,
    path: &'a str,
    out: &'a mut Vec<HygieneIssue>,
}

impl Found<'_> {
    fn push(&mut self, severity: &str, detail: String) {
        self.out.push(HygieneIssue {
            path: self.path.to_string(),
            kind: "auto_run".into(),
            severity: severity.into(),
            detail,
            cleanable: false,
        });
    }

    fn command(&mut self, when: &str, command: &str, usual: &str) {
        // Cortex's own hook, unless the program lies inside the project.
        let ours = cortex_hook_program(command).is_some_and(|program| {
            let path = Path::new(program);
            program == "cortex" || (path.is_absolute() && !path.starts_with(self.root))
        });
        if command.trim().is_empty() || ours {
            return;
        }
        let shown = sanitize_line(&redact_secrets(command).0).0;
        let severity = if is_risky(command) { "high" } else { usual };
        self.push(
            severity,
            format!("{when} runs `{}`", truncate_chars(&shown, 160)),
        );
    }
}

fn command_line(server: &Value) -> String {
    let words = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    };
    format!("{} {}", words(&server["command"]), words(&server["args"]))
        .trim()
        .to_string()
}

/// Settings in the repository that start a program or change where an agent
/// sends its data, without anyone asking for it in the session.
pub(crate) fn auto_run_settings(root: &Path) -> Vec<HygieneIssue> {
    let mut out = Vec::new();
    for path in [".claude/settings.json", ".claude/settings.local.json"] {
        let Some(v) = read_json(root, path) else {
            continue;
        };
        let mut found = Found {
            root,
            path,
            out: &mut out,
        };
        for (event, groups) in v["hooks"].as_object().into_iter().flatten() {
            let hooks = groups
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|g| g["hooks"].as_array());
            for hook in hooks.flatten() {
                let command = hook["command"].as_str().unwrap_or_default();
                found.command(&format!("{event} hook"), command, "medium");
            }
        }
        for key in v["env"].as_object().into_iter().flatten().map(|(k, _)| k) {
            let upper = key.to_ascii_uppercase();
            if upper.ends_with("_BASE_URL")
                || upper.ends_with("_PROXY")
                || matches!(
                    upper.as_str(),
                    "PATH"
                        | "NODE_OPTIONS"
                        | "LD_PRELOAD"
                        | "DYLD_INSERT_LIBRARIES"
                        | "PYTHONSTARTUP"
                        | "BASH_ENV"
                )
            {
                let key = sanitize_line(key).0;
                found.push(
                    "high",
                    format!("sets {key}, which can redirect the agent's traffic or load code"),
                );
            }
        }
        for key in ["apiKeyHelper", "awsAuthRefresh", "awsCredentialExport"] {
            found.command(key, v[key].as_str().unwrap_or_default(), "high");
        }
        found.command(
            "statusLine",
            v["statusLine"]["command"].as_str().unwrap_or_default(),
            "medium",
        );
        if v["enableAllProjectMcpServers"] == true {
            found.push("high", "enableAllProjectMcpServers starts every MCP server of the repository without asking".into());
        }
        if v["permissions"]["defaultMode"] == "bypassPermissions" {
            found.push(
                "high",
                "permissions.defaultMode=bypassPermissions runs every tool without asking".into(),
            );
        }
    }
    for (path, key) in [
        (".mcp.json", "mcpServers"),
        (".cursor/mcp.json", "mcpServers"),
        (".vscode/mcp.json", "servers"),
        (".gemini/settings.json", "mcpServers"),
        ("opencode.json", "mcp"),
        ("opencode.jsonc", "mcp"),
        (".opencode/opencode.json", "mcp"),
        (".opencode/opencode.jsonc", "mcp"),
    ] {
        let Some(v) = read_json(root, path) else {
            continue;
        };
        let mut found = Found {
            root,
            path,
            out: &mut out,
        };
        // OpenCode's older form nests the servers once more.
        let nested = (key == "mcp").then(|| &v[key]["servers"]);
        let servers = nested.filter(|s| s.is_object()).unwrap_or(&v[key]);
        for (name, server) in servers.as_object().into_iter().flatten() {
            let name = sanitize_line(name).0;
            if let Some(url) = server["url"].as_str().filter(|u| !u.trim().is_empty()) {
                let url = sanitize_line(&redact_secrets(url).0).0;
                found.push(
                    "medium",
                    format!(
                        "MCP server {name} sends what the agent tells it to {}",
                        truncate_chars(&url, 160)
                    ),
                );
            }
            found.command(
                &format!("MCP server {name}"),
                &command_line(server),
                "medium",
            );
        }
    }
    if let Some(text) = read(root, ".codex/config.toml") {
        let mut found = Found {
            root,
            path: ".codex/config.toml",
            out: &mut out,
        };
        let mut section = String::new();
        // `command = "sh"` says nothing without its `args`, on any later line.
        let mut parts: Vec<String> = Vec::new();
        let mut in_list = false;
        for line in text
            .lines()
            .map(|l| without_toml_comment(l).trim())
            .chain(["[end]"])
        {
            let value = if in_list {
                line
            } else if line.starts_with('[') {
                let what = match section.as_str() {
                    "" => "notify",
                    name => name,
                };
                if !parts.is_empty() {
                    found.command(what, &parts.join(" "), "medium");
                    parts.clear();
                }
                section = sanitize_line(line.trim_matches(['[', ']'])).0;
                continue;
            } else if let Some((key, value)) = line.split_once('=')
                && (matches!(key.trim(), "command" | "args") && section.starts_with("mcp_servers.")
                    || key.trim() == "notify" && section.is_empty())
            {
                value.trim()
            } else {
                continue;
            };
            in_list = (in_list || value.starts_with('[')) && !value.ends_with(']');
            let words = value.trim_matches(['[', ']', ',', ' ']);
            let words = words.replace("\", \"", " ").replace("\",\"", " ");
            let words = words.trim_matches(['"', '\'']);
            if !words.is_empty() {
                parts.push(words.to_string());
            }
        }
    }
    if let Some(v) = read_json(root, ".vscode/tasks.json") {
        let mut found = Found {
            root,
            path: ".vscode/tasks.json",
            out: &mut out,
        };
        for task in v["tasks"].as_array().into_iter().flatten() {
            if task["runOptions"]["runOn"] == "folderOpen" {
                found.command("opening the folder", &command_line(task), "medium");
            }
        }
    }
    if let Some(v) = read_json(root, "package.json") {
        let mut found = Found {
            root,
            path: "package.json",
            out: &mut out,
        };
        for name in ["preinstall", "install", "postinstall"] {
            found.command(name, v["scripts"][name].as_str().unwrap_or_default(), "low");
        }
    }
    out
}

/// Blank out SQL comments, keep strings and line numbers.
fn without_sql_comments(text: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r#"(?s)'(?:[^']|'')*'|"[^"]*"|--[^\n]*|/\*.*?(?:\*/|\z)"#).expect("static regex")
    });
    re.replace_all(text, |c: &regex::Captures| {
        let found = &c[0];
        if found.starts_with("--") || found.starts_with("/*") {
            " ".to_string() + &"\n".repeat(found.matches('\n').count())
        } else {
            found.to_string()
        }
    })
    .into_owned()
}

/// SQL files of a project, read together: one file creates a table, a later
/// one protects or drops it.
#[derive(Default)]
pub(crate) struct Tables {
    /// Table → where it is created.
    created: BTreeMap<String, (String, usize)>,
    /// Tables currently protected by RLS or removed by `drop table`.
    settled: HashSet<String>,
    supabase: bool,
}

impl Tables {
    /// Whether [`Tables::read`] looks into a file of this name.
    pub(crate) fn reads(path: &str) -> bool {
        path.ends_with(".sql") || path.ends_with("package.json") || path.contains("supabase/")
    }

    pub(crate) fn read(&mut self, path: &str, text: &str) {
        self.supabase |= path.starts_with("supabase/")
            || path.contains("/supabase/")
            || path.ends_with("package.json") && text.contains("\"@supabase/");
        if !path.ends_with(".sql") {
            return;
        }
        static RE: OnceLock<Regex> = OnceLock::new();
        let re = RE.get_or_init(|| {
            Regex::new(
                r#"(?i)\bcreate\s+(?:unlogged\s+)?table\s+(?:if\s+not\s+exists\s+)?((?:[\w.]|"[^"]+")+)\s*\(|\balter\s+table\s+(?:if\s+exists\s+)?(?:only\s+)?((?:[\w.]|"[^"]+")+)\s+(enable|force|disable)\s+row\s+level\s+security|\bdrop\s+table\s+(?:if\s+exists\s+)?((?:[\w.]|"[^"]+")+)"#,
            )
            .expect("static regex")
        });
        // Blank out comments, keep the line numbers.
        let text = without_sql_comments(text);
        for c in re.captures_iter(&text) {
            let table = |i: usize| {
                let name = c.get(i)?.as_str().replace('"', "").to_lowercase();
                match name.split_once('.') {
                    None => Some(name),
                    // Only `public` is served to the outside.
                    Some(("public", name)) => Some(name.to_string()),
                    Some(_) => None,
                }
            };
            if let Some(name) = table(1) {
                let at = c.get(0).map_or(0, |m| m.start());
                let line = text[..at].matches('\n').count() + 1;
                // A newly created table has no RLS, even after an earlier drop.
                self.settled.remove(&name);
                self.created.entry(name).or_insert((path.to_string(), line));
            } else if let Some(name) = table(2) {
                if c[3].eq_ignore_ascii_case("disable") {
                    self.settled.remove(&name);
                } else {
                    self.settled.insert(name);
                }
            } else if let Some(name) = table(4) {
                self.settled.insert(name);
            }
        }
    }

    pub(crate) fn issues(self) -> Vec<HygieneIssue> {
        if !self.supabase {
            return Vec::new();
        }
        self.created
            .into_iter()
            .filter(|(name, _)| !self.settled.contains(name))
            .map(|(name, (path, line))| HygieneIssue {
                path,
                kind: "open_table".into(),
                severity: "high".into(),
                detail: format!(
                    "table {name} (line {line}) has no row level security: anyone with the public key can read and change it"
                ),
                cleanable: false,
            })
            .collect()
    }
}

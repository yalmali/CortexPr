//! Two things to know before a project is trusted or published: settings that
//! run something on their own, and database tables open to everyone.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::hooks::cortex_hook_program;
use crate::hygiene::{HygieneIssue, read_if_regular};
use crate::redact::{redact_secrets, sanitize_untrusted};
use crate::util::{collapse_ws, truncate_chars};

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
        let shown = sanitize_untrusted(&redact_secrets(&collapse_ws(command)).0).0;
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
                let key = sanitize_untrusted(key).0;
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
    ] {
        let Some(v) = read_json(root, path) else {
            continue;
        };
        let mut found = Found {
            root,
            path,
            out: &mut out,
        };
        for (name, server) in v[key].as_object().into_iter().flatten() {
            let name = sanitize_untrusted(name).0;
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
        let mut section = "";
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                section = line.trim_matches(['[', ']']);
            } else if let Some((key, value)) = line.split_once('=')
                && (key.trim() == "command" && section.starts_with("mcp_servers.")
                    || key.trim() == "notify" && section.is_empty())
            {
                let section = sanitize_untrusted(section).0;
                let what = if section.is_empty() {
                    "notify"
                } else {
                    &section
                };
                found.command(what, value.trim().trim_matches(['"', '\'']), "medium");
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

/// SQL files of a project, read together: one file creates a table, a later
/// one protects or drops it.
#[derive(Default)]
pub(crate) struct Tables {
    /// Table → where it is created.
    created: BTreeMap<String, (String, usize)>,
    settled: HashSet<String>,
    supabase: bool,
}

impl Tables {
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
                r#"(?i)\bcreate\s+table\s+(?:if\s+not\s+exists\s+)?([\w."]+)\s*\(|\balter\s+table\s+(?:if\s+exists\s+)?(?:only\s+)?([\w."]+)\s+(?:enable|force)\s+row\s+level\s+security|\bdrop\s+table\s+(?:if\s+exists\s+)?([\w."]+)"#,
            )
            .expect("static regex")
        });
        // Blank out comments, keep the line numbers.
        let text: String = text
            .lines()
            .map(|l| l.split("--").next().unwrap_or("").to_string() + "\n")
            .collect();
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
                self.created.entry(name).or_insert((path.to_string(), line));
            } else if let Some(name) = table(2).or_else(|| table(3)) {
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

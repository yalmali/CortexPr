//! Guides that installed npm packages carry with them: `skills/**/SKILL.md`,
//! `llms.txt` and `AGENTS.md`. They match the installed version, unlike what a
//! model remembers. They are also text written by strangers, so the agent only
//! hears of packages that the user allowed, and only their path and title.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use walkdir::WalkDir;

use crate::error::{CortexError, Result};
use crate::redact::sanitize_untrusted;
use crate::skills::{parse_frontmatter, read_limited_utf8};
use crate::store::Store;
use crate::util::{path_to_slash, truncate_words};

const MAX_GUIDES: usize = 40;
const MAX_GUIDE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageGuides {
    pub package: String,
    pub version: String,
    pub allowed: bool,
    pub guides: Vec<Guide>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Guide {
    /// Below the project root.
    pub path: String,
    pub title: String,
}

fn valid_name(name: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && !p.starts_with('.')
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.~".contains(c))
    };
    match name.strip_prefix('@') {
        Some(scoped) => scoped
            .split_once('/')
            .is_some_and(|(s, n)| part(s) && part(n)),
        None => part(name),
    }
}

/// The folder of an installed package. Package managers link it to another
/// place in `node_modules`; a link out of the project is refused.
fn package_dir(root: &Path, base: &Path, name: &str) -> Option<PathBuf> {
    let dir = base.join("node_modules").join(name);
    let real = crate::config::canonicalize_path(&dir).ok()?;
    (real.is_dir() && real.starts_with(root)).then_some(real)
}

fn read_guides(root: &Path, base: &Path, name: &str) -> Option<PackageGuides> {
    if !valid_name(name) {
        return None;
    }
    let dir = package_dir(root, base, name)?;
    // `skills` itself may be a link; one that leaves the package is refused.
    let skills = crate::config::canonicalize_path(&dir.join("skills"))
        .ok()
        .filter(|real| real.starts_with(&dir));
    let mut files: Vec<PathBuf> = skills
        .into_iter()
        .flat_map(|skills| {
            WalkDir::new(skills)
                .max_depth(4)
                .sort_by_file_name()
                .into_iter()
                .filter_map(std::result::Result::ok)
                .filter(|e| e.file_type().is_file() && e.file_name() == "SKILL.md")
                .map(|e| e.into_path())
        })
        .take(MAX_GUIDES)
        .collect();
    for name in ["llms.txt", "AGENTS.md"] {
        let file = dir.join(name);
        if fs::symlink_metadata(&file).is_ok_and(|m| m.is_file()) {
            files.push(file);
        }
    }
    // The most general guide first.
    files.sort_by_key(|f| f.components().count());
    let guides: Vec<Guide> = files
        .iter()
        .filter_map(|file| {
            let text = read_limited_utf8(file, MAX_GUIDE_BYTES)?;
            let front = parse_frontmatter(&text);
            let title = if front.name.is_empty() {
                front.description
            } else {
                front.name
            };
            Some(Guide {
                path: sanitize_untrusted(&path_to_slash(file.strip_prefix(root).ok()?)).0,
                title: truncate_words(&sanitize_untrusted(&title).0, 80),
            })
        })
        .collect();
    if guides.is_empty() {
        return None;
    }
    let manifest: Value = read_limited_utf8(&dir.join("package.json"), MAX_GUIDE_BYTES)
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let version = manifest["version"].as_str().unwrap_or("?");
    Some(PackageGuides {
        package: name.to_string(),
        version: truncate_words(&sanitize_untrusted(version).0, 40),
        allowed: false,
        guides,
    })
}

impl Store {
    fn allowed_packages_path(&self, project_id: &str) -> PathBuf {
        self.paths()
            .root
            .join("packages")
            .join(format!("{project_id}.json"))
    }

    fn allowed_packages(&self, project_id: &str) -> Vec<String> {
        fs::read_to_string(self.allowed_packages_path(project_id))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Direct dependencies of the project that carry guides.
    pub fn package_guides(&self, project_id: &str) -> Result<Vec<PackageGuides>> {
        let root = crate::checkpoint::project_root(&self.require_project(project_id)?)?;
        let root = crate::config::canonicalize_path(&root).unwrap_or(root);
        let allowed = self.allowed_packages(project_id);
        let mut out: Vec<PackageGuides> = Vec::new();
        let manifests = crate::checkpoint::list_workspace_files(&root)
            .into_iter()
            .filter(|p| p.file_name().is_some_and(|n| n == "package.json"));
        for manifest in manifests {
            let base = manifest.parent().unwrap_or(&root);
            let names = read_limited_utf8(&manifest, MAX_GUIDE_BYTES)
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .map(|v| crate::imports::declared_packages(&v))
                .unwrap_or_default();
            for name in names {
                if out.iter().any(|p| p.package == name) {
                    continue;
                }
                // Workspaces often install into the root folder.
                let found =
                    read_guides(&root, base, &name).or_else(|| read_guides(&root, &root, &name));
                out.extend(found.map(|p| PackageGuides {
                    allowed: allowed.contains(&p.package),
                    ..p
                }));
            }
        }
        out.sort_by(|a, b| a.package.cmp(&b.package));
        Ok(out)
    }

    /// Let the agent hear of a package's guides, or stop that.
    pub fn allow_package_guides(&self, project_id: &str, package: &str, allow: bool) -> Result<()> {
        self.require_project(project_id)?;
        if !valid_name(package) {
            return Err(CortexError::invalid("not a package name"));
        }
        let mut names = self.allowed_packages(project_id);
        names.retain(|n| n != package);
        if allow {
            names.push(package.to_string());
        }
        crate::integrations::write_private_atomic(
            &self.allowed_packages_path(project_id),
            serde_json::to_string(&names)?.as_bytes(),
        )
    }

    /// A pointer to the guide of an allowed package that the text imports.
    pub(crate) fn guide_for_imports(
        &self,
        project_id: &str,
        root: &Path,
        rel: &str,
        text: &str,
    ) -> Option<(String, String)> {
        let allowed = self.allowed_packages(project_id);
        if allowed.is_empty() {
            return None;
        }
        let root = crate::config::canonicalize_path(root).ok()?;
        let imported = crate::imports::js_imports(rel, text);
        let name = allowed.iter().find(|a| imported.contains(*a))?;
        let file = root.join(rel);
        let found = file
            .ancestors()
            .skip(1)
            .take_while(|d| d.starts_with(&root))
            .find_map(|base| read_guides(&root, base, name))?;
        let first = found.guides.first()?;
        let more = match found.guides.len() - 1 {
            0 => String::new(),
            n => format!(" ({n} more next to it)"),
        };
        Some((
            name.clone(),
            format!(
                "`{name}` {} carries a guide for exactly this version: `{}`{more}",
                found.version, first.path
            ),
        ))
    }
}

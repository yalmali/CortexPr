//! What a piece of work changed, in words for somebody who does not read
//! code. Built from git, the definitions in the files and recorded checks; no
//! model is asked.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use crate::checks::{NO_EVIDENCE, NO_EVIDENCE_PREFIX};
use crate::code_index::{is_test_path, read_workspace_text};
use crate::error::Result;
use crate::hooks::git;
use crate::redact::sanitize_line;
use crate::store::Store;
use crate::task::TaskFinishOptions;
use crate::util::{now_ms, truncate_chars};

const MAX_FILES: usize = 60;
const MAX_NAMES: usize = 5;

/// `parse_order (src/order.rs)` → `parse order (src/order.rs)`.
fn in_words(definition: &str) -> String {
    let (name, file) = definition.split_once(' ').unwrap_or((definition, ""));
    let words = crate::code_names::segments(name).join(" ");
    let words = if words.is_empty() {
        name.to_string()
    } else {
        words
    };
    sanitize_line(&format!("{words} {file}")).0
}

fn list(names: &[String]) -> String {
    let shown: Vec<String> = names.iter().take(MAX_NAMES).map(|n| in_words(n)).collect();
    match names.len().saturating_sub(MAX_NAMES) {
        0 => shown.join(", "),
        more => format!("{}, +{more}", shown.join(", ")),
    }
}

fn packages(manifest: &str) -> BTreeSet<String> {
    let v = serde_json::from_str(manifest).unwrap_or_default();
    crate::imports::declared_packages(&v).into_iter().collect()
}

fn is_manifest(path: &str) -> bool {
    matches!(
        path.rsplit('/').next().unwrap_or(path),
        "Cargo.toml"
            | "pyproject.toml"
            | "requirements.txt"
            | "go.mod"
            | "Gemfile"
            | "composer.json"
    )
}

impl Store {
    /// The language of the person: what the agent wrote about this task, else
    /// the memories of the project.
    fn speaks_turkish(&self, project_id: &str, opts: &TaskFinishOptions) -> bool {
        let mut text = [opts.name.as_deref(), opts.notes.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        for memory in &opts.memories {
            text.push_str(&format!(" {} {}", memory.title, memory.content));
        }
        if crate::skill_route::looks_turkish(&text) {
            return true;
        }
        let nodes = self.recent_nodes(project_id, 10).unwrap_or_default();
        let turkish = nodes
            .iter()
            .filter(|n| crate::skill_route::looks_turkish(&n.title))
            .count();
        turkish * 2 > nodes.len()
    }

    /// `None` when there is no git history or nothing changed.
    pub(crate) fn plain_summary(
        &self,
        project_id: &str,
        root: &Path,
        opts: &TaskFinishOptions,
    ) -> Result<Option<String>> {
        // Comparing with the working tree runs the repository's own filters.
        if crate::hygiene::git_status_args(root, &crate::hooks::empty_git_hooks_path()).is_none() {
            return Err(crate::error::CortexError::Unavailable(
                "git could not be asked, or the git config of this repository defines filter programs, which a comparison would run".into(),
            ));
        }
        // Since the session began, so that commits made on the way count too.
        let base = self
            .session_commit(project_id)
            .filter(|c| git(root, &["merge-base", "--is-ancestor", c, "HEAD"]).is_some())
            .unwrap_or_else(|| "HEAD".into());
        let Some(tracked) = git(
            root,
            &[
                "diff",
                "--name-only",
                "--relative",
                "--ignore-submodules=all",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "-z",
                &base,
            ],
        ) else {
            return Ok(None);
        };
        let new =
            git(root, &["ls-files", "--others", "--exclude-standard", "-z"]).unwrap_or_default();
        let files: Vec<&str> = tracked
            .split('\0')
            .chain(new.split('\0'))
            .filter(|f| !f.is_empty())
            .collect();
        if files.is_empty() {
            return Ok(None);
        }
        let compared = &files[..files.len().min(MAX_FILES)];
        let objects: Vec<String> = compared.iter().map(|f| format!("{base}:./{f}")).collect();
        let texts: Vec<(String, String, String)> = compared
            .iter()
            .zip(crate::hooks::git_texts(root, &objects))
            .map(|(f, old)| {
                let new = read_workspace_text(root, f, &self.paths().root).unwrap_or_default();
                (f.to_string(), old, new)
            })
            .collect();
        let mut new_packages = BTreeSet::new();
        for (path, old, new) in &texts {
            if path.rsplit('/').next() == Some("package.json") {
                new_packages.extend(packages(new).difference(&packages(old)).cloned());
            }
        }
        let manifests = files.iter().any(|f| is_manifest(f));
        let tests = files.iter().filter(|f| is_test_path(f)).count();
        let newest = files
            .iter()
            .filter_map(|f| fs::symlink_metadata(root.join(f)).ok()?.modified().ok())
            .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .max()
            .unwrap_or(0);
        let (added, changed, removed) = crate::visit::changed_definitions(texts.into_iter());

        let tr = self.speaks_turkish(project_id, opts);
        let say = |turkish: String, english: String| if tr { turkish } else { english };
        let mut lines = vec![say(
            format!("{} dosya değişti.", files.len()),
            format!("{} file(s) changed.", files.len()),
        )];
        for (names, turkish, english) in [
            (added, "Yeni eklenen", "New"),
            (
                changed,
                "Davranışı değişmiş olabilecek",
                "May behave differently",
            ),
            (removed, "Kaldırılan", "Removed"),
        ] {
            if !names.is_empty() {
                let names = list(&names);
                lines.push(say(
                    format!("{turkish}: {names}."),
                    format!("{english}: {names}."),
                ));
            }
        }
        if !new_packages.is_empty() {
            let names = new_packages
                .iter()
                .take(8)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let names = sanitize_line(&names).0;
            lines.push(say(
                format!("Dışarıdan yeni paket eklendi: {names}."),
                format!("New outside packages: {names}."),
            ));
        } else if manifests {
            lines.push(say(
                "Bir paket dosyası değişti (package.json veya benzeri).".into(),
                "A package file changed (package.json or similar).".into(),
            ));
        }
        lines.push(match tests {
            0 => say(
                "Testlere dokunulmadı.".into(),
                "No tests were changed.".into(),
            ),
            n => say(
                format!("{n} test dosyası da değişti."),
                format!("{n} test file(s) changed too."),
            ),
        });
        lines.push(self.check_in_words(project_id, newest, &say)?);
        let title = say(
            "Kullanıcı için özet (sade dille):".into(),
            "Summary for the user (plain words):".into(),
        );
        Ok(Some(format!("{title}\n- {}", lines.join("\n- "))))
    }

    /// The last check, and whether files changed after it.
    fn check_in_words(
        &self,
        project_id: &str,
        newest_change: i64,
        say: &dyn Fn(String, String) -> String,
    ) -> Result<String> {
        let last = self.list_verifications(project_id, 1)?.pop();
        let Some(check) = last.filter(|c| now_ms() - c.created_at < 24 * 60 * 60 * 1000) else {
            return Ok(say(
                "Bu değişiklik için kayıtlı bir kontrol yok; çalıştığı henüz kanıtlanmadı.".into(),
                "No check is recorded for this change, so it is not proven to work yet.".into(),
            ));
        };
        let name = sanitize_line(&check.name).0;
        // File times and the record may differ by a moment.
        let stale = newest_change > check.created_at + 1_000;
        Ok(match check.result.as_str() {
            "pass" if stale => say(
                format!(
                    "Son kontrol ({name}) geçti, ama ondan sonra dosyalar yine değişti; tekrar çalıştırmak gerekir."
                ),
                format!(
                    "The last check ({name}) passed, but files changed after it; run it again."
                ),
            ),
            "pass" if !crate::checks::was_observed(&check) => say(
                format!("Geçtiği bildirildi, ama Cortex çalıştığını görmedi: {name}."),
                format!("Reported as passed, but Cortex did not see it run: {name}."),
            ),
            "pass" => say(
                format!("Son kontrol geçti: {name}."),
                format!("The last check passed: {name}."),
            ),
            NO_EVIDENCE => {
                // The note says why: no test ran, or the output says some failed.
                let notes = check.notes.as_deref().unwrap_or_default();
                let why = notes.strip_prefix(NO_EVIDENCE_PREFIX).unwrap_or(notes);
                let why = truncate_chars(&sanitize_line(why).0, 200);
                say(
                    format!("Son kontrol ({name}) bir şey kanıtlamıyor: {why}."),
                    format!("The last check ({name}) proves nothing: {why}."),
                )
            }
            _ => say(
                format!("Son kontrol başarısız: {name}."),
                format!("The last check failed: {name}."),
            ),
        })
    }
}

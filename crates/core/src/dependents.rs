//! Which other files keep or look up the kind of record a task removes,
//! renames or merges: `delete_customer` leaves contacts, addresses and credit
//! limits behind, and agents neither handled nor mentioned them when measured.
//! Read from the code index only; nothing is opened and nothing is blocked.

use std::collections::{HashMap, HashSet};

use rusqlite::params;

use crate::code_names::{PromptWords, segments};
use crate::error::Result;
use crate::redact::sanitize_line;
use crate::store::Store;

/// On by default: measured on one project with one model, see
/// `docs/MEASUREMENTS.md`.
pub(crate) const SETTING: &str = "code.dependents_note";

const MAX_FILES: usize = 16;
/// A word that this many files know is no record but a word like `list`.
const TOO_MANY_FILES: usize = 25;
const MAX_LOOKUPS: usize = 6;

/// First parts of a function that fetches one record: `get_customer`.
const LOOKUP_VERBS: &[&str] = &["get", "find", "fetch", "load", "read", "lookup", "require"];

/// Beginnings of words for taking a record away or changing what others know
/// it by, in English and Turkish.
const REMOVAL_WORDS: &[&str] = &[
    "delet", "remov", "renam", "merg", "chang", "replac", "purg", "sile", "silin", "silm",
    "kaldir", "degis", "birles",
];

/// Parameter names that say nothing without the record's own name.
const PLAIN_KEYS: &[&str] = &[
    "id", "code", "key", "name", "query", "ref", "number", "value",
];

struct Lookup {
    name: String,
    file: String,
    key: Option<String>,
}

impl Store {
    /// One paragraph for the start of a task, or nothing.
    pub(crate) fn dependents_note(&self, project_id: &str, task: &str) -> Result<Option<String>> {
        if !removes_something(task) {
            return Ok(None);
        }
        let Some((record, lookups)) = self.record_in_task(project_id, task)? else {
            return Ok(None);
        };
        let files = self.files_that_know(project_id, &record, &lookups)?;
        if files.is_empty() || files.len() >= TOO_MANY_FILES {
            return Ok(None);
        }
        let more = match files.len().saturating_sub(MAX_FILES) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        Ok(Some(format!(
            "`{0}` records are also kept or looked up in: {1}{more}. Data there can be left pointing to one that is gone or has a new key: handle it, or name it to the user.",
            sanitize_line(&record).0,
            sanitize_line(&by_folder(&files[..files.len().min(MAX_FILES)])).0,
        )))
    }

    /// The record the task is about, with the functions that fetch one. When
    /// several fit, the one mentioned first.
    fn record_in_task(
        &self,
        project_id: &str,
        task: &str,
    ) -> Result<Option<(String, Vec<Lookup>)>> {
        let Some(words) = PromptWords::new(&spaced(task)) else {
            return Ok(None);
        };
        let mut stmt = self.conn().prepare_cached(
            "SELECT name, file_path, signature FROM code_symbols
             WHERE project_id = ?1 AND kind IN ('function', 'method')
             ORDER BY file_path, start_line",
        )?;
        let rows = stmt.query_map(params![project_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut found: HashMap<String, (usize, Vec<Lookup>)> = HashMap::new();
        for row in rows {
            let (name, file, signature) = row?;
            let parts = segments(&name);
            let [verb, record] = parts.as_slice() else {
                continue;
            };
            // `load_customers` fetches all of them; its parameter is no key.
            let many = name.ends_with('s') && !name.ends_with("ss");
            if many
                || !LOOKUP_VERBS.contains(&verb.as_str())
                || crate::code_index::is_test_path(&file)
            {
                continue;
            }
            let used = words.used_in(std::slice::from_ref(record));
            let Some(place) = used.into_iter().next() else {
                continue;
            };
            let (_, lookups) = found.entry(record.clone()).or_insert((place, Vec::new()));
            if lookups.len() < MAX_LOOKUPS {
                let key = last_parameter(&signature);
                lookups.push(Lookup { name, file, key });
            }
        }
        Ok(found
            .into_iter()
            .min_by(|a, b| (a.1.0, &a.0).cmp(&(b.1.0, &b.0)))
            .map(|(record, (_, lookups))| (record, lookups)))
    }

    /// Files with a function that calls a lookup, then files with a function
    /// that takes the record's key. The files of the lookups do not count.
    fn files_that_know(
        &self,
        project_id: &str,
        record: &str,
        lookups: &[Lookup],
    ) -> Result<Vec<String>> {
        let own: HashSet<&str> = lookups.iter().map(|l| l.file.as_str()).collect();
        let mut out: Vec<String> = Vec::new();
        let mut add = |file: String| {
            if !own.contains(file.as_str())
                && !crate::code_index::is_test_path(&file)
                && !out.contains(&file)
            {
                out.push(file);
            }
        };
        let mut callers = self.conn().prepare_cached(
            "SELECT DISTINCT file_path FROM code_edges
             WHERE project_id = ?1 AND to_name = ?2 AND relation = 'calls' ORDER BY file_path",
        )?;
        for lookup in lookups {
            for file in callers.query_map(params![project_id, lookup.name], |r| r.get(0))? {
                add(file?);
            }
        }
        let keys: HashSet<Vec<String>> = lookups
            .iter()
            .filter_map(|l| l.key.as_deref())
            .map(|key| {
                if PLAIN_KEYS.contains(&key) {
                    vec![record.to_string(), key.to_string()]
                } else {
                    segments(key)
                }
            })
            .collect();
        let mut functions = self.conn().prepare_cached(
            "SELECT file_path, signature FROM code_symbols
             WHERE project_id = ?1 AND kind IN ('function', 'method')
             ORDER BY file_path, start_line",
        )?;
        let rows = functions.query_map(params![project_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (file, signature) = row?;
            let parameters = signature.split_once('(').map_or("", |(_, rest)| rest);
            if words(parameters).any(|word| keys.contains(&segments(word))) {
                add(file);
            }
        }
        Ok(out)
    }
}

/// `src/crm/{contacts.py,visits.py}, src/billing/credit.py`
fn by_folder(files: &[String]) -> String {
    let mut folders: Vec<(&str, Vec<&str>)> = Vec::new();
    for file in files {
        let (folder, name) = file.rsplit_once('/').unwrap_or(("", file));
        match folders.iter_mut().find(|(known, _)| *known == folder) {
            Some((_, names)) => names.push(name),
            None => folders.push((folder, vec![name])),
        }
    }
    let shown = folders.iter().map(|(folder, names)| {
        let slash = if folder.is_empty() { "" } else { "/" };
        match names.as_slice() {
            [name] => format!("{folder}{slash}{name}"),
            _ => format!("{folder}{slash}{{{}}}", names.join(",")),
        }
    });
    shown.collect::<Vec<_>>().join(", ")
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
}

/// `delete_customer(repo)` as separate words, so names in a task count too.
fn spaced(task: &str) -> String {
    words(task)
        .flat_map(|w| {
            let parts = if w.is_ascii() {
                segments(w)
            } else {
                Vec::new()
            };
            if parts.len() > 1 {
                parts
            } else {
                vec![w.to_string()]
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn removes_something(task: &str) -> bool {
    words(&spaced(task)).any(|word| {
        let word = crate::skill_route::fold_ascii(word);
        word == "sil" || REMOVAL_WORDS.iter().any(|start| word.starts_with(start))
    })
}

/// `get_product(self, sku)`, `fn find(&self, id: &str)` and
/// `getUser(String id)` name their key last.
fn last_parameter(signature: &str) -> Option<String> {
    let inside = signature.split_once('(')?.1.split(')').next()?;
    let last = inside.rsplit(',').find(|p| !p.trim().is_empty())?;
    let last = last.split('=').next()?;
    let name = match last.split_once(':') {
        Some((name, _)) => words(name).last(),
        None => words(last).last(),
    }?;
    (!matches!(name, "self" | "this" | "cls")).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_parameter_is_read_in_several_languages() {
        for (signature, key) in [
            ("def get_product(self, sku):", Some("sku")),
            ("def find(repo, code=None):", Some("code")),
            ("fn find(&self, id: &str) -> User {", Some("id")),
            ("User getUser(String userId)", Some("userId")),
            ("def get_customers(self):", None),
            ("def get_all():", None),
        ] {
            assert_eq!(last_parameter(signature).as_deref(), key, "{signature}");
        }
    }

    #[test]
    fn only_work_that_takes_a_record_away_counts() {
        for task in [
            "Add delete_customer(repo, code)",
            "renameSku should return the product",
            "Müşteri kodları değişebiliyor",
            "Ürün silebilelim",
            "iki kaydı birleştir",
        ] {
            assert!(removes_something(task), "{task}");
        }
        for task in [
            "Add a sales report",
            "silver customers get a discount",
            "Rapor ekle",
        ] {
            assert!(!removes_something(task), "{task}");
        }
    }
}

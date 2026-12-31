//! Names in the code that a prompt talks about, in any language: `sipariş
//! state machine'ini düzelt` names `OrderStateMachine`. No model and no keyword
//! list; prompt words are compared with the parts of each identifier.

use std::collections::{HashMap, HashSet};

use rusqlite::params;

use crate::error::Result;
use crate::skill_route::{fold_ascii, prompt_word_groups, stem};
use crate::store::Store;

/// Turkish words that name things in code. Kept apart from the skill router's
/// list, whose matches these everyday words would blur.
const CODE_WORDS: &[(&str, &[&str])] = &[
    ("ara", &["search", "find"]),
    ("arac", &["tool"]),
    ("baslat", &["start"]),
    ("bayat", &["stale"]),
    ("bul", &["find"]),
    ("cagir", &["call"]),
    ("cevap", &["response"]),
    ("cikis", &["logout", "exit"]),
    ("dil", &["language", "lang"]),
    ("dugum", &["node"]),
    ("durdur", &["stop"]),
    ("ekle", &["add"]),
    ("giris", &["login"]),
    ("gonder", &["send"]),
    ("gorev", &["task", "job"]),
    ("hesapla", &["calculate", "compute"]),
    ("indir", &["download"]),
    ("iptal", &["cancel"]),
    ("istek", &["request"]),
    ("kaydet", &["save", "store"]),
    ("kayit", &["record"]),
    ("liste", &["list"]),
    ("mesaj", &["message"]),
    ("oku", &["read"]),
    ("okuma", &["read"]),
    ("onayla", &["confirm", "approve"]),
    ("parca", &["chunk", "part"]),
    ("pencere", &["window"]),
    ("proje", &["project"]),
    ("sepet", &["cart"]),
    ("sil", &["delete", "remove"]),
    ("silme", &["delete", "remove"]),
    ("sonuc", &["result"]),
    ("stok", &["stock", "inventory"]),
    ("takvim", &["calendar"]),
    ("tarih", &["date"]),
    ("temizle", &["clean", "remove"]),
    ("toplam", &["total", "sum"]),
    ("urun", &["product", "item"]),
    ("yetenek", &["skill"]),
    ("yetki", &["permission", "role"]),
    ("yukle", &["load", "upload"]),
];

fn translated(word: &str) -> impl Iterator<Item = String> {
    CODE_WORDS
        .iter()
        .filter(|(key, _)| {
            // `word` is a stem: `cikis` arrives as `ciki`.
            word == *key || word == stem(key) || (key.len() >= 4 && word.starts_with(key))
        })
        .max_by_key(|(key, _)| key.len())
        .into_iter()
        .flat_map(|(_, words)| words.iter().map(|w| stem(w)))
}

const MAX_NAMES: i64 = 60_000;

pub(crate) struct NamedSymbol {
    pub name: String,
    pub file_path: String,
    pub line: u32,
}

/// `OrderStateMachine2` → order, state, machine; `parse_HTTPUrl` → parse, http, url.
pub(crate) fn segments(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut word = String::new();
    for (i, &c) in chars.iter().enumerate() {
        let split = !c.is_alphabetic()
            || (c.is_uppercase()
                && (i > 0 && chars[i - 1].is_lowercase()
                    || chars.get(i + 1).is_some_and(|n| n.is_lowercase())));
        if split && !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
        if c.is_alphabetic() {
            word.push(c);
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out.iter().map(|w| stem(&fold_ascii(w))).collect()
}

/// Words of a prompt with their translations, to compare with identifiers.
pub(crate) struct PromptWords {
    groups: Vec<Vec<String>>,
}

impl PromptWords {
    pub(crate) fn new(prompt: &str) -> Option<Self> {
        let mut groups = prompt_word_groups(prompt);
        for group in &mut groups {
            let more: Vec<String> = translated(&group[0])
                .filter(|w| !group.contains(w))
                .collect();
            group.extend(more);
        }
        (!groups.is_empty()).then_some(Self { groups })
    }

    pub(crate) fn len(&self) -> usize {
        self.groups.len()
    }

    /// Prompt words found in the parts of a name, each part and word once.
    pub(crate) fn used_in(&self, parts: &[String]) -> HashSet<usize> {
        let mut used = HashSet::new();
        for part in parts {
            let at = (0..self.groups.len())
                .find(|i| !used.contains(i) && self.groups[*i].iter().any(|t| t == part));
            used.extend(at);
        }
        used
    }

    /// FTS5 terms: every word and translation, as a prefix when long enough
    /// to be a stem.
    pub(crate) fn fts_terms(&self) -> Vec<String> {
        self.groups
            .iter()
            .flatten()
            .map(|t| {
                let star = if t.len() >= 4 { "*" } else { "" };
                format!("\"{}\"{star}", t.replace('"', ""))
            })
            .collect()
    }
}

impl Store {
    /// Indexed names that match a prompt with real evidence, best first. Two
    /// words of the prompt in one name are enough; a single word must be long
    /// and occur in at least two compound names.
    pub(crate) fn names_in_prompt(
        &self,
        project_id: &str,
        prompt: &str,
        max: usize,
    ) -> Result<Vec<NamedSymbol>> {
        let Some(words) = PromptWords::new(prompt) else {
            return Ok(Vec::new());
        };
        let mut stmt = self.conn().prepare_cached(
            "SELECT DISTINCT name FROM code_symbols WHERE project_id = ?1 LIMIT ?2",
        )?;
        let names = stmt
            .query_map(params![project_id, MAX_NAMES], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut strong: Vec<(f32, &String)> = Vec::new();
        let mut single: HashMap<usize, Vec<&String>> = HashMap::new();
        for name in &names {
            let parts = segments(name);
            if parts.len() < 2 || parts.len() > 12 {
                continue;
            }
            let used = words.used_in(&parts);
            match used.len() {
                0 => {}
                1 => {
                    let at = *used.iter().next().expect("one element");
                    if words.groups[at].iter().any(|t| t.len() >= 5) {
                        single.entry(at).or_default().push(name);
                    }
                }
                n => strong.push((n as f32 + n as f32 / parts.len() as f32, name)),
            }
        }
        strong.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        let mut chosen: Vec<&String> = strong.into_iter().map(|(_, n)| n).collect();
        if chosen.is_empty() {
            // The rarest word says the most; a word in dozens of names nothing.
            chosen = single
                .into_values()
                .filter(|v| (2..=8).contains(&v.len()))
                .min_by_key(|v| (v.len(), v[0].clone()))
                .unwrap_or_default();
            chosen.sort();
        }
        let mut out = Vec::new();
        for name in chosen.into_iter().take(max) {
            let mut stmt = self.conn().prepare_cached(
                "SELECT file_path, start_line FROM code_symbols
                 WHERE project_id = ?1 AND name = ?2 ORDER BY file_path, start_line LIMIT 1",
            )?;
            let (file_path, line) = stmt.query_row(params![project_id, name], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u32))
            })?;
            out.push(NamedSymbol {
                name: name.clone(),
                file_path,
                line,
            });
        }
        Ok(out)
    }
}

/// Words that can only be names from code: `url_for`, `OrderStateMachine`.
pub(crate) fn identifiers(text: &str) -> Vec<&str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| {
            let inner = w.trim_matches('_');
            let mixed = inner
                .chars()
                .zip(inner.chars().skip(1))
                .any(|(a, b)| a.is_lowercase() && b.is_uppercase());
            w.len() >= 4 && (inner.contains('_') || mixed)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_split_at_case_and_underscores() {
        for (name, want) in [
            ("OrderStateMachine", vec!["order", "state", "machine"]),
            ("parse_HTTPUrl2", vec!["parse", "http", "url"]),
            ("cancelOrder", vec!["cancel", "order"]),
            ("main", vec!["main"]),
        ] {
            let want: Vec<String> = want.into_iter().map(stem).collect();
            assert_eq!(segments(name), want, "{name}");
        }
    }
}

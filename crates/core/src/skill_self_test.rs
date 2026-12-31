//! Checks of the skill catalog that need no hand-written test file: the
//! prompts a skill ships for its own evaluation, and pairs of skills whose
//! descriptions are so alike that no router can tell them apart.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use crate::error::Result;
use crate::redact::sanitize_untrusted;
use crate::skill_route::{RouteDocs, doc_terms};
use crate::skills::{SkillRecord, read_limited_utf8};
use crate::store::Store;
use crate::util::truncate_words;

const MAX_EVAL_BYTES: usize = 256 * 1024;
const MAX_PROMPTS_PER_SKILL: usize = 40;
/// Share of common words from which two descriptions say the same.
const ALIKE: f32 = 0.8;
const MIN_WORDS: usize = 6;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSelfTest {
    pub skills: usize,
    pub skills_with_prompts: usize,
    /// Prompts for which the skill is meant.
    pub prompts: usize,
    /// … and where it was the first one named.
    pub found: usize,
    /// … and where another skill was named instead.
    pub misled: usize,
    /// Prompts for which the skill is not meant, and where it was named anyway.
    pub not_meant: usize,
    pub wrongly_named: usize,
    pub problems: Vec<String>,
    /// Skills whose descriptions are nearly the same.
    pub alike: Vec<(String, String)>,
}

/// (prompt, meant for this skill) in the formats of Anthropic's skill-creator:
/// `{"evals": [{"prompt"}]}` and `[{"query", "should_trigger"}]`.
fn prompts_in(v: &Value) -> Vec<(String, bool)> {
    let items = v.as_array().or_else(|| v["evals"].as_array());
    items
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let text = item["prompt"].as_str().or_else(|| item["query"].as_str())?;
            let meant = item["should_trigger"].as_bool().unwrap_or(true);
            (!text.trim().is_empty()).then(|| (text.to_string(), meant))
        })
        .collect()
}

fn own_prompts(skill: &SkillRecord) -> Vec<(String, bool)> {
    let Some(dir) = Path::new(&skill.source_path).parent() else {
        return Vec::new();
    };
    let mut files = vec![dir.join("evals.json")];
    if let Ok(entries) = fs::read_dir(dir.join("evals")) {
        let mut found: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        found.sort();
        files.extend(found.into_iter().take(8));
    }
    files
        .iter()
        .filter(|f| fs::symlink_metadata(f).is_ok_and(|m| m.is_file()))
        .filter_map(|f| read_limited_utf8(f, MAX_EVAL_BYTES))
        .filter_map(|t| serde_json::from_str::<Value>(&t).ok())
        .flat_map(|v| prompts_in(&v))
        .take(MAX_PROMPTS_PER_SKILL)
        .collect()
}

impl Store {
    pub fn skill_self_test(&self) -> Result<SkillSelfTest> {
        let skills = self.list_skills(true)?;
        let extras = self.skill_route_extras(&skills)?;
        let docs = RouteDocs::new(&skills, &extras);
        let mut report = SkillSelfTest {
            skills: skills.len(),
            ..Default::default()
        };
        for skill in &skills {
            let prompts = own_prompts(skill);
            report.skills_with_prompts += usize::from(!prompts.is_empty());
            for (prompt, meant) in prompts {
                let routed = docs.route(&skills, &prompt, 2);
                let named: Vec<&str> = routed.hits.iter().map(|h| h.skill.name.as_str()).collect();
                let first = named.first().is_some_and(|n| *n == skill.name);
                let problem = if meant {
                    report.prompts += 1;
                    report.found += usize::from(first);
                    let misled = !named.is_empty() && !named.contains(&skill.name.as_str());
                    report.misled += usize::from(misled);
                    (!first).then(|| match misled {
                        true => format!("got {}", named.join(", ")),
                        false => "was not named first".to_string(),
                    })
                } else {
                    report.not_meant += 1;
                    let any = named.contains(&skill.name.as_str());
                    report.wrongly_named += usize::from(any);
                    any.then(|| "was named although it is not meant".to_string())
                };
                if let Some(problem) = problem {
                    let line = format!(
                        "{}: {problem}: {}",
                        skill.name,
                        truncate_words(&prompt, 100)
                    );
                    report.problems.push(sanitize_untrusted(&line).0);
                }
            }
        }
        let words: Vec<BTreeSet<String>> = skills
            .iter()
            .map(|s| doc_terms(&s.description).into_iter().collect())
            .collect();
        for (i, a) in words.iter().enumerate() {
            for (j, b) in words.iter().enumerate().skip(i + 1) {
                let (few, many) = (a.len().min(b.len()), a.len().max(b.len()));
                // Copies of one skill in several folders are normal.
                if few < MIN_WORDS
                    || (few as f32) < ALIKE * many as f32
                    || skills[i].name.eq_ignore_ascii_case(&skills[j].name)
                {
                    continue;
                }
                let common = a.intersection(b).count() as f32;
                if common / (a.len() + b.len()) as f32 * 2.0 >= ALIKE {
                    let clean = |s: &SkillRecord| sanitize_untrusted(&s.name).0;
                    let (a, b) = (clean(&skills[i]), clean(&skills[j]));
                    report.alike.push(if a < b { (a, b) } else { (b, a) });
                }
            }
        }
        report.alike.sort();
        Ok(report)
    }
}

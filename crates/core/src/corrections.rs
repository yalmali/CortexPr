//! Lasting instructions in the user's own prompts, such as "from now on use
//! pnpm". They are only proposed: a person accepts or rejects each one in the
//! review queue, because a sentence taken out of its place teaches the wrong
//! lesson. Off unless switched on.

use std::sync::OnceLock;

use regex::Regex;

use crate::error::Result;
use crate::model::RememberInput;
use crate::redact::redact_secrets;
use crate::store::Store;
use crate::util::{collapse_ws, truncate_words};

const MAX_PER_PROMPT: usize = 2;
const LONGEST: usize = 240;
/// A longer prompt is mostly pasted text of others.
const MAX_PROMPT_CHARS: usize = 4_000;

/// Sentences that ask for something beyond this one task. Words that are
/// common in descriptions ("the test never ends") need an instruction around.
fn lasting(prompt: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)\b(?:from now on|in (?:the )?future,|next time\b.*\b(?:use|do|don't|ask|run|check)|",
            r"(?:^|, |and |please )(?:always|never) (?:use|run|write|add|ask|commit|push|do|create|delete|change|edit|call|put|keep|make|start|install)|",
            r"bundan sonra|bundan böyle|bir daha\b.*(?:ma|me|mayın|meyin|masın|mesin)\b|",
            r"(?:her zaman|asla|sakın)\b.*(?:kullan|yap|yaz|çalıştır|sor|ekle|sil|değiştir|gönder|yükle|kur|bırak|koy|dokun)(?:m[ae])?(?:yın|yin|ın|in)?$)",
        ))
        .expect("valid regex")
    });
    let mut out = Vec::new();
    let mut quoted = false;
    for line in prompt.lines().map(str::trim) {
        if line.starts_with("```") {
            quoted = !quoted;
            continue;
        }
        if quoted || line.starts_with('>') {
            continue;
        }
        for sentence in line.split_inclusive(['.', '!', '?', ';']) {
            let is_question = sentence.trim_end().ends_with('?');
            let sentence = sentence.trim().trim_end_matches(['.', '!', ';', ' ']);
            let length = sentence.chars().count();
            if !is_question && (12..=LONGEST).contains(&length) && re.is_match(sentence) {
                out.push(collapse_ws(sentence));
            }
        }
    }
    out.truncate(MAX_PER_PROMPT);
    out
}

impl Store {
    /// Put lasting instructions of a prompt into the review queue. Returns
    /// how many were found.
    pub(crate) fn propose_corrections(&self, project_id: &str, prompt: &str) -> Result<usize> {
        if !self.setting_bool("capture.corrections") || prompt.chars().count() > MAX_PROMPT_CHARS {
            return Ok(0);
        }
        let found = lasting(prompt);
        for sentence in &found {
            // A sentence with a key in it is no rule.
            if redact_secrets(sentence).1 {
                continue;
            }
            self.with_shared_memory(project_id, |id| {
                self.remember(
                    id,
                    RememberInput {
                        kind: Some("decision".into()),
                        title: truncate_words(sentence, 110),
                        content: format!("In the user's words: {sentence}"),
                        tags: vec!["correction".into()],
                        capture: true,
                        by_agent: true,
                        ..Default::default()
                    },
                )
            })?;
        }
        Ok(found.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lasting_instructions_are_found() {
        for said in [
            "From now on use pnpm in this repo",
            "No, that is wrong. Never push to main without asking me.",
            "please always run the tests before you say it works",
            "Bundan sonra yorumları İngilizce yaz.",
            "asla veritabanını elle değiştirme",
            "sen bir daha bu dosyaya dokunma",
        ] {
            assert_eq!(lasting(said).len(), 1, "{said}");
        }
        for said in [
            "the login test never ends, fix it",
            "why does it always use the old value?",
            "fix the bug in the parser",
            "```\nfrom now on use pnpm in this repo\n```",
            "> from now on use pnpm in this repo",
            "bu fonksiyon her zaman null dönüyor, düzelt",
            "Bir daha dene",
        ] {
            assert_eq!(lasting(said), Vec::<String>::new(), "{said}");
        }
    }

    #[test]
    fn they_wait_for_review_and_only_when_switched_on() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let paths = crate::config::CorePaths::new(dir.path().join("data"));
        let store = Store::open(&paths).unwrap();
        let id = store.ensure_project_at(&root).unwrap().id;
        let said = "From now on use pnpm in this repo";
        assert_eq!(store.propose_corrections(&id, said).unwrap(), 0);
        store.set_setting_str("capture.corrections", "on").unwrap();
        assert_eq!(store.propose_corrections(&id, said).unwrap(), 1);
        assert!(
            store.brief_nodes(&id).unwrap().is_empty(),
            "already believed"
        );
        assert_eq!(store.all_nodes(&id).unwrap().len(), 1);
    }
}

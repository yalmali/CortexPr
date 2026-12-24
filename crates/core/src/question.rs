//! What kind of answer a query asks for, from a short word list in Turkish and
//! English. It only reorders results that already match; it never adds or
//! removes one.

use crate::model::NodeKind;
use crate::skill_route::fold_ascii;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Question {
    Why,
    Where,
    Callers,
    Broken,
    Left,
}

/// Whole words, or word starts when they end in `*` (Turkish suffixes).
const RULES: &[(Question, &[&str])] = &[
    (
        Question::Callers,
        &[
            "who calls",
            "callers",
            "called from",
            "used by",
            "who uses",
            "where is * used",
            "usages",
            "impact of",
            "what breaks",
            "kim cagir*",
            "nereden cagr*",
            "nerede kullanil*",
            "nerelerde kullanil*",
            "neyi etkile*",
            "neler etkilen*",
            "neler bozul*",
        ],
    ),
    (
        Question::Broken,
        &[
            "not working",
            "doesn t work",
            "why does * fail",
            "fails",
            "broken",
            "crash*",
            "calismiyor*",
            "bozuk*",
            "patliyor*",
            "hata veriyor*",
            "cokuyor*",
        ],
    ),
    (
        Question::Left,
        &[
            "what is left",
            "what s left",
            "remaining",
            "next step",
            "next steps",
            "where did we stop",
            "nerede kaldik",
            "kalan is*",
            "ne kaldi",
            "neler kaldi",
            "siradaki*",
        ],
    ),
    (
        Question::Why,
        &[
            "why",
            "reason",
            "rationale",
            "how come",
            "neden",
            "niye",
            "nicin",
            "sebebi",
            "gerekce*",
        ],
    ),
    (
        Question::Where,
        &[
            "where",
            "which file",
            "which files",
            "nerede",
            "neresi*",
            "nereye",
            "hangi dosya*",
        ],
    ),
];

pub(crate) fn classify(query: &str) -> Option<Question> {
    let words: Vec<String> = fold_ascii(query)
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .take(60)
        .map(str::to_string)
        .collect();
    let matches = |pattern: &str| {
        let parts: Vec<&str> = pattern.split(' ').collect();
        words.windows(parts.len()).any(|w| {
            parts
                .iter()
                .zip(w)
                .all(|(p, word)| match p.strip_suffix('*') {
                    Some(start) => word.starts_with(start),
                    None => word == p,
                })
        })
    };
    RULES
        .iter()
        .find(|(_, patterns)| patterns.iter().any(|p| matches(p)))
        .map(|(q, _)| *q)
}

impl Question {
    /// Kinds of memory that answer it.
    pub(crate) fn answered_by(self, kind: NodeKind) -> bool {
        use NodeKind::*;
        match self {
            Question::Why => matches!(kind, Decision | DeadEnd),
            Question::Where => matches!(kind, Fact | File | Symbol),
            Question::Broken => matches!(kind, DeadEnd),
            Question::Left => matches!(kind, Task),
            Question::Callers => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_in_both_languages() {
        for (query, want) in [
            ("why did we pick sqlite", Some(Question::Why)),
            ("neden sqlite seçtik", Some(Question::Why)),
            ("token yenileme nerede yapılıyor", Some(Question::Where)),
            ("load_config nerede kullanılıyor", Some(Question::Callers)),
            ("who calls load_config", Some(Question::Callers)),
            ("where is load_config used", Some(Question::Callers)),
            ("giriş ekranı çalışmıyor", Some(Question::Broken)),
            ("en son nerede kaldık", Some(Question::Left)),
            ("add a dark theme", None),
            ("somewhere over", None),
            ("", None),
        ] {
            assert_eq!(classify(query), want, "{query}");
        }
    }
}

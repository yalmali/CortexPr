//! Every text of the window, in English and Turkish. `{0}` and `{1}` stand
//! for what is filled in.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

type Texts = HashMap<String, String>;

static TURKISH: AtomicBool = AtomicBool::new(false);
static TEXTS: LazyLock<[Texts; 2]> = LazyLock::new(|| {
    [
        include_str!("../words/en.json"),
        include_str!("../words/tr.json"),
    ]
    .map(|file| serde_json::from_str(file).expect("the files of words are tested"))
});

pub fn is_turkish() -> bool {
    TURKISH.load(Ordering::Relaxed)
}

pub fn use_turkish(on: bool) {
    TURKISH.store(on, Ordering::Relaxed);
}

/// Name of the language as the server wants it.
pub fn language() -> &'static str {
    if is_turkish() { "tr" } else { "en" }
}

pub fn find(key: &str) -> Option<&'static str> {
    TEXTS[usize::from(is_turkish())]
        .get(key)
        .map(String::as_str)
}

pub fn t(key: &str) -> &'static str {
    find(key).unwrap_or_else(|| {
        debug_assert!(false, "no text for {key}");
        "…"
    })
}

/// A text of a group, as `sorts.name`; for one that is not known, the plain
/// word that the server sent.
pub fn named(group: &str, word: &str) -> String {
    find(&format!("{group}.{word}")).map_or_else(|| word.to_string(), str::to_string)
}

/// `{0}` is a value; `{0|file|files}` picks the word for one or for many.
fn fill(text: &str, values: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    // In one pass: a value that has `{1}` in it is left as it is.
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some((inner, after)) = rest[1..].split_once('}') else {
            break;
        };
        let mut parts = inner.split('|');
        let number = parts.next().and_then(|n| n.parse::<usize>().ok());
        let Some(value) = number.and_then(|n| values.get(n)) else {
            out.push('{');
            rest = &rest[1..];
            continue;
        };
        let value = value.to_string();
        out.push_str(match (parts.next(), parts.next()) {
            (Some(one), Some(_)) if value == "1" => one,
            (Some(_), Some(many)) => many,
            _ => &value,
        });
        rest = after;
    }
    out + rest
}

pub fn tf(key: &str, values: &[&dyn Display]) -> String {
    fill(t(key), values)
}

/// Like `tf` with a number; some languages write one thing differently.
pub fn count(key: &str, n: u64) -> String {
    let one = (n == 1).then(|| find(&format!("{key}.one"))).flatten();
    fill(one.unwrap_or_else(|| t(key)), &[&number(n)])
}

/// 12.345 in Turkish, 12,345 in English.
pub fn number(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(if is_turkish() { '.' } else { ',' });
        }
        out.push(digit);
    }
    out
}

pub fn decimal(value: f64, digits: usize) -> String {
    let text = format!("{value:.digits$}");
    if is_turkish() {
        text.replace('.', ",")
    } else {
        text
    }
}

pub fn percent(share: f64) -> String {
    let n = (share * 100.0).round();
    if is_turkish() {
        format!("%{n}")
    } else {
        format!("{n}%")
    }
}

pub fn dollars(value: f64) -> String {
    let digits = if value > 0.0 && value < 1.0 { 4 } else { 2 };
    format!("${}", decimal(value, digits))
}

pub fn size(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let step = (bytes.max(1).ilog2() as usize / 10).min(units.len() - 1);
    let value = bytes as f64 / 1024f64.powi(step as i32);
    let digits = usize::from(step > 0 && value < 10.0);
    format!("{} {}", decimal(value, digits), units[step])
}

pub fn duration(seconds: u64) -> String {
    let (n, unit) = match seconds {
        0..3600 => ((seconds / 60).max(1), "minute"),
        3600..86400 => (seconds / 3600, "hour"),
        _ => (seconds / 86400, "day"),
    };
    count(&format!("units.{unit}"), n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers of the values that a text uses.
    fn placeholders(text: &str) -> Vec<&str> {
        let mut found: Vec<&str> = text
            .split('{')
            .skip(1)
            .filter_map(|part| part.split(['}', '|']).next())
            .filter(|n| n.parse::<usize>().is_ok())
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// The core has the English texts of its settings.
    const SETTING: &str = "p3.setting.";

    #[test]
    fn every_setting_has_a_turkish_text() {
        let folder = tempfile::tempdir().unwrap();
        let paths = cortex_core::CorePaths::new(folder.path());
        let store = cortex_core::Store::open(&paths).unwrap();
        let mut keys: Vec<_> = store
            .list_settings()
            .unwrap()
            .into_iter()
            .map(|s| s.key)
            .collect();
        assert!(keys.len() > 20);
        keys.push(cortex_link::settings::KEY_SETTING.into());
        for key in keys {
            for part in ["label", "desc"] {
                let key = format!("{SETTING}{key}.{part}");
                assert!(TEXTS[1].contains_key(&key), "{key}");
            }
        }
    }

    #[test]
    fn both_languages_have_the_same_texts() {
        let [en, tr] = &*TEXTS;
        for (key, text) in en {
            if let Some(other) = tr.get(key) {
                assert_eq!(placeholders(text), placeholders(other), "{key}");
            } else {
                assert!(key.ends_with(".one"), "no Turkish text for {key}");
            }
        }
        for key in tr.keys().filter(|key| !key.starts_with(SETTING)) {
            assert!(en.contains_key(key), "no English text for {key}");
        }
    }

    /// Keys stand in the code as plain texts. Those that are put together
    /// there begin with one of these.
    fn sources(folder: &std::path::Path, out: &mut String) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, out);
            } else {
                out.push_str(&std::fs::read_to_string(path).unwrap());
            }
        }
    }

    #[test]
    fn every_text_that_the_code_names_is_there() {
        let mut code = String::new();
        sources(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut code,
        );
        for call in ["t(\"", "tf(\"", "count(\""] {
            for (at, _) in code.match_indices(call) {
                // Not the end of another name, as in `text("name")`.
                let before = code[..at].chars().next_back();
                if before.is_some_and(|c| c.is_alphanumeric() || "_.".contains(c)) {
                    continue;
                }
                let key = code[at + call.len()..].split('"').next().unwrap();
                assert!(TEXTS[0].contains_key(key), "no text for {key}");
            }
        }
        // Groups of texts whose names the code puts together: `named("kind",` and the
        // list of groups of problems.
        let mut groups: Vec<String> = Vec::new();
        for (at, call) in code.match_indices("named(") {
            let name = code[at + call.len()..].trim_start().strip_prefix('"');
            groups.extend(
                name.and_then(|n| n.split_once('"'))
                    .map(|n| n.0.to_owned() + "."),
            );
        }
        let problems = code.split('"').filter(|word| word.ends_with("Errors"));
        groups.extend(problems.map(|word| format!("{word}.")));
        let is_named = |key: &str| code.contains(&format!("\"{key}\""));
        // `"months.{month}"` names every text that begins so, `"{key}One"` every
        // one whose beginning stands somewhere else.
        let composed: Vec<(&str, &str)> = code
            .split('"')
            .filter_map(|word| Some((word.split_once('{')?.0, word.rsplit_once('}')?.1)))
            .filter(|(start, end)| start.contains('.') || (start.is_empty() && !end.is_empty()))
            .collect();
        let is_composed = |key: &str| {
            composed.iter().any(|(start, end)| {
                let rest = key.strip_prefix(start).and_then(|r| r.strip_suffix(end));
                rest.is_some_and(|r| !start.is_empty() || is_named(r))
            })
        };
        let unused: Vec<&String> = TEXTS[0]
            .keys()
            .filter(|key| !groups.iter().any(|g| key.starts_with(g)))
            .filter(|key| !is_named(key.trim_end_matches(".one")))
            .filter(|key| !is_composed(key))
            .collect();
        assert!(unused.is_empty(), "nothing uses {unused:?}");
    }

    #[test]
    fn values_are_filled_in_once() {
        assert_eq!(fill("{0} of {1} {x}", &[&"{1}", &2]), "{1} of 2 {x}");
        assert_eq!(fill("şu {0}", &[]), "şu {0}");
        assert_eq!(fill("{0} {0|file|files}", &[&1]), "1 file");
        assert_eq!(fill("{0} {0|file|files}.", &[&2]), "2 files.");
        assert_eq!(number(1_234_567), "1,234,567");
        assert_eq!(size(1536), "1.5 KB");
    }
}

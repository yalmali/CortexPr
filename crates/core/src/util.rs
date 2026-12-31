use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Convert Unix epoch milliseconds to a UTC RFC 3339 timestamp (seconds
/// precision) without pulling a date-time crate into the core.
pub fn iso_from_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = sod / 3600;
    let minute = (sod % 3600) / 60;
    let second = sod % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Howard Hinnant's civil-from-days algorithm (days since 1970-01-01).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

/// Milliseconds of a UTC time as programs write it: `2026-12-31T08:15:30.250Z`.
#[cfg(test)]
pub(crate) fn ms_from_iso(text: &str) -> Option<i64> {
    let part = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
    let (hour, minute, second) = (part(11, 13)?, part(14, 16)?, part(17, 19)?);
    if !text.ends_with('Z') || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // The other way round than `civil_from_days`.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year.rem_euclid(400);
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000)
}

pub fn now_iso() -> String {
    iso_from_ms(now_ms())
}

/// True when `text` looks like Turkish: it contains a Turkish-specific
/// letter (ğ ı İ ş) or distinctive Turkish function words (also matched after
/// folding Turkish diacritics, so ASCII-only typing is recognized). Shared
/// diacritics like ü/ö/ç alone do not trigger Turkish (für, français, ¿Qué?).
pub fn is_turkish_text(text: &str) -> bool {
    use_turkish_headings(text)
}

pub(crate) fn use_turkish_headings(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    if text
        .chars()
        .any(|c| matches!(c, 'ğ' | 'Ğ' | 'ı' | 'İ' | 'ş' | 'Ş'))
    {
        return true;
    }
    // Only count words bounded by separators on BOTH sides inside the string
    // (no start/end-of-string flush). Concatenating a prefix or suffix can then
    // only add bounded markers, never erase one, which keeps estimate_tokens
    // monotone under concatenation.
    let mut word = String::new();
    let mut left_sep = false;
    let mut distinctive = 0usize;
    let mut ambiguous = 0usize;
    let flush = |word: &mut String, distinctive: &mut usize, ambiguous: &mut usize| {
        if matches!(
            word.as_str(),
            "acaba"
                | "ama"
                | "ancak"
                | "artik"
                | "asla"
                | "bazi"
                | "bazen"
                | "belki"
                | "bir"
                | "biraz"
                | "bircok"
                | "biri"
                | "birkac"
                | "buna"
                | "bunda"
                | "bundan"
                | "bunlar"
                | "bunlari"
                | "bunlarin"
                | "bunun"
                | "burada"
                | "cok"
                | "cunku"
                | "daha"
                | "degil"
                | "diger"
                | "diye"
                | "gibi"
                | "hep"
                | "hepsi"
                | "hic"
                | "hicbir"
                | "icin"
                | "ile"
                | "ise"
                | "kadar"
                | "karsi"
                | "kendi"
                | "nasil"
                | "neden"
                | "nedenle"
                | "nerde"
                | "nerede"
                | "nereye"
                | "nicin"
                | "niye"
                | "olan"
                | "olarak"
                | "oldu"
                | "oldugu"
                | "olmak"
                | "olsa"
                | "olup"
                | "onlar"
                | "onu"
                | "onun"
                | "orada"
                | "oyle"
                | "sadece"
                | "sanki"
                | "senden"
                | "seni"
                | "senin"
                | "simdi"
                | "sonra"
                | "sunu"
                | "sunun"
                | "tum"
                | "uzere"
                | "ve"
                | "veya"
                | "yani"
                | "yine"
                | "yok"
                | "zaten"
        ) {
            *distinctive += 1;
        } else if matches!(
            word.as_str(),
            "ben"
                | "bile"
                | "biz"
                | "bu"
                | "hem"
                | "her"
                | "ki"
                | "mu"
                | "once"
                | "sen"
                | "siz"
                | "var"
        ) {
            *ambiguous += 1;
        }
        word.clear();
    };
    for ch in text.chars() {
        // Apostrophes stay inside a word so English contractions such as
        // "I've"/"we've" never expose a bounded Turkish "ve" marker.
        if matches!(ch, '\'' | '\u{2019}') {
            word.push('\'');
        } else if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                word.push(match lc {
                    'ç' => 'c',
                    'ğ' => 'g',
                    'ı' => 'i',
                    'ö' => 'o',
                    'ş' => 's',
                    'ü' => 'u',
                    other => other,
                });
            }
        } else {
            if !word.is_empty() && left_sep {
                flush(&mut word, &mut distinctive, &mut ambiguous);
            } else {
                word.clear();
            }
            left_sep = true;
            if distinctive >= 1 || ambiguous >= 3 {
                return true;
            }
        }
    }
    // The trailing word has no right separator, so it is intentionally not
    // counted (concatenation-safe detector).
    distinctive >= 1 || ambiguous >= 3
}

fn ceil_div(n: usize, d: usize) -> usize {
    n.div_ceil(d)
}

/// Per-character script weight in 1/12-token units. Latin/ASCII stays at
/// chars/4 (weight 3). Weights are deliberately conservative across both
/// o200k_base and cl100k_base: Cyrillic/Greek ≈0.5 tok/char, Arabic/Hebrew
/// ≈0.75, Indic/CJK/Kana/Hangul/other non-Latin ≈1 token/char. Positive
/// constant weights keep the estimate additive and monotone under concatenation.
fn script_weight_12(c: char) -> u32 {
    let cp = c as u32;
    match cp {
        0x0370..=0x03FF | 0x1F00..=0x1FFF | 0x0400..=0x052F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => {
            6
        } // Greek / Cyrillic
        0x0590..=0x05FF
        | 0x0600..=0x06FF
        | 0x0750..=0x077F
        | 0x08A0..=0x08FF
        | 0xFB1D..=0xFDFF
        | 0xFE70..=0xFEFF => 9, // Hebrew / Arabic
        _ if c.is_ascii() => 3,
        // Latin extended letters and combining marks stay on the Latin rule.
        _ if (0x00C0..=0x024F).contains(&cp) && c.is_alphabetic() => 3,
        _ if (0x1E00..=0x1EFF).contains(&cp) && c.is_alphabetic() => 3,
        _ if (0x0300..=0x036F).contains(&cp) => 3,
        // CJK, Kana, Hangul, Indic, Southeast Asian, symbols/emoji.
        _ => 12,
    }
}

/// Deterministic, dependency-free token estimate (`chars/4-tr-script@v3`).
/// English/Latin uses chars/4; detected Turkish uses at least chars/3
/// (agglutinative and denser); non-Latin scripts use conservative per-script
/// weights so CJK, Indic, Arabic/Hebrew or Cyrillic text does not silently
/// overspend the token budget. Never presented as an exact tokenizer count.
pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    // ASCII fast path: script_weight_12 = 3 for every ASCII char, so the
    // weighted result is exactly ceil(char_count / 4). But still check for
    // Turkish markers (ASCII words like "nasil") which need chars/3.
    if text.is_ascii() {
        let base = ceil_div(text.len(), 4);
        if is_turkish_text(text) {
            return base.max(ceil_div(text.len(), 3));
        }
        return base;
    }
    let units: u64 = text.chars().map(|c| u64::from(script_weight_12(c))).sum();
    let weighted = usize::try_from(units.div_ceil(12)).unwrap_or(usize::MAX);
    if is_turkish_text(text) {
        weighted.max(ceil_div(text.chars().count(), 3))
    } else {
        weighted
    }
}

/// Clamp a UTF-8 string to at most `max_chars` characters, appending an
/// ellipsis when truncated. The result never exceeds `max_chars`.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().nth(max_chars).is_none() {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

/// Truncate on a word boundary when possible. The ellipsis is included in
/// `max_chars`, so the result never exceeds the requested character budget.
pub fn truncate_words(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let budget = max_chars - 1; // reserve one character for the ellipsis
    let mut out = String::new();
    let mut out_len = 0usize;
    for word in text.split_whitespace() {
        let word_len = word.chars().count();
        let extra = word_len + usize::from(!out.is_empty());
        if out_len + extra > budget {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        out_len += extra;
    }
    if out.is_empty() {
        truncate_chars(text, max_chars)
    } else {
        out.push('…');
        out
    }
}

/// Normalize whitespace and collapse newlines; useful for compact summaries.
pub fn collapse_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Omit a title only when its visible text already starts the displayed
/// excerpt. Compare after sanitizing and clipping, never against hidden text.
pub(crate) fn append_distinct_title(out: &mut String, title: &str, excerpt: &str) {
    let prefix = title.strip_suffix('…').unwrap_or(title);
    if title.is_empty() || title == excerpt {
        return;
    }
    if !prefix.is_empty()
        && let Some(rest) = excerpt.strip_prefix(prefix)
        && (title.ends_with('…') || rest.starts_with([' ', ':', '.', ',', '!', '?', '—', '…']))
    {
        return;
    }
    out.push_str(title);
    out.push_str(" — ");
}

/// A short lowercase slug-like title, max `max_chars`.
pub fn short_title(text: &str, max_chars: usize) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    crate::util::truncate_words(&collapse_ws(line), max_chars)
}

/// True when a single relative-path component is invalid on Windows:
/// alternate data streams/drive colons, reserved characters, trailing dot or
/// space (silently normalized by Win32), or reserved device names (CON, NUL,
/// COM1.., LPT1..). Used for user-supplied file paths and checkpoint manifests.
pub fn windows_component_invalid(comp: &str) -> Option<&'static str> {
    if comp.contains(':') {
        return Some("':' is not allowed on Windows (drive/ADS)");
    }
    if comp
        .chars()
        .any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Some("Windows-reserved character in path component");
    }
    if comp.ends_with(' ') || comp.ends_with('.') {
        return Some("trailing space or dot is not allowed on Windows");
    }
    let stem = comp
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    reserved.then_some("reserved Windows device name")
}

pub fn path_to_slash(p: &std::path::Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    if let Some(rest) = s.strip_prefix("//?/UNC/") {
        format!("//{rest}")
    } else if let Some(rest) = s.strip_prefix("//?/") {
        rest.to_string()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_contractions_are_not_turkish() {
        for text in [
            "I've seen the login bug, we've fixed it.",
            "They’ve said you've got it ",
            "what've we decided about the auth token",
        ] {
            assert!(!is_turkish_text(text), "misdetected as Turkish: {text:?}");
        }
        assert!(is_turkish_text("login ve kayit akisi bozuk "));
        assert!(is_turkish_text("OpenCode'un ayarı"));
    }

    #[test]
    fn english_words_that_look_turkish_do_not_trigger_the_denser_budget() {
        let en = "This is her once chance";
        assert!(!is_turkish_text(en));
        assert_eq!(estimate_tokens(en), ceil_div(en.len(), 4));
    }

    #[test]
    fn truncation_never_exceeds_the_character_budget() {
        for max in 0..12usize {
            for text in [
                "",
                "abc",
                "hello world again",
                "çok daha uzun bir Türkçe başlık burada",
                "supercalifragilisticexpialidocious",
            ] {
                let c = truncate_chars(text, max);
                let w = truncate_words(text, max);
                assert!(
                    c.chars().count() <= max,
                    "truncate_chars({text:?}, {max}) -> {c:?}"
                );
                assert!(
                    w.chars().count() <= max,
                    "truncate_words({text:?}, {max}) -> {w:?}"
                );
            }
        }
        assert_eq!(truncate_chars("abc", 0), "");
        assert_eq!(truncate_words("abc", 0), "");
    }

    #[test]
    fn truncate_words_reserves_room_for_the_ellipsis() {
        assert_eq!(truncate_words("ab cd ef", 5), "ab…");
        assert_eq!(truncate_words("ab cd ef", 6), "ab cd…");
    }

    #[test]
    fn windows_component_rules_reject_ads_reserved_and_trailing_chars() {
        for bad in [
            "foo:stream",
            "CON",
            "con.txt",
            "NUL",
            "COM1",
            "lpt9.log",
            "a<b",
            "a|b",
            "trailing.",
            "trailing ",
            "ctrl\u{0007}",
        ] {
            assert!(
                crate::util::windows_component_invalid(bad).is_some(),
                "{bad:?} should be rejected on Windows"
            );
        }
        assert!(crate::util::windows_component_invalid("src").is_none());
        assert!(crate::util::windows_component_invalid("main.rs").is_none());
        assert!(crate::util::windows_component_invalid("console.txt").is_none());
    }

    #[test]
    fn path_to_slash_normalizes_windows_separators_and_prefixes() {
        assert_eq!(
            path_to_slash(std::path::Path::new("src\\a\\b.rs")),
            "src/a/b.rs"
        );
        assert_eq!(
            path_to_slash(std::path::Path::new("src/a/b.rs")),
            "src/a/b.rs"
        );
    }

    #[test]
    fn a_written_time_is_read_back() {
        for ms in [0, 951_782_400_000, 1_798_704_930_000, 4_102_444_799_000] {
            assert_eq!(ms_from_iso(&iso_from_ms(ms)), Some(ms));
        }
        assert_eq!(ms_from_iso("1970-01-01T00:00:01.750Z"), Some(1000));
        for wrong in [
            "",
            "2026-13-01T00:00:00Z",
            "2026-12-01 yesterday",
            "ışşşşşşşşşşşşşşZ",
        ] {
            assert_eq!(ms_from_iso(wrong), None);
        }
    }

    #[test]
    fn iso_from_ms_handles_epoch_and_leap_day() {
        assert_eq!(iso_from_ms(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_from_ms(1_709_164_800_000), "2024-02-29T00:00:00Z");
        assert_eq!(iso_from_ms(-1), "1969-12-31T23:59:59Z");
    }

    #[test]
    fn turkish_text_is_detected_and_estimated_denser_than_english() {
        for tr in [
            "Kullanıcı tercihleri arayüzü dili",
            "SQLite WAL modu eşzamanlı okuyuculara izin verir",
            "Bu karar yerel veritabanı için kabul edildi",
            "SQLite WAL modu nasil calisir ve neden onemli",
            "bugun hava cok guzel",
        ] {
            assert!(is_turkish_text(tr), "must detect Turkish: {tr}");
        }
        for en in [
            "SQLite WAL mode enables concurrent readers",
            "var x = 1; let y = 2;",
            "de facto standard behavior",
            "User preferences interface language",
            "Las preferencias de usuario se guardan en una base de datos SQLite local e incluyen un tema oscuro para el panel.",
            "Les préférences utilisateur sont stockées dans une base de données SQLite locale.",
            "Benutzereinstellungen werden in einer lokalen SQLite-Datenbank gespeichert und umfassen ein dunkles Design für das Dashboard.",
            "As preferências do usuário são armazenadas em um banco de dados SQLite local.",
            "",
        ] {
            assert!(!is_turkish_text(en), "must not detect Turkish: {en}");
        }
        let tr = "Kullanıcı tercihleri arayüzü dili";
        let tr_chars = tr.chars().count();
        assert_eq!(estimate_tokens(tr), ceil_div(tr_chars, 3));
        assert!(estimate_tokens(tr) > ceil_div(tr_chars, 4));
        let ascii = "abcdefghijklmnopqrstuvwxyz0123456789";
        assert_eq!(estimate_tokens(ascii), ceil_div(ascii.len(), 4));
        // ASCII Turkish markers follow the same denser budget.
        let tr_ascii = "SQLite WAL modu nasil calisir";
        assert_eq!(
            estimate_tokens(tr_ascii),
            ceil_div(tr_ascii.chars().count(), 3)
        );
    }

    #[test]
    fn script_weights_keep_dense_scripts_inside_the_budget() {
        // English/ASCII is unchanged at chars/4.
        let en = "abcdefghijklmnopqrstuvwxyz0123456789";
        assert_eq!(estimate_tokens(en), ceil_div(en.len(), 4));
        // Same character count: CJK/Japanese/Korean/Arabic/Hindi/Cyrillic
        // must not be charged like sparse ASCII prose.
        let jp = "ユーザー設定はローカルのSQLiteデータベースに保存され、ダークテーマが含まれます。";
        let zh = "用户偏好设置存储在本地 SQLite 数据库中，并包含用于仪表板的深色主题。";
        let ko = "사용자 기본 설정은 로컬 SQLite 데이터베이스에 저장되며 어두운 테마가 포함됩니다.";
        let ru = "Пользовательские настройки хранятся в локальной базе данных SQLite.";
        let ar = "يتم تخزين تفضيلات المستخدم في قاعدة بيانات SQLite محلية.";
        let hi = "उपयोगकर्ता प्राथमिकताएँ स्थानीय SQLite डेटाबेस में संग्रहीत की जाती हैं।";
        for (name, text) in [
            ("jp", jp),
            ("zh", zh),
            ("ko", ko),
            ("ru", ru),
            ("ar", ar),
            ("hi", hi),
        ] {
            let chars = text.chars().count();
            assert!(
                estimate_tokens(text) > ceil_div(chars, 4),
                "{name}: dense script under-estimated"
            );
            assert!(!is_turkish_text(text), "{name} misdetected as Turkish");
        }
        assert!(estimate_tokens(jp) >= ceil_div(jp.chars().count(), 2));
        assert!(estimate_tokens(zh) >= ceil_div(zh.chars().count(), 2));
        // Shared Latin diacritics alone stay on the Latin rule (not Turkish).
        let de = "Für die Benutzereinstellungen gilt das dunkle Design.";
        assert!(!is_turkish_text(de));
        assert!(estimate_tokens(de) >= ceil_div(de.chars().count(), 4));
        // Turkish words with only shared diacritics are still recognized via
        // folded function words.
        assert!(is_turkish_text("Görev çok önemli"));
        assert!(is_turkish_text("Sözleşme güncellendi"));
        // Mixed script text adds weights rather than switching to a cheaper
        // whole-string rule; monotonicity on prefix+suffix holds.
        let mixed = format!("{en}{jp}{ar}{ru}{hi}");
        assert!(estimate_tokens(&mixed) > estimate_tokens(jp));
    }

    #[test]
    fn estimator_is_monotone_on_boundary_counterexamples() {
        // Concatenation must never erase a Turkish marker or lower the
        // estimate at word boundaries (old detector flushed end-of-string).
        let samples = [
            "aaaaaaaaaa bu de",
            "Derlem o configurar el modo wal de sqlite para lectores concurrentes",
            "SQLite WAL modu nasil calisir",
            "Kullanicı tercihleri",
            "Görev çok",
            "önemli",
            "für die",
            "français",
            "Las preferencias de usuario",
            "日本語のテキスト",
            "نص عربي",
            "русский текст",
            "हिन्दी पाठ",
        ];
        for a in samples {
            for b in samples {
                let joined = format!("{a}{b}");
                assert!(
                    estimate_tokens(&joined) >= estimate_tokens(a),
                    "prefix monotonicity: {a:?} + {b:?}"
                );
                assert!(
                    estimate_tokens(&joined) >= estimate_tokens(b),
                    "suffix monotonicity: {a:?} + {b:?}"
                );
            }
        }
    }
}

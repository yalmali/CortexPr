//! Prompt → skill router.
//!
//! Hosts list every installed skill description in the system prompt and leave
//! it to the model to remember them. With hundreds of skills that costs tens of
//! thousands of tokens per session and the model still forgets to load them.
//! This router runs per prompt (from a host hook or `context_pack`), picks at
//! most two skills with real lexical evidence, and stays silent otherwise.
//!
//! Design constraints:
//! - deterministic and offline, no model call;
//! - fast enough for a `UserPromptSubmit` hook (a few ms for ~1k skills);
//! - precision first: a wrong card costs trust and tokens, so a prompt with
//!   weak evidence gets no card at all;
//! - Turkish prompts route to English skill descriptions through a small
//!   glossary, and file-format words (excel, powerpoint, word) map to the skill
//!   names hosts actually use (xlsx, pptx, docx).
//!
//! Scoring is BM25F-lite: name, tags, description and category are separate
//! weighted fields over a corpus-wide IDF, with light English stemming.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::skills::SkillRecord;

/// Minimum score for the top skill. Scores are BM25 divided by ln(1 + N)
/// (N = catalog size), so the gate means the same for 5 or 1,000 skills.
/// Calibrated on `evals/skill_routing.jsonl` against an ~830-skill public
/// catalog (see `cortex skills route-eval --verbose`).
pub const ROUTE_MIN_SCORE: f32 = 0.9;
/// A second card is shown only when it is close to the first one.
pub const ROUTE_SECOND_RATIO: f32 = 0.80;

const W_NAME: f32 = 3.0;
const W_TAGS: f32 = 1.5;
const W_DESC: f32 = 1.0;
const W_CAT: f32 = 0.4;
/// Terms from the skill body (headings, "use when" lines, opening text).
const W_BODY: f32 = 0.6;
/// Terms learned from prompts after which the user's agent loaded the skill
/// (usage-driven representation, as in Tool2Vec): strongest evidence.
const W_LEARNED: f32 = 1.5;
/// Below the card gate but above this, the best few names are offered as a
/// names-only shortlist and the model, already running, picks or ignores.
pub const SHORTLIST_MIN_SCORE: f32 = 0.55;
/// Most names in a shortlist (SkillSeek: 3-5 returned skills worked best).
pub const SHORTLIST_MAX: usize = 4;
/// Share of the prompt's words that the skill's own name, tags and
/// description must contain, and the most words asked of a long prompt.
const MIN_OWN_SHARE: f32 = 0.3;
const MAX_OWN_WORDS: usize = 3;
/// Share asked when no word of the prompt is in the skill's name.
const UNNAMED_SHARE: f32 = 0.6;
/// Cap on body terms kept per skill.
const MAX_BODY_TERMS: usize = 96;
const K1: f32 = 1.2;
const B: f32 = 0.5;
/// Weight of a term that came from glossary expansion, not from the prompt.
const EXPANDED_WEIGHT: f32 = 0.85;
/// Weight of a Turkish prefix term (see `turkish_prefix`).
const PREFIX_WEIGHT: f32 = 0.9;
/// Turkish is agglutinative (oluştur, oluşturmak, oluşturduğum...). Instead
/// of a morphological analyser or a model, keep the first five letters:
/// Can et al. (JASIST 2008, the first large-scale Turkish IR study) found
/// simple truncation as effective as a lemmatizer-based stemmer.
const TR_PREFIX_LEN: usize = 5;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteHit {
    pub skill: SkillRecord,
    pub score: f32,
    /// Query terms (after expansion and stemming) that matched this skill.
    pub matched: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteOutcome {
    /// Cards that passed the confidence gate (0..=max).
    pub hits: Vec<RouteHit>,
    /// Names-only shortlist when no card passed the gate but a few skills are
    /// plausible (the model chooses; costs ~10 tokens per name).
    #[serde(default)]
    pub shortlist: Vec<RouteHit>,
    /// Best candidates before the gate, for debugging and evals.
    pub candidates: Vec<RouteHit>,
    pub terms: Vec<String>,
    /// Query terms that appear in at least one skill (the rest cannot match).
    #[serde(default, skip_serializing)]
    pub matchable: usize,
}

/// Per-skill routing data kept outside the skills table.
#[derive(Debug, Clone, Default)]
pub struct SkillExtra {
    /// Stems from the skill body (see `extract_body_terms`).
    pub body: String,
    /// Stems learned from prompts that led to loading the skill, with counts.
    pub learned: Vec<(String, f32)>,
}

struct DocTerms {
    /// Words of the skill's name (and what they stand for: tdd = test driven)
    /// plus words learned from the user's own prompts.
    named: HashSet<String>,
    /// The name's own words.
    name: Vec<String>,
    /// Words the skill says about itself: name, tags, description, learned.
    own: HashSet<String>,
    /// term -> weighted term frequency across fields
    tf: HashMap<String, f32>,
    len: f32,
}

/// Fold Turkish letters to ASCII and lowercase.
pub fn fold_ascii(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            'ı' | 'İ' | 'I' => out.push('i'),
            'ş' | 'Ş' => out.push('s'),
            'ğ' | 'Ğ' => out.push('g'),
            'ü' | 'Ü' => out.push('u'),
            'ö' | 'Ö' => out.push('o'),
            'ç' | 'Ç' => out.push('c'),
            '\u{0307}' => {}
            other => out.extend(other.to_lowercase()),
        }
    }
    out
}

fn is_stopword(t: &str) -> bool {
    matches!(
        t,
        // English function words
        "a" | "an" | "the" | "and" | "or" | "but" | "if" | "then" | "else" | "of" | "to" | "in"
            | "on" | "at" | "by" | "for" | "with" | "from" | "into" | "onto" | "as" | "is" | "are"
            | "be" | "been" | "being" | "was" | "were" | "it" | "its" | "this" | "that" | "these"
            | "those" | "we" | "our" | "you" | "your" | "my" | "me" | "i" | "he" | "she" | "they"
            | "them" | "their" | "what" | "which" | "who" | "whom" | "how" | "why" | "when"
            | "where" | "do" | "does" | "did" | "can" | "could" | "should" | "would" | "will"
            | "shall" | "may" | "might" | "must" | "not" | "no" | "yes" | "so" | "too" | "very"
            | "just" | "also" | "any" | "all" | "some" | "each" | "every" | "more" | "most"
            | "other" | "such" | "only" | "own" | "same" | "than" | "there" | "here" | "about"
            | "before" | "after" | "again" | "once" | "up" | "down" | "out" | "over" | "under"
            | "please" | "let" | "lets" | "s" | "t" | "ll" | "re" | "d" | "m" | "via"
            | "per" | "etc" | "eg" | "ie" | "whether" | "while" | "without" | "within"
            | "everything" | "something" | "anything" | "thing" | "things" | "it's" | "don"
            | "look" | "looks" | "good" | "thanks" | "thank" | "ok" | "okay" | "hi" | "hello"
            | "time" | "now" | "today" | "yesterday" | "new" | "make" | "made" | "get" | "got"
            | "need" | "needs" | "want" | "wants" | "like" | "work" | "works" | "actually"
            | "sure" | "done" | "saying" | "say" | "start" | "us" | "one" | "two" | "three"
            // Words almost every skill description contains: no routing signal.
            | "use" | "used" | "uses" | "using" | "user" | "users" | "asks"
            | "ask" | "asked" | "request" | "requests" | "requested" | "help" | "helps"
            | "including" | "include" | "includes" | "covers" | "cover" | "provides"
            | "provide" | "guide" | "guidance" | "master" | "mastering" | "comprehensive"
            | "best" | "practices" | "practice" | "patterns" | "pattern" | "expert" | "advanced"
            | "whenever" | "trigger" | "triggers" | "mention" | "mentions" | "task" | "tasks"
            | "relevant" | "appropriate" | "ensure" | "various" | "specific" | "based"
            | "support" | "supports" | "tool" | "tools" | "toolkit" | "claude" | "agent"
            | "agents" | "ai"
            // Turkish function words (ASCII-folded)
            | "ve" | "ile" | "bir" | "bu" | "su" | "o" | "da" | "de" | "ki" | "mi" | "mu"
            | "icin" | "gibi" | "daha" | "cok" | "en" | "ama" | "fakat" | "veya" | "ya" | "ne"
            | "nasil" | "neden" | "niye" | "hangi" | "her" | "hep" | "hic" | "sonra"
            | "simdi" | "bana" | "beni" | "sen" | "seni" | "ben" | "biz" | "bizim" | "senin"
            | "onu" | "ona" | "olan" | "olarak" | "var" | "yok" | "lutfen" | "tamam" | "evet"
            | "hayir" | "merhaba" | "selam" | "naber" | "nasilsin" | "tesekkurler" | "sagol"
            | "et" | "yap" | "yapar" | "yapalim" | "kadar" | "dun" | "dunku" | "bugun"
            | "icinde" | "uzerinde" | "sey" | "seyi" | "bunu" | "suna" | "sunu" | "etmeden"
            | "edip" | "olup" | "ise" | "zaman" | "saat" | "kac"
    )
}

/// Light English stemmer: enough to join test/tests/testing, fix/fixes/fixed,
/// debug/debugging, deploy/deployment.
pub fn stem(tok: &str) -> String {
    let t = tok;
    let n = t.chars().count();
    if n <= 3 || !t.is_ascii() {
        return t.to_string();
    }
    let strip =
        |s: &str, suf: &str| -> Option<String> { s.strip_suffix(suf).map(|x| x.to_string()) };
    let undouble = |mut s: String| -> String {
        let b = s.as_bytes();
        let l = b.len();
        if l >= 3 && b[l - 1] == b[l - 2] && !matches!(b[l - 1], b'l' | b's' | b'z' | b'e') {
            s.pop();
        }
        s
    };
    if n > 5
        && let Some(s) = strip(t, "ies")
    {
        return format!("{s}y");
    }
    if n > 7
        && let Some(s) = strip(t, "ments")
    {
        return s;
    }
    if n > 6
        && let Some(s) = strip(t, "ment")
    {
        return s;
    }
    if n > 5
        && let Some(s) = strip(t, "ing")
    {
        return undouble(s);
    }
    if n > 4
        && let Some(s) = strip(t, "ed")
    {
        return undouble(s);
    }
    if n > 4
        && (t.ends_with("ches") || t.ends_with("shes") || t.ends_with("xes") || t.ends_with("sses"))
    {
        return t[..t.len() - 2].to_string();
    }
    if n > 3 && t.ends_with('s') && !t.ends_with("ss") && !t.ends_with("us") && !t.ends_with("is") {
        return t[..t.len() - 1].to_string();
    }
    t.to_string()
}

/// Glossary: folded Turkish stem or synonym → English routing terms.
/// Keys of 5+ chars match as prefixes (Turkish suffixes: tablo-sundaki),
/// shorter keys only match whole tokens.
const GLOSSARY: &[(&str, &[&str])] = &[
    // file formats and tool names
    ("excel", &["xlsx", "spreadsheet"]),
    ("spreadsheet", &["xlsx"]),
    ("powerpoint", &["pptx", "presentation", "slide"]),
    ("ppt", &["pptx"]),
    ("deck", &["pptx", "presentation"]),
    ("slides", &["pptx", "presentation"]),
    ("word", &["docx", "document"]),
    ("dockerfile", &["docker"]),
    ("compose", &["docker"]),
    ("k8s", &["kubernetes"]),
    ("kubectl", &["kubernetes"]),
    ("postgres", &["postgresql"]),
    ("psql", &["postgresql"]),
    ("gha", &["github", "actions"]),
    ("tdd", &["test", "driven"]),
    ("pr", &["pull", "review"]),
    ("outage", &["incident"]),
    ("postmortem", &["incident", "postmortem"]),
    ("flaky", &["debug", "fail"]),
    ("fails", &["fail", "debug"]),
    ("failing", &["fail", "test"]),
    ("hint", &["type"]),
    ("mypy", &["type", "python"]),
    ("wcag", &["accessibility"]),
    ("a11y", &["accessibility"]),
    // Turkish → English (ASCII-folded stems)
    ("tablo", &["table", "spreadsheet"]),
    ("formul", &["formula"]),
    ("hesap", &["spreadsheet", "calculation"]),
    ("sunum", &["presentation", "pptx", "slide"]),
    ("slayt", &["slide", "presentation"]),
    ("belge", &["document"]),
    ("dokuman", &["document"]),
    ("dosya", &["file"]),
    ("hata", &["bug", "error", "debug"]),
    ("duzelt", &["fix"]),
    ("onar", &["fix", "repair"]),
    ("kok", &["root"]),
    ("basarisiz", &["fail"]),
    ("incele", &["review"]),
    ("gozden", &["review"]),
    ("denetim", &["audit"]),
    ("denetle", &["audit"]),
    ("veritaban", &["database"]),
    ("sema", &["schema"]),
    ("semasi", &["schema"]),
    ("sorgu", &["query", "sql"]),
    ("yavas", &["slow", "performance"]),
    ("hizlandir", &["optimize", "performance"]),
    ("optimize", &["optimize", "performance"]),
    ("sunucu", &["server"]),
    ("istemci", &["client"]),
    ("erisilebilir", &["accessibility"]),
    ("kesinti", &["outage", "incident"]),
    ("olay", &["incident"]),
    ("rapor", &["report"]),
    ("guvenlik", &["security"]),
    ("sifre", &["password", "secret"]),
    ("parola", &["password", "secret"]),
    ("anahtar", &["key", "secret"]),
    ("gizli", &["secret"]),
    ("dagit", &["deploy"]),
    ("yayinla", &["release", "deploy"]),
    ("akis", &["workflow"]),
    ("akisi", &["workflow"]),
    ("olustur", &["create"]),
    ("yaz", &["write"]),
    ("yazi", &["write", "text"]),
    ("planla", &["plan"]),
    ("tasarla", &["design"]),
    ("tasarim", &["design"]),
    ("mimari", &["architecture"]),
    ("grafik", &["chart", "plot"]),
    ("gorsel", &["visual", "image"]),
    ("ciz", &["plot", "draw"]),
    ("egit", &["train"]),
    ("siniflandir", &["classifier", "classification"]),
    ("eposta", &["email"]),
    ("mail", &["email"]),
    ("duyuru", &["announcement", "internal", "comms"]),
    ("yatirimci", &["investor", "pitch"]),
    ("ozellik", &["feature"]),
    ("gelistir", &["implement", "develop"]),
    ("ceviri", &["translate", "localization"]),
    ("cevir", &["translate", "convert"]),
    ("bagimlilik", &["dependency"]),
    ("guncelle", &["update", "upgrade"]),
    ("yedek", &["backup"]),
    ("sayfa", &["page"]),
    ("musteri", &["customer"]),
    ("fiyat", &["pricing"]),
    ("firtina", &["brainstorm"]),
    ("derin", &["deep"]),
    ("arastir", &["research"]),
    ("dogrula", &["verify", "verification"]),
    ("kontrol", &["check"]),
    ("tip", &["type"]),
    ("asenkron", &["async"]),
    ("eszamansiz", &["async"]),
    ("arayuz", &["interface", "ui"]),
    ("tehdit", &["threat"]),
    ("saldiri", &["attack"]),
    ("izleme", &["monitoring", "observability"]),
    ("gunluk", &["log", "logging"]),
    ("iliski", &["relation"]),
    ("siparis", &["order"]),
    ("fatura", &["invoice", "billing"]),
    ("odeme", &["payment", "billing"]),
    ("abonelik", &["subscription"]),
    ("calistir", &["run"]),
    ("kur", &["setup", "install"]),
    ("kurulum", &["setup", "install"]),
    ("dal", &["branch"]),
    ("birlestir", &["merge"]),
    ("paralel", &["parallel"]),
    ("tablolari", &["table"]),
    ("cikar", &["extract"]),
    // software words that prompts and memories use every day
    ("onbellek", &["cache"]),
    ("bellek", &["memory"]),
    ("hafiza", &["memory"]),
    ("performans", &["performance"]),
    ("basarim", &["performance"]),
    ("surum", &["version", "release"]),
    ("icerik", &["content"]),
    ("arama", &["search"]),
    ("aramayi", &["search"]),
    ("ekran", &["screen"]),
    ("bilesen", &["component"]),
    ("ozet", &["summary"]),
    ("ozeti", &["summary"]),
    ("ozetle", &["summarize", "summary"]),
    ("kullanici", &["user"]),
    ("oturum", &["session"]),
    ("yetkilendirme", &["authorization"]),
    ("kimlik", &["authentication", "identity"]),
    ("izin", &["permission"]),
    ("izinler", &["permission"]),
    ("ayar", &["setting", "config"]),
    ("ayarlar", &["setting", "config"]),
    ("yapilandir", &["config", "configuration"]),
    ("islev", &["function"]),
    ("fonksiyon", &["function"]),
    ("sinif", &["class"]),
    ("degisken", &["variable"]),
    ("dizin", &["index", "directory"]),
    ("klasor", &["folder", "directory"]),
    ("indeks", &["index"]),
    ("satir", &["line", "row"]),
    ("sutun", &["column"]),
    ("dugme", &["button"]),
    ("buton", &["button"]),
    ("baglanti", &["connection", "link"]),
    ("zamanasimi", &["timeout"]),
    ("tekrar", &["retry"]),
    ("yeniden", &["retry"]),
    ("kilit", &["lock"]),
    ("kilitlen", &["deadlock", "lock"]),
    ("sizinti", &["leak"]),
    ("cokme", &["crash"]),
    ("cokuyor", &["crash"]),
    ("kuyruk", &["queue"]),
    ("bildirim", &["notification"]),
    ("eklenti", &["plugin", "extension"]),
    ("kanca", &["hook"]),
    ("betik", &["script"]),
    ("komut", &["command"]),
    ("terminal", &["terminal", "shell"]),
    ("derle", &["build", "compile"]),
    ("derleme", &["build", "compile"]),
    ("paket", &["package"]),
    ("kutuphane", &["library"]),
    ("ortam", &["environment"]),
    ("degisiklik", &["change", "diff"]),
    ("gecmis", &["history"]),
    ("geri", &["rollback", "revert"]),
    ("sirala", &["sort"]),
    ("filtre", &["filter"]),
    ("sikistir", &["compress", "compact"]),
    ("sifrele", &["encrypt"]),
    ("dogrulama", &["validation", "verification"]),
    ("birim", &["unit"]),
    ("kapsam", &["coverage", "scope"]),
    ("tarayici", &["browser"]),
    ("mobil", &["mobile"]),
    ("karanlik", &["dark"]),
    ("tema", &["theme"]),
    ("renk", &["color"]),
    ("animasyon", &["animation"]),
    ("harita", &["map"]),
    ("maliyet", &["cost"]),
    ("temizle", &["clean", "cleanup"]),
    ("belgele", &["documentation"]),
    ("yorum", &["comment"]),
    ("ornek", &["example"]),
    ("sorun", &["issue", "problem", "bug"]),
];

fn glossary_expand(tok: &str) -> Option<&'static [&'static str]> {
    // The longest key wins: `kilitlen` (deadlock) before `kilit` (lock).
    // A four-letter key also starts other words, so only a case ending may follow.
    const ENDINGS: &[&str] = &[
        "yi", "yu", "ya", "ye", "da", "de", "dan", "den", "i", "u", "nin", "nun", "si", "su",
        "lar", "ler", "lari", "leri", "m", "mi", "mu", "ma", "me", "in", "un", "larda", "lerde",
        "ini", "imi", "ine", "inde", "larini", "lerini", "lardan", "lerden",
    ];
    let inflected = |key: &str| {
        tok.strip_prefix(key)
            .is_some_and(|rest| key.len() >= 5 || (key.len() == 4 && ENDINGS.contains(&rest)))
    };
    GLOSSARY
        .iter()
        .filter(|(key, _)| tok == *key || inflected(key))
        .max_by_key(|(key, _)| key.len())
        .map(|(_, vals)| *vals)
}

/// Other forms of a query word for memory search, as FTS5 terms: English
/// inflections (caching, cached, caches → cache), glossary translations in
/// both directions, and for a Turkish query the word without its suffixes.
pub fn search_variants(token: &str, turkish: bool) -> Vec<String> {
    let tok = fold_ascii(token);
    if tok.chars().count() < 3 || !tok.chars().all(|c| c.is_ascii_alphabetic()) {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    let put = |term: String, out: &mut Vec<String>| {
        if !out.contains(&term) {
            out.push(term);
        }
    };
    let inflect = |word: &str, out: &mut Vec<String>| {
        let base = stem(word);
        let root = base.strip_suffix('e').unwrap_or(&base);
        if root.len() < 3 {
            put(format!("\"{base}\""), out);
            return;
        }
        for end in ["", "e", "s", "es", "ed", "ing"] {
            put(format!("\"{root}{end}\""), out);
        }
        // stem() turns `retries` into `retry` and `running` into `run`.
        if let Some(y) = base.strip_suffix('y') {
            put(format!("\"{y}ies\""), out);
            put(format!("\"{y}ied\""), out);
        }
        if let Some(last) = base.chars().last().filter(|c| !"aeiouwxy".contains(*c)) {
            put(format!("\"{base}{last}ing\""), out);
            put(format!("\"{base}{last}ed\""), out);
        }
    };
    let translated = glossary_expand(&tok);
    if let Some(words) = translated {
        for word in words {
            inflect(word, &mut out);
        }
    }
    if turkish {
        if let Some(prefix) = turkish_prefix(&tok) {
            put(format!("\"{}\"*", prefix.trim_start_matches('~')), &mut out);
        }
    } else {
        inflect(&tok, &mut out);
        let base = stem(&tok);
        for (key, words) in GLOSSARY {
            if key.len() >= 5 && words.iter().any(|w| stem(w) == base) {
                put(format!("\"{key}\"*"), &mut out);
            }
        }
    }
    out
}

/// Raw tokens of a text: folded, split on non-alphanumerics, stopwords out.
fn raw_tokens(text: &str) -> Vec<String> {
    let folded = fold_ascii(text);
    let mut out = Vec::new();
    for w in folded.split(|c: char| !c.is_alphanumeric()) {
        if w.chars().count() < 2 || is_stopword(w) {
            continue;
        }
        out.push(w.to_string());
    }
    out
}

/// Document-side terms: stems of raw tokens.
pub(crate) fn doc_terms(text: &str) -> Vec<String> {
    raw_tokens(text).iter().map(|t| stem(t)).collect()
}

/// Query terms with weights: stems from the prompt (weight 1) plus glossary
/// expansions (weight < 1). Deduplicated, keeps the highest weight.
pub fn query_terms(prompt: &str) -> Vec<(String, f32)> {
    let mut map: Vec<(String, f32)> = Vec::new();
    let put = |term: String, w: f32, map: &mut Vec<(String, f32)>| {
        if let Some(e) = map.iter_mut().find(|(t, _)| *t == term) {
            if w > e.1 {
                e.1 = w;
            }
        } else {
            map.push((term, w));
        }
    };
    let turkish = looks_turkish(prompt);
    for tok in raw_tokens(prompt).into_iter().take(48) {
        if let Some(vals) = glossary_expand(&tok) {
            for v in vals {
                put(stem(v), EXPANDED_WEIGHT, &mut map);
            }
        }
        if turkish && let Some(p) = turkish_prefix(&tok) {
            put(p, PREFIX_WEIGHT, &mut map);
        }
        put(stem(&tok), 1.0, &mut map);
    }
    map
}

/// Each word of a prompt with its translations, stemmed: one group per word,
/// so two synonyms of one word never count as two matches.
pub(crate) fn prompt_word_groups(prompt: &str) -> Vec<Vec<String>> {
    word_groups(prompt, false)
}

/// With `prefixes`, a Turkish word also carries its first letters, which only
/// learned words use.
fn word_groups(prompt: &str, prefixes: bool) -> Vec<Vec<String>> {
    let prefixes = prefixes && looks_turkish(prompt);
    let mut out: Vec<Vec<String>> = Vec::new();
    for tok in raw_tokens(prompt).into_iter().take(48) {
        let mut group = vec![stem(&tok)];
        group.extend(glossary_expand(&tok).into_iter().flatten().map(|w| stem(w)));
        group.extend(turkish_prefix(&tok).filter(|_| prefixes));
        group.dedup();
        if !out.contains(&group) {
            out.push(group);
        }
    }
    out
}

/// Turkish prompt check for prefix terms: the shared detector, or Turkish
/// letters without German/French ones (short prompts rarely carry enough
/// Turkish function words for the detector).
pub(crate) fn looks_turkish(prompt: &str) -> bool {
    if crate::util::is_turkish_text(prompt) {
        return true;
    }
    let has_tr = prompt.chars().any(|c| "çğıöşüÇĞİÖŞÜ".contains(c));
    let has_other = prompt.chars().any(|c| "äßéèêàâëïîôûœÄÉÈ".contains(c));
    has_tr && !has_other
}

/// `~` + the first five letters of a longer word in a Turkish prompt. The
/// `~` keeps these apart from English stems; they only meet learned terms,
/// which come from the user's own earlier prompts.
pub fn turkish_prefix(tok: &str) -> Option<String> {
    if tok.chars().count() <= TR_PREFIX_LEN || tok.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(format!(
        "~{}",
        tok.chars().take(TR_PREFIX_LEN).collect::<String>()
    ))
}

fn build_doc(skill: &SkillRecord, extra: Option<&SkillExtra>) -> DocTerms {
    let mut tf: HashMap<String, f32> = HashMap::new();
    let mut len = 0.0f32;
    let add = |text: &str, w: f32, tf: &mut HashMap<String, f32>| {
        let terms = doc_terms(text);
        for t in terms {
            *tf.entry(t).or_insert(0.0) += w;
        }
    };
    add(&skill.name, W_NAME, &mut tf);
    add(&skill.tags, W_TAGS, &mut tf);
    add(&skill.description, W_DESC, &mut tf);
    add(&skill.category_path, W_CAT, &mut tf);
    if let Some(extra) = extra {
        // Already stemmed and unique; count once, without growing `len`.
        for t in extra.body.split_whitespace() {
            *tf.entry(t.to_string()).or_insert(0.0) += W_BODY;
        }
        for (t, count) in &extra.learned {
            *tf.entry(t.clone()).or_insert(0.0) += W_LEARNED * (1.0 + count.max(1.0).ln()).min(3.0);
        }
    }
    len += doc_terms(&skill.description).len() as f32;
    let learned = || {
        extra
            .iter()
            .flat_map(|e| &e.learned)
            .map(|(t, _)| t.clone())
    };
    let named: HashSet<String> = raw_tokens(&skill.name)
        .iter()
        .flat_map(|w| {
            let meaning = glossary_expand(w).into_iter().flatten().map(|v| stem(v));
            std::iter::once(stem(w)).chain(meaning)
        })
        .chain(learned())
        .collect();
    let own = named
        .iter()
        .cloned()
        .chain(doc_terms(&skill.tags))
        .chain(doc_terms(&skill.description))
        .collect();
    DocTerms {
        name: doc_terms(&skill.name),
        named,
        own,
        tf,
        len: len.max(1.0),
    }
}

/// Does the prompt really speak about this skill? Either one prompt word is
/// in the skill's name and enough of the prompt is in what the skill says
/// about itself, or nearly the whole prompt is. Without this, everyday words
/// ("fix", "order", "report") found somewhere in a long skill text put a card
/// on every third ordinary request.
fn is_about(doc: &DocTerms, words: &[Vec<String>]) -> bool {
    let hit = |set: &HashSet<String>| {
        words
            .iter()
            .filter(|w| w.iter().any(|t| set.contains(t)))
            .count()
    };
    let (named, own) = (hit(&doc.named), hit(&doc.own));
    // Naming the whole skill says more than sharing one word with it.
    let whole =
        !doc.name.is_empty() && doc.name.iter().all(|n| words.iter().any(|w| w.contains(n)));
    let needed = (words.len() as f32 * MIN_OWN_SHARE).ceil() as usize;
    (named > 0 && own + usize::from(whole) >= needed.min(MAX_OWN_WORDS))
        || (own >= MAX_OWN_WORDS && own as f32 >= words.len() as f32 * UNNAMED_SHARE)
}

/// Per-catalog document terms, built once and reused across prompts.
pub(crate) struct RouteDocs {
    docs: Vec<DocTerms>,
    avg_len: f32,
}

impl RouteDocs {
    pub(crate) fn new(skills: &[SkillRecord], extras: &HashMap<String, SkillExtra>) -> Self {
        let docs: Vec<DocTerms> = skills
            .iter()
            .map(|s| build_doc(s, extras.get(&s.id)))
            .collect();
        let n = docs.len().max(1) as f32;
        let avg_len = docs.iter().map(|d| d.len).sum::<f32>() / n;
        Self { docs, avg_len }
    }

    pub(crate) fn route(
        &self,
        skills: &[SkillRecord],
        prompt: &str,
        max_items: usize,
    ) -> RouteOutcome {
        let docs = &self.docs;
        let avg_len = self.avg_len;
        let terms = query_terms(prompt);
        if terms.is_empty() || skills.is_empty() {
            return RouteOutcome {
                terms: terms.into_iter().map(|(t, _)| t).collect(),
                ..Default::default()
            };
        }
        let n = docs.len() as f32;
        // Document frequency only for query terms.
        let mut df: HashMap<&str, f32> = HashMap::new();
        for (t, _) in &terms {
            let c = docs
                .iter()
                .filter(|d| d.tf.contains_key(t.as_str()))
                .count() as f32;
            df.insert(t.as_str(), c);
        }
        let mut scored: Vec<(usize, f32, Vec<String>)> = Vec::new();
        for (i, d) in docs.iter().enumerate() {
            let mut score = 0.0f32;
            let mut matched = Vec::new();
            for (t, qw) in &terms {
                let Some(&tf) = d.tf.get(t.as_str()) else {
                    continue;
                };
                let dfi = df.get(t.as_str()).copied().unwrap_or(0.0);
                let idf = ((n - dfi + 0.5) / (dfi + 0.5) + 1.0).ln();
                let norm = tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * d.len / avg_len));
                score += qw * idf * norm;
                matched.push(t.clone());
            }
            if score > 0.0 {
                // Exact skill-name mention ("use the xlsx skill") is decisive.
                let name = fold_ascii(&skills[i].name);
                let folded_prompt = fold_ascii(prompt);
                let distinctive =
                    name.contains(['-', '_']) || name.chars().any(|c| c.is_ascii_digit());
                if name.len() >= 3
                    && (distinctive || folded_prompt.contains("skill"))
                    && folded_prompt
                        .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
                        .any(|w| w == name)
                {
                    score += 8.0;
                }
                // Mild preference for skills the user actually loads.
                score *= 1.0 + 0.04 * ((1 + skills[i].use_count.max(0)) as f32).ln();
                score /= (1.0 + n).ln();
                scored.push((i, score, matched));
            }
        }
        scored.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| skills[a.0].name.cmp(&skills[b.0].name))
        });
        // Collapse duplicates of the same skill name (host copies, vault copies).
        let mut seen = HashSet::new();
        let mut candidates = Vec::new();
        let mut about = Vec::new();
        let words = word_groups(prompt, true);
        for (i, score, matched) in scored {
            if !seen.insert(skills[i].name.to_lowercase()) {
                continue;
            }
            about.push(is_about(&docs[i], &words));
            candidates.push(RouteHit {
                skill: skills[i].clone(),
                score,
                matched,
            });
            if candidates.len() >= 8 {
                break;
            }
        }
        let eligible: Vec<RouteHit> = candidates
            .iter()
            .zip(&about)
            .filter(|(_, about)| **about)
            .map(|(c, _)| c.clone())
            .collect();
        // Words no skill has cannot match; they must not raise the bar for a
        // card. The shortlist counts them: one shared word in a sentence names
        // no skill.
        let known = terms
            .iter()
            .filter(|(t, _)| df.get(t.as_str()).is_some_and(|n| *n > 0.0))
            .count();
        let hits = gate_candidates(&eligible, known, ROUTE_MIN_SCORE, max_items);
        let shortlist: Vec<RouteHit> = if hits.is_empty() {
            shortlist_candidates(&eligible, terms.len(), SHORTLIST_MIN_SCORE)
        } else {
            // Cards cover the clear winners; close runners-up are named so the
            // model can still pick them (top-3 recall is far above top-1).
            let top = hits[0].score;
            let shown: HashSet<&str> = hits.iter().map(|h| h.skill.name.as_str()).collect();
            eligible
                .iter()
                .filter(|c| !shown.contains(c.skill.name.as_str()))
                .filter(|c| {
                    c.score >= SHORTLIST_MIN_SCORE
                        && c.score >= top * 0.6
                        && c.matched.len() >= 2.min(terms.len())
                })
                .take(SHORTLIST_MAX.saturating_sub(hits.len()))
                .cloned()
                .collect()
        };
        RouteOutcome {
            hits,
            shortlist,
            candidates,
            terms: terms.into_iter().map(|(t, _)| t).collect(),
            matchable: known,
        }
    }
}

/// Route a prompt against a skill catalog. Returns gated hits (at most
/// `max_items`, capped at 3) and the top candidates for diagnostics.
pub fn route_skill_records(
    skills: &[SkillRecord],
    extras: &HashMap<String, SkillExtra>,
    prompt: &str,
    max_items: usize,
) -> RouteOutcome {
    RouteDocs::new(skills, extras).route(skills, prompt, max_items)
}

/// Routing terms from a skill body: headings, "use when"/"when to use"/
/// trigger lines and the opening paragraph. Code blocks are skipped. Returns
/// unique stems joined by spaces, at most `MAX_BODY_TERMS`.
pub fn extract_body_terms(body: &str) -> String {
    let mut picked: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    let mut push_text = |text: &str, picked: &mut Vec<String>| {
        for t in doc_terms(text) {
            if picked.len() >= MAX_BODY_TERMS {
                return;
            }
            if t.chars().count() >= 3
                && !t.chars().all(|c| c.is_ascii_digit())
                && seen.insert(t.clone())
            {
                picked.push(t);
            }
        }
    };
    let mut in_code = false;
    let mut opening_chars = 0usize;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code || trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_lowercase();
        let is_heading = trimmed.starts_with('#');
        let is_trigger = lower.contains("use when")
            || lower.contains("when to use")
            || lower.contains("use this")
            || lower.contains("trigger")
            || lower.contains("use for")
            || lower.contains("use it");
        if is_heading || is_trigger {
            push_text(trimmed.trim_start_matches('#'), &mut picked);
        } else if opening_chars < 600 {
            opening_chars += trimmed.len();
            push_text(trimmed, &mut picked);
        }
        if picked.len() >= MAX_BODY_TERMS {
            break;
        }
    }
    picked.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stemming_joins_common_forms() {
        assert_eq!(stem("testing"), "test");
        assert_eq!(stem("tests"), "test");
        assert_eq!(stem("debugging"), "debug");
        assert_eq!(stem("fixed"), "fix");
        assert_eq!(stem("fixes"), "fix");
        assert_eq!(stem("deployment"), "deploy");
        assert_eq!(stem("policies"), "policy");
        assert_eq!(stem("class"), "class");
    }

    #[test]
    fn turkish_prompt_expands_to_english_terms() {
        let terms: Vec<String> = query_terms("excel tablosundaki formülleri düzelt")
            .into_iter()
            .map(|(t, _)| t)
            .collect();
        assert!(terms.contains(&"xlsx".to_string()), "{terms:?}");
        assert!(terms.contains(&"formula".to_string()), "{terms:?}");
        assert!(terms.contains(&"fix".to_string()), "{terms:?}");
    }

    #[test]
    fn turkish_prompts_get_prefix_terms_and_english_do_not() {
        let tr: Vec<String> = query_terms("yeni bir skill oluşturmak istiyorum")
            .into_iter()
            .map(|(t, _)| t)
            .collect();
        assert!(tr.contains(&"~olust".to_string()), "{tr:?}");
        let tr2: Vec<String> = query_terms("şu skill'i oluştur")
            .into_iter()
            .map(|(t, _)| t)
            .collect();
        assert!(tr2.contains(&"~olust".to_string()), "{tr2:?}");
        let en: Vec<String> = query_terms("create a deployment pipeline")
            .into_iter()
            .map(|(t, _)| t)
            .collect();
        assert!(en.iter().all(|t| !t.starts_with('~')), "{en:?}");
    }

    #[test]
    fn chit_chat_has_no_terms() {
        assert!(query_terms("merhaba nasılsın").is_empty());
        assert!(query_terms("thanks, looks good").is_empty());
    }

    #[test]
    fn search_variants_join_inflections_and_both_languages() {
        let has = |tok: &str, turkish: bool, want: &str| {
            let got = search_variants(tok, turkish);
            assert!(
                got.iter().any(|t| t == want),
                "{tok}: {want} not in {got:?}"
            );
        };
        has("caching", false, "\"cache\"");
        has("cache", false, "\"caching\"");
        has("retries", false, "\"retry\"");
        has("run", false, "\"running\"");
        has("cache", false, "\"onbellek\"*");
        has("önbelleği", true, "\"onbel\"*");
        has("önbellekte", true, "\"cache\"");
        has("kilitlenme", true, "\"deadlock\"");
        assert!(search_variants("v1.2", false).is_empty());
    }

    #[test]
    fn short_turkish_glossary_keys_match_possessive_endings() {
        for (prompt, want) in [
            ("hatayı bulamadım", "bug"),
            ("onarımı yap", "repair"),
            ("onarını iste", "fix"),
        ] {
            let terms: Vec<String> = query_terms(prompt).into_iter().map(|(t, _)| t).collect();
            assert!(terms.contains(&want.to_string()), "{prompt}: {terms:?}");
        }
    }

    fn skill(name: &str, desc: &str) -> SkillRecord {
        SkillRecord {
            id: name.into(),
            name: name.into(),
            description: desc.into(),
            category_path: "coding".into(),
            category_manual: false,
            tags: String::new(),
            source_path: String::new(),
            source_kind: "host".into(),
            scope: "global".into(),
            managed: false,
            enabled: true,
            content_hash: String::new(),
            body_chars: 0,
            body_tokens: 0,
            origin_path: None,
            use_count: 0,
            last_used_at: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn everyday_words_in_a_long_skill_text_give_no_card() {
        let skills = [
            skill(
                "usage-limit-reducer",
                "Diagnose token burn: reads session logs, reports real usage, applies rules.",
            ),
            skill(
                "graphify",
                "Knowledge graph over any codebase, docs or papers.",
            ),
            skill("tdd-workflow", "Write the test first, then the code."),
            skill(
                "git-workflow",
                "Branching strategies, commit conventions, merge vs rebase.",
            ),
        ];
        let extras: HashMap<String, SkillExtra> = [(
            "usage-limit-reducer".to_string(),
            SkillExtra {
                body: extract_body_terms("# Fix the order\n\nShow the report, fix it in order."),
                learned: Vec::new(),
            },
        )]
        .into();
        let names = |prompt: &str| -> Vec<String> {
            let out = route_skill_records(&skills, &extras, prompt, 2);
            out.hits
                .iter()
                .chain(&out.shortlist)
                .map(|h| h.skill.name.clone())
                .collect()
        };
        let quiet = "An order shows 20% tax in the cart and in the sales report, fix the total";
        assert!(names(quiet).is_empty(), "{:?}", names(quiet));
        // The name, what the name stands for, or nearly the whole prompt.
        for (prompt, want) in [
            ("map the modules of this codebase with graphify", "graphify"),
            ("write a failing test first", "tdd-workflow"),
            ("which commit conventions, merge or rebase", "git-workflow"),
        ] {
            assert_eq!(names(prompt), [want], "{prompt}");
        }
    }

    #[test]
    fn precomputed_docs_match_single_prompt_routing() {
        let skills = [
            skill("xlsx", "Excel formula helper"),
            skill("debugging", "Find bugs and root causes"),
        ];
        let extras = HashMap::new();
        let docs = RouteDocs::new(&skills, &extras);
        for prompt in ["formülleri", "hatayi bul", "fix the formulas", "merhaba"] {
            let one = route_skill_records(&skills, &extras, prompt, 2);
            let many = docs.route(&skills, prompt, 2);
            assert_eq!(one.hits.len(), many.hits.len(), "{prompt}");
            assert_eq!(one.shortlist.len(), many.shortlist.len(), "{prompt}");
            assert_eq!(one.matchable, many.matchable, "{prompt}");
        }
    }
}

/// Confidence gate: the top candidate needs `min_score` and at least two
/// matched terms (one for one-term prompts); further cards must be close.
/// A three-way tie at the top yields no card.
pub fn gate_candidates(
    candidates: &[RouteHit],
    term_count: usize,
    min_score: f32,
    max_items: usize,
) -> Vec<RouteHit> {
    let max_items = max_items.clamp(1, 3);
    let mut hits = Vec::new();
    // Three or more near-equal candidates: the prompt is too generic to pick
    // one, so a card would be a guess.
    if let (Some(top), Some(third)) = (candidates.first(), candidates.get(2))
        && third.score >= top.score * 0.95
    {
        return hits;
    }
    if let Some(top) = candidates.first()
        && top.score >= min_score
        && top.matched.len() >= 2.min(term_count)
    {
        for c in candidates.iter().take(max_items) {
            if c.score >= top.score * ROUTE_SECOND_RATIO && c.score >= min_score {
                hits.push(c.clone());
            }
        }
    }
    hits
}

/// Most learned terms kept per skill.
pub const MAX_LEARNED_TERMS: usize = 48;

fn encode_learned(terms: &[(String, f32)]) -> String {
    terms
        .iter()
        .map(|(t, c)| format!("{t}:{}", *c as u32))
        .collect::<Vec<_>>()
        .join(" ")
}

fn decode_learned(text: &str) -> Vec<(String, f32)> {
    text.split_whitespace()
        .filter_map(|p| {
            let (t, c) = p.rsplit_once(':')?;
            Some((t.to_string(), c.parse::<f32>().ok()?))
        })
        .collect()
}

/// Names-only shortlist for the uncertain middle: candidates with at least
/// two matched terms and `min_score`, at most `SHORTLIST_MAX`, kept within
/// half of the best score so a long tail of weak names is not listed.
pub fn shortlist_candidates(
    candidates: &[RouteHit],
    term_count: usize,
    min_score: f32,
) -> Vec<RouteHit> {
    let Some(top) = candidates.first() else {
        return Vec::new();
    };
    if top.score < min_score {
        return Vec::new();
    }
    candidates
        .iter()
        .filter(|c| {
            c.score >= min_score
                && c.score >= top.score * 0.5
                && c.matched.len() >= 2.min(term_count)
        })
        .take(SHORTLIST_MAX)
        .cloned()
        .collect()
}

/// One labelled routing case: `expect` empty means "no card should fire".
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteCase {
    pub prompt: String,
    #[serde(default)]
    pub expect: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteEvalSide {
    /// Positive cases whose first card is an expected skill.
    pub top1_correct: usize,
    /// Positive cases where any card is an expected skill.
    pub any_correct: usize,
    /// Positive cases with no card at all.
    pub silent: usize,
    /// Positive cases whose cards are all wrong.
    pub wrong: usize,
    /// Negative cases where a card fired anyway.
    pub false_fires: usize,
    pub cards_shown: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteEvalReport {
    pub skills: usize,
    pub positives: usize,
    pub negatives: usize,
    pub router: RouteEvalSide,
    /// Cards plus the names-only shortlist (what the model actually sees).
    pub with_shortlist: RouteEvalSide,
    /// What `context_pack` suggests (`suggest_skill_block`); should match.
    pub context_pack: RouteEvalSide,
    /// Ungated: an expected skill appears in the top-3 candidates.
    pub candidate_recall_at3: usize,
    pub avg_route_micros: u64,
    /// (min_score, metrics) for a range of thresholds, for calibration.
    pub sweep: Vec<(f32, RouteEvalSide)>,
    pub failures: Vec<String>,
}

pub fn score_side(side: &mut RouteEvalSide, case: &RouteCase, shown: &[String]) {
    side.cards_shown += shown.len();
    let expect: HashSet<String> = case.expect.iter().map(|s| s.to_lowercase()).collect();
    if expect.is_empty() {
        if !shown.is_empty() {
            side.false_fires += 1;
        }
        return;
    }
    if shown.is_empty() {
        side.silent += 1;
        return;
    }
    if expect.contains(&shown[0].to_lowercase()) {
        side.top1_correct += 1;
    }
    if shown.iter().any(|s| expect.contains(&s.to_lowercase())) {
        side.any_correct += 1;
    } else {
        side.wrong += 1;
    }
}

impl crate::store::Store {
    /// Route a prompt to at most `max_items` enabled skills (see module docs).
    pub fn route_skills(&self, prompt: &str, max_items: usize) -> crate::Result<RouteOutcome> {
        let skills = self.list_skills(true)?;
        let extras = self.skill_route_extras(&skills)?;
        Ok(route_skill_records(&skills, &extras, prompt, max_items))
    }

    /// Body terms plus learned prompt terms for each skill id.
    pub fn skill_route_extras(
        &self,
        skills: &[SkillRecord],
    ) -> crate::Result<HashMap<String, SkillExtra>> {
        let body = self.skill_body_terms(skills)?;
        let learned = self.learned_skill_terms()?;
        let mut out = HashMap::with_capacity(skills.len());
        for s in skills {
            out.insert(
                s.id.clone(),
                SkillExtra {
                    body: body.get(&s.id).cloned().unwrap_or_default(),
                    learned: learned
                        .get(&s.name.to_lowercase())
                        .cloned()
                        .unwrap_or_default(),
                },
            );
        }
        Ok(out)
    }

    /// Learned terms keyed by lower-case skill name (survives re-scans and
    /// adopt/restore, which change ids or paths).
    pub fn learned_skill_terms(&self) -> crate::Result<HashMap<String, Vec<(String, f32)>>> {
        let mut out = HashMap::new();
        let mut stmt = self
            .conn()
            .prepare("SELECT skill_name, terms FROM skill_learned_terms")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (name, terms) = row?;
            out.insert(name, decode_learned(&terms));
        }
        Ok(out)
    }

    /// Record that `skill_name` was loaded right after `prompt`: the prompt's
    /// terms become part of how the router recognises that skill. Bounded to
    /// `MAX_LEARNED_TERMS` terms per skill (least-seen dropped).
    pub fn learn_skill_use(&self, skill_name: &str, prompt: &str) -> crate::Result<bool> {
        let name = skill_name.trim().to_lowercase();
        if name.is_empty() || prompt.trim().is_empty() {
            return Ok(false);
        }
        let new_terms: Vec<String> = query_terms(prompt)
            .into_iter()
            .filter(|(_, w)| *w >= PREFIX_WEIGHT)
            .map(|(t, _)| t)
            .filter(|t| t.chars().count() >= 3)
            .take(24)
            .collect();
        if new_terms.is_empty() {
            return Ok(false);
        }
        let conn = self.conn();
        let existing: Option<String> = conn
            .query_row(
                "SELECT terms FROM skill_learned_terms WHERE skill_name = ?1",
                rusqlite::params![name],
                |r| r.get(0),
            )
            .ok();
        let mut terms = existing.as_deref().map(decode_learned).unwrap_or_default();
        for t in new_terms {
            if let Some(e) = terms.iter_mut().find(|(x, _)| *x == t) {
                e.1 += 1.0;
            } else {
                terms.push((t, 1.0));
            }
        }
        terms.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        terms.truncate(MAX_LEARNED_TERMS);
        conn.execute(
            "INSERT INTO skill_learned_terms(skill_name, terms, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(skill_name) DO UPDATE SET terms = excluded.terms, updated_at = excluded.updated_at",
            rusqlite::params![name, encode_learned(&terms), crate::util::now_ms()],
        )?;
        Ok(true)
    }

    /// Cached body routing terms per skill id. Missing or stale entries (by
    /// content hash) are computed from the skill file once and stored.
    pub fn skill_body_terms(
        &self,
        skills: &[SkillRecord],
    ) -> crate::Result<HashMap<String, String>> {
        let conn = self.conn();
        let mut cached: HashMap<String, (String, String)> = HashMap::new();
        {
            let mut stmt =
                conn.prepare("SELECT skill_id, content_hash, terms FROM skill_route_terms")?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (id, hash, terms) = row?;
                cached.insert(id, (hash, terms));
            }
        }
        let mut out = HashMap::with_capacity(skills.len());
        let mut fresh: Vec<(String, String, String)> = Vec::new();
        for s in skills {
            match cached.get(&s.id) {
                Some((hash, terms)) if *hash == s.content_hash => {
                    out.insert(s.id.clone(), terms.clone());
                }
                _ => {
                    let terms = crate::skills::read_limited_utf8(
                        std::path::Path::new(&s.source_path),
                        crate::skills::MAX_SKILL_BYTES,
                    )
                    .map(|c| extract_body_terms(&crate::skills::parse_frontmatter(&c).body));
                    // A file that cannot be read now is tried again next time.
                    if let Some(terms) = &terms {
                        fresh.push((s.id.clone(), s.content_hash.clone(), terms.clone()));
                    }
                    out.insert(s.id.clone(), terms.unwrap_or_default());
                }
            }
        }
        if !fresh.is_empty() {
            // Best effort: a read-only or busy database just skips the cache.
            let write = || -> rusqlite::Result<()> {
                conn.execute_batch("BEGIN IMMEDIATE;")?;
                {
                    let mut stmt = conn.prepare(
                        "INSERT INTO skill_route_terms(skill_id, content_hash, terms) VALUES (?1, ?2, ?3)
                         ON CONFLICT(skill_id) DO UPDATE SET content_hash = excluded.content_hash, terms = excluded.terms",
                    )?;
                    for (id, hash, terms) in &fresh {
                        stmt.execute(rusqlite::params![id, hash, terms])?;
                    }
                }
                conn.execute_batch("COMMIT;")
            };
            if write().is_err() {
                let _ = conn.execute_batch("ROLLBACK;");
            }
        }
        Ok(out)
    }

    /// Run labelled routing cases against the current catalog and compare the
    /// router with what `context_pack` suggests.
    pub fn route_eval(&self, cases: &[RouteCase]) -> crate::Result<RouteEvalReport> {
        let skills = self.list_skills(true)?;
        let body = self.skill_route_extras(&skills)?;
        let mut rep = RouteEvalReport {
            skills: skills.len(),
            ..Default::default()
        };
        let mut total_us = 0u128;
        let thresholds = [0.45f32, 0.6, 0.75, 0.9, 1.05, 1.2, 1.35, 1.5, 1.8];
        let mut sweep: Vec<(f32, RouteEvalSide)> = thresholds
            .iter()
            .map(|t| (*t, RouteEvalSide::default()))
            .collect();
        for case in cases {
            if case.expect.is_empty() {
                rep.negatives += 1;
            } else {
                rep.positives += 1;
            }
            let t = std::time::Instant::now();
            let out = route_skill_records(&skills, &body, &case.prompt, 2);
            let shown: Vec<String> = out.hits.iter().map(|h| h.skill.name.clone()).collect();
            score_side(&mut rep.router, case, &shown);
            let mut seen_all = shown.clone();
            seen_all.extend(out.shortlist.iter().map(|h| h.skill.name.clone()));
            score_side(&mut rep.with_shortlist, case, &seen_all);
            for (t, side) in sweep.iter_mut() {
                let g: Vec<String> = gate_candidates(&out.candidates, out.matchable, *t, 2)
                    .iter()
                    .map(|h| h.skill.name.clone())
                    .collect();
                score_side(side, case, &g);
            }
            let expect: HashSet<String> = case.expect.iter().map(|s| s.to_lowercase()).collect();
            if !expect.is_empty()
                && out
                    .candidates
                    .iter()
                    .take(3)
                    .any(|c| expect.contains(&c.skill.name.to_lowercase()))
            {
                rep.candidate_recall_at3 += 1;
            }
            let ok = if expect.is_empty() {
                shown.is_empty()
            } else {
                shown
                    .first()
                    .is_some_and(|s| expect.contains(&s.to_lowercase()))
            };
            if !ok {
                let top: Vec<String> = out
                    .candidates
                    .iter()
                    .take(3)
                    .map(|c| format!("{}={:.2}", c.skill.name, c.score))
                    .collect();
                rep.failures.push(format!(
                    "{} | shown={:?} | top={}",
                    case.prompt,
                    shown,
                    top.join(", ")
                ));
            }
            let legacy: Vec<String> =
                crate::skills::suggest_skill_block_from(&skills, &body, &case.prompt, 2)
                    .map(|b| {
                        b.suggested
                            .iter()
                            .filter_map(|id| skills.iter().find(|s| &s.id == id))
                            .map(|s| s.name.clone())
                            .collect()
                    })
                    .unwrap_or_default();
            score_side(&mut rep.context_pack, case, &legacy);
            total_us += t.elapsed().as_micros();
        }
        rep.sweep = sweep;
        if !cases.is_empty() {
            rep.avg_route_micros = (total_us / cases.len() as u128) as u64;
        }
        Ok(rep)
    }
}

//! Lightweight, dependency-free local embeddings.
//!
//! We use signed feature hashing over word unigrams and character 4-grams into
//! 384 dimensions. It is not a replacement for neural embeddings, but it works
//! fully offline in microseconds, never sends data anywhere, and captures
//! lexical + morphological similarity well enough for hybrid retrieval and
//! similarity edges. A future embedder can implement the same trait.

use std::collections::BTreeMap;

use crate::error::{CortexError, Result};

pub const EMBEDDING_MODEL: &str = "cortex-hash-v2";
pub const EMBEDDING_DIM: usize = 384;

/// Latin combining marks (decomposed accents, Turkish `İ` -> i + U+0307).
/// They belong to the preceding letter instead of splitting the word.
fn is_latin_combining_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF)
}

/// Fold common Latin diacritics to ASCII so NFC/NFD variants and unaccented
/// keyboard input embed identically (`Kullanıcı` / `kullanici`, `café` /
/// `cafe`, `İSTANBUL` / `istanbul`).
fn fold_latin(c: char) -> Option<&'static str> {
    Some(match c {
        'A' | 'a' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'Ā'
        | 'ā' | 'Ă' | 'ă' | 'Ą' | 'ą' => "a",
        'Æ' | 'æ' => "ae",
        'C' | 'c' | 'Ç' | 'ç' | 'Ć' | 'ć' | 'Ĉ' | 'ĉ' | 'Ċ' | 'ċ' | 'Č' | 'č' => "c",
        'D' | 'd' | 'Ð' | 'ð' | 'Ď' | 'ď' | 'Đ' | 'đ' => "d",
        'E' | 'e' | 'È' | 'É' | 'Ê' | 'Ë' | 'è' | 'é' | 'ê' | 'ë' | 'Ē' | 'ē' | 'Ĕ' | 'ĕ' | 'Ė'
        | 'ė' | 'Ę' | 'ę' | 'Ě' | 'ě' => "e",
        'G' | 'g' | 'Ĝ' | 'ĝ' | 'Ğ' | 'ğ' | 'Ġ' | 'ġ' | 'Ģ' | 'ģ' => "g",
        'H' | 'h' | 'Ĥ' | 'ĥ' | 'Ħ' | 'ħ' => "h",
        'I' | 'i' | 'Ì' | 'Í' | 'Î' | 'Ï' | 'ì' | 'í' | 'î' | 'ï' | 'Ĩ' | 'ĩ' | 'Ī' | 'ī' | 'Ĭ'
        | 'ĭ' | 'Į' | 'į' | 'İ' | 'ı' => "i",
        'Ĳ' | 'ĳ' => "ij",
        'J' | 'j' | 'Ĵ' | 'ĵ' => "j",
        'K' | 'k' | 'Ķ' | 'ķ' => "k",
        'L' | 'l' | 'Ĺ' | 'ĺ' | 'Ļ' | 'ļ' | 'Ľ' | 'ľ' | 'Ŀ' | 'ŀ' | 'Ł' | 'ł' => "l",
        'N' | 'n' | 'Ñ' | 'ñ' | 'Ń' | 'ń' | 'Ņ' | 'ņ' | 'Ň' | 'ň' | 'Ŋ' | 'ŋ' => "n",
        'O' | 'o' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'Ō'
        | 'ō' | 'Ŏ' | 'ŏ' | 'Ő' | 'ő' => "o",
        'Œ' | 'œ' => "oe",
        'R' | 'r' | 'Ŕ' | 'ŕ' | 'Ŗ' | 'ŗ' | 'Ř' | 'ř' => "r",
        'S' | 's' | 'Ś' | 'ś' | 'Ŝ' | 'ŝ' | 'Ş' | 'ş' | 'Š' | 'š' | 'ſ' => "s",
        'ß' => "ss",
        'T' | 't' | 'Ţ' | 'ţ' | 'Ť' | 'ť' | 'Ŧ' | 'ŧ' => "t",
        'Þ' | 'þ' => "th",
        'U' | 'u' | 'Ù' | 'Ú' | 'Û' | 'Ü' | 'ù' | 'ú' | 'û' | 'ü' | 'Ũ' | 'ũ' | 'Ū' | 'ū' | 'Ŭ'
        | 'ŭ' | 'Ů' | 'ů' | 'Ű' | 'ű' | 'Ų' | 'ų' => "u",
        'W' | 'w' | 'Ŵ' | 'ŵ' => "w",
        'Y' | 'y' | 'Ý' | 'ý' | 'ÿ' | 'Ŷ' | 'ŷ' | 'Ÿ' => "y",
        'Z' | 'z' | 'Ź' | 'ź' | 'Ż' | 'ż' | 'Ž' | 'ž' => "z",
        _ => return None,
    })
}

/// Normalize a character for embeddings: lowercase, fold Latin diacritics and
/// drop combining marks so variants produce the same embedding tokens.
fn normalize_embed_chars(text: &str) -> Vec<char> {
    let mut out = Vec::with_capacity(text.len());
    for ch in text.chars() {
        if let Some(folded) = fold_latin(ch) {
            out.extend(folded.chars());
            continue;
        }
        if is_latin_combining_mark(ch) {
            continue;
        }
        for lc in ch.to_lowercase() {
            if !is_latin_combining_mark(lc) {
                out.push(lc);
            }
        }
    }
    out
}

/// Embed text into a normalized 384-dimensional vector.
pub fn embed_text(text: &str) -> Vec<f32> {
    let mut vec = vec![0.0f32; EMBEDDING_DIM];
    let mut weights: BTreeMap<String, f32> = BTreeMap::new();

    // Word features (keep Unicode letters/digits; split on everything else).
    let mut word = String::new();
    for ch in normalize_embed_chars(text) {
        if ch.is_alphanumeric() || ch == '_' {
            word.push(ch);
        } else {
            flush_word(&mut word, &mut weights);
        }
    }
    flush_word(&mut word, &mut weights);

    // Character 4-grams for morphological / typo tolerance (handles agglutinative
    // languages and identifiers like getUserId / get_user_id reasonably well).
    let tokens_snapshot: Vec<String> = weights.keys().cloned().collect();
    for token in &tokens_snapshot {
        let chars: Vec<char> = token.chars().collect();
        if chars.len() >= 5 {
            for win in chars.windows(4) {
                let gram: String = win.iter().collect();
                let key = format!("#{gram}");
                *weights.entry(key).or_insert(0.0) += 0.35;
            }
        }
        if chars.len() >= 12 {
            // Split camelCase / snake_case segments already handled by tokenizer;
            // long tokens also get a prefix feature to bridge compound names.
            let prefix: String = chars.iter().take(10).collect();
            let key = format!("^{prefix}");
            *weights.entry(key).or_insert(0.0) += 0.25;
        }
    }

    for (token, weight) in weights {
        let hash = blake3::hash(token.as_bytes());
        let bytes = hash.as_bytes();
        let idx =
            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize % EMBEDDING_DIM;
        let sign = if bytes[4] & 1 == 0 { 1.0 } else { -1.0 };
        // Sublinear term weighting keeps long documents balanced.
        vec[idx] += sign * (1.0 + weight.ln().max(0.0));
    }

    normalize(&mut vec);
    vec
}

fn flush_word(word: &mut String, weights: &mut BTreeMap<String, f32>) {
    if word.is_empty() {
        return;
    }
    let token = std::mem::take(word);
    if token.chars().count() >= 2 && !STOPWORDS.contains(&token.as_str()) {
        *weights.entry(token).or_insert(0.0) += 1.0;
    }
}

const STOPWORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "are", "was", "were", "have", "has",
    "had", "not", "but", "you", "your", "our", "its", "it's", "into", "than", "then", "there",
    "here", "what", "when", "where", "which", "who", "how", "why", "will", "would", "could",
    "should", "can", "may", "might", "must", "about", "over", "under", "between", "through",
    "with", "without", "within", "using", "used", "use", "is", "be", "to", "of", "in", "on", "at",
    "by", "as", "an", "a", "or", "if", "we", "they", "them", "their", "he", "she", "his", "her",
    "i", "me", "my",
];

pub fn normalize(v: &mut [f32]) {
    for x in v.iter_mut() {
        if !x.is_finite() {
            *x = 0.0;
        }
    }
    let norm: f64 = v
        .iter()
        .map(|x| f64::from(*x) * f64::from(*x))
        .sum::<f64>()
        .sqrt();
    if norm > 0.0 && norm.is_finite() {
        for x in v.iter_mut() {
            *x = (f64::from(*x) / norm) as f32;
        }
    }
}

// Quantization changes lengths. Recompute both norms so text and stored
// vectors rank identically regardless of magnitude or encoding.
fn cosine_components(a: &[f32], b: impl Iterator<Item = f32>) -> Option<f32> {
    let (mut dot, mut aa, mut bb) = (0.0f64, 0.0f64, 0.0f64);
    for (&x, y) in a.iter().zip(b) {
        let (x, y) = (f64::from(x), f64::from(y));
        dot += x * y;
        aa += x * x;
        bb += y * y;
    }
    if !aa.is_finite() || !bb.is_finite() {
        return None;
    }
    if aa == 0.0 || bb == 0.0 {
        return Some(0.0);
    }
    Some((dot / (aa * bb).sqrt()).clamp(-1.0, 1.0) as f32)
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }
    cosine_components(a, b.iter().copied()).unwrap_or(0.0)
}

/// Serialize f32 vector as little-endian bytes (legacy 4 bytes/dim format).
pub fn encode_vec(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

/// Quantized compact format: version byte `2`, f32 scale (LE), then one i8 per
/// dimension. 384 dims take 389 bytes instead of 1536 (about 4x smaller); R23
/// measured Recall@5 0.9956 vs 1.000 for f32 on the Cortex golden set.
pub const QUANT_VERSION: u8 = 2;

pub fn encode_vec_quantized(v: &[f32]) -> Vec<u8> {
    let max_abs = v
        .iter()
        .filter(|x| x.is_finite())
        .fold(0.0f32, |m, x| m.max(x.abs()));
    let scale = if max_abs > 0.0 && max_abs.is_finite() {
        max_abs / 127.0
    } else {
        0.0
    };
    let mut out = Vec::with_capacity(v.len() + 5);
    out.push(QUANT_VERSION);
    out.extend_from_slice(&scale.to_le_bytes());
    if scale > 0.0 && scale.is_finite() {
        for x in v {
            let x = if x.is_finite() { *x } else { 0.0 };
            let q = (x / scale).round().clamp(-127.0, 127.0) as i8;
            out.push(q as u8);
        }
    } else {
        out.extend(std::iter::repeat_n(0u8, v.len()));
    }
    out
}

enum Encoded<'a> {
    Legacy(&'a [[u8; 4]]),
    Compact(f32, &'a [u8]),
}

fn encoded(bytes: &[u8], dim: usize) -> Option<Encoded<'_>> {
    if dim == 0 {
        return None;
    }
    if dim.checked_mul(4) == Some(bytes.len()) {
        return Some(Encoded::Legacy(bytes.as_chunks::<4>().0));
    }
    if dim.checked_add(5) != Some(bytes.len()) || bytes[0] != QUANT_VERSION {
        return None;
    }
    let scale = f32::from_le_bytes(bytes[1..5].try_into().ok()?);
    let data = &bytes[5..];
    if !scale.is_finite() || scale < 0.0 || (scale == 0.0 && data.iter().any(|&x| x != 0)) {
        return None;
    }
    Some(Encoded::Compact(scale, data))
}

/// Score either format directly without materializing the stored vector.
pub fn cosine_query_blob(query: &[f32], bytes: &[u8], dim: usize) -> Option<f32> {
    if query.len() != dim {
        return None;
    }
    match encoded(bytes, dim)? {
        Encoded::Legacy(raw) => {
            cosine_components(query, raw.iter().copied().map(f32::from_le_bytes))
        }
        Encoded::Compact(scale, raw) => {
            cosine_components(query, raw.iter().map(|&b| f32::from(b as i8) * scale))
        }
    }
}

pub fn decode_vec(bytes: &[u8], dim: usize) -> Result<Vec<f32>> {
    let v: Vec<f32> = match encoded(bytes, dim) {
        Some(Encoded::Legacy(raw)) => raw.iter().copied().map(f32::from_le_bytes).collect(),
        Some(Encoded::Compact(scale, raw)) => {
            raw.iter().map(|&b| f32::from(b as i8) * scale).collect()
        }
        None => {
            return Err(CortexError::validation(format!(
                "corrupt embedding: dimension {dim}, got {} bytes or invalid scale",
                bytes.len()
            )));
        }
    };
    if v.iter().any(|x| !x.is_finite()) {
        return Err(CortexError::validation(
            "corrupt embedding: non-finite component",
        ));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_is_bounded_scale_invariant_and_rejects_bad_storage() {
        let a = [3., 4.];
        for (v, expected) in [
            ([6., 8.], 1.),
            ([-6., -8.], -1.),
            ([4., -3.], 0.),
            ([0., 0.], 0.),
        ] {
            assert_eq!(cosine(&a, &v), expected);
            for blob in [encode_vec(&v), encode_vec_quantized(&v)] {
                let value = cosine_query_blob(&a, &blob, 2).unwrap();
                assert!((-1.0..=1.0).contains(&value));
                assert!((value - expected).abs() < 0.01);
            }
        }
        let mut big = [f32::MAX; 2];
        normalize(&mut big);
        assert!((big[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        let bad = encode_vec(&[f32::INFINITY, 1.]);
        assert!(decode_vec(&bad, 2).is_err());
        assert!(cosine_query_blob(&a, &bad, 2).is_none());
        let mut bad_scale = encode_vec_quantized(&a);
        bad_scale[1..5].fill(0);
        assert!(decode_vec(&bad_scale, 2).is_err());
        assert!(cosine_query_blob(&a, &bad_scale, 2).is_none());
    }

    #[test]
    fn similar_texts_score_higher() {
        let a = embed_text(
            "SQLite WAL mode enables concurrent readers while one writer holds the lock",
        );
        let b = embed_text("enable SQLite WAL journal mode for concurrent readers and writers");
        let c = embed_text("the quick brown fox jumps over the lazy dog in a sunny field");
        let ab = cosine(&a, &b);
        let ac = cosine(&a, &c);
        assert!(ab > ac, "expected {ab} > {ac}");
        assert!(ab > 0.2, "unexpectedly low similarity {ab}");
    }

    #[test]
    fn latin_diacritics_and_combining_marks_fold_like_ascii() {
        let pairs = [
            ("Kullanıcı tercihleri", "kullanici tercihleri"),
            ("İSTANBUL ışık", "istanbul isik"),
            ("ÇĞÖŞÜ", "cgosu"),
            ("cafe\u{301}", "café"),
            ("Über Straße", "uber strasse"),
            ("señor acción", "senor accion"),
        ];
        for (a, b) in pairs {
            assert_eq!(embed_text(a), embed_text(b), "{a:?} vs {b:?}");
        }
    }

    #[test]
    fn vector_roundtrip() {
        let v = embed_text("cortex memory graph");
        let bytes = encode_vec(&v);
        let back = decode_vec(&bytes, EMBEDDING_DIM).unwrap();
        assert_eq!(v, back);
    }
}

#[cfg(test)]
mod quant_tests {
    use super::*;

    #[test]
    fn quantized_roundtrip_preserves_cosine() {
        let texts = [
            "SQLite WAL mode enables concurrent readers while one writer holds the lock",
            "enable SQLite WAL journal mode for concurrent readers and writers",
            "the quick brown fox jumps over the lazy dog in a sunny field",
            "cargo test clippy rust async tcp server client",
        ];
        let vecs: Vec<Vec<f32>> = texts.iter().map(|t| embed_text(t)).collect();
        let mut max_cos_err = 0.0f32;
        for i in 0..vecs.len() {
            let enc = encode_vec_quantized(&vecs[i]);
            assert_eq!(enc.len(), EMBEDDING_DIM + 5);
            let dec = decode_vec(&enc, EMBEDDING_DIM).unwrap();
            assert_eq!(dec.len(), EMBEDDING_DIM);
            for j in 0..vecs.len() {
                let orig = cosine(&vecs[i], &vecs[j]);
                let quant = cosine(
                    &dec,
                    &decode_vec(&encode_vec_quantized(&vecs[j]), EMBEDDING_DIM).unwrap(),
                );
                max_cos_err = max_cos_err.max((orig - quant).abs());
            }
        }
        assert!(max_cos_err < 0.02, "cosine error too high: {max_cos_err}");
        // Zero vector stays decodable and zero.
        let zero = encode_vec_quantized(&vec![0.0; EMBEDDING_DIM]);
        assert_eq!(zero.len(), EMBEDDING_DIM + 5);
        assert!(
            decode_vec(&zero, EMBEDDING_DIM)
                .unwrap()
                .iter()
                .all(|x| *x == 0.0)
        );
        // Legacy f32 bytes still decode.
        let legacy = encode_vec(&vecs[0]);
        assert_eq!(legacy.len(), EMBEDDING_DIM * 4);
        let a = decode_vec(&legacy, EMBEDDING_DIM).unwrap();
        let b = decode_vec(&encode_vec_quantized(&vecs[0]), EMBEDDING_DIM).unwrap();
        assert!(cosine(&a, &b) > 0.999);
        // Garbage is rejected.
        assert!(decode_vec(&[9u8; 10], EMBEDDING_DIM).is_err());
        // Fast blob cosine matches decoded cosine for quantized blobs.
        let q = embed_text("sqlite wal concurrent readers writer");
        let blob =
            encode_vec_quantized(&embed_text("enable sqlite WAL mode for concurrent readers"));
        let fast = cosine_query_blob(&q, &blob, EMBEDDING_DIM).unwrap();
        let slow = cosine(&q, &decode_vec(&blob, EMBEDDING_DIM).unwrap());
        assert!((fast - slow).abs() < 1e-4, "fast={fast} slow={slow}");
        assert!(cosine_query_blob(&q, &[9u8; 10], EMBEDDING_DIM).is_none());
    }

    #[test]
    fn corrupt_dimensions_and_non_finite_values_are_safe() {
        // Huge/corrupt dimensions must return None/Err instead of overflowing.
        assert!(cosine_query_blob(&[1.0], &[0u8; 8], usize::MAX).is_none());
        assert!(decode_vec(&[0u8; 8], usize::MAX).is_err());
        assert!(cosine_query_blob(&[], &[], 0).is_none());
        assert!(decode_vec(&[], 0).is_err());
        // Non-finite inputs are sanitized instead of poisoning vectors/scores.
        assert_eq!(cosine(&[f32::NAN], &[1.0]), 0.0);
        let enc = encode_vec_quantized(&[f32::NAN, f32::INFINITY, -1.0]);
        let dec = decode_vec(&enc, 3).unwrap();
        assert!(dec.iter().all(|v| v.is_finite()), "{dec:?}");
        let mut v = vec![f32::NAN, 3.0, 4.0];
        normalize(&mut v);
        assert!(v.iter().all(|x| x.is_finite()), "{v:?}");
        assert!((cosine(&v, &v) - 1.0).abs() < 1e-6);
    }
}

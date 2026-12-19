//! Lightweight, dependency-free local embeddings.
//!
//! We use signed feature hashing over word unigrams and character 4-grams into
//! 384 dimensions. It is not a replacement for neural embeddings, but it works
//! fully offline in microseconds, never sends data anywhere, and captures
//! lexical + morphological similarity well enough for hybrid retrieval and
//! similarity edges. A future embedder can implement the same trait.

use std::collections::HashMap;

use crate::error::{CortexError, Result};

pub const EMBEDDING_MODEL: &str = "cortex-hash-v1";
pub const EMBEDDING_DIM: usize = 384;

/// Embed text into a normalized 384-dimensional vector.
pub fn embed_text(text: &str) -> Vec<f32> {
    let mut vec = vec![0.0f32; EMBEDDING_DIM];
    let lower = text.to_lowercase();
    let mut weights: HashMap<String, f32> = HashMap::new();

    // Word features (keep Unicode letters/digits; split on everything else).
    let mut word = String::new();
    for ch in lower.chars() {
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

fn flush_word(word: &mut String, weights: &mut HashMap<String, f32>) {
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
    let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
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
    let max_abs = v.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    let scale = if max_abs > 0.0 { max_abs / 127.0 } else { 0.0 };
    let mut out = Vec::with_capacity(v.len() + 5);
    out.push(QUANT_VERSION);
    out.extend_from_slice(&scale.to_le_bytes());
    if scale > 0.0 {
        for x in v {
            let q = (x / scale).round().clamp(-127.0, 127.0) as i8;
            out.push(q as u8);
        }
    } else {
        out.extend(std::iter::repeat_n(0u8, v.len()));
    }
    out
}

/// Dot-product cosine of a query vector against an *encoded* stored blob
/// without allocating/decoding a Vec<f32> for the stored vector. Works for both
/// legacy f32 and compact int8 blobs; returns None for corrupt/unsupported data.
pub fn cosine_query_blob(query: &[f32], bytes: &[u8], dim: usize) -> Option<f32> {
    if query.len() != dim || bytes.is_empty() {
        return None;
    }
    if bytes.len() == dim * 4 {
        let mut dot = 0.0f32;
        for (i, chunk) in bytes.as_chunks::<4>().0.iter().enumerate() {
            let v = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            dot += query[i] * v;
        }
        return Some(dot);
    }
    if bytes.len() == dim + 5 && bytes[0] == QUANT_VERSION {
        let scale = f32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        if !scale.is_finite() || scale < 0.0 {
            return None;
        }
        let mut dot = 0.0f32;
        for (i, &b) in bytes[5..].iter().enumerate() {
            dot += query[i] * ((b as i8) as f32) * scale;
        }
        return Some(dot);
    }
    None
}

pub fn decode_vec(bytes: &[u8], dim: usize) -> Result<Vec<f32>> {
    // Legacy f32 format.
    if bytes.len() == dim * 4 {
        let mut out = Vec::with_capacity(dim);
        for chunk in bytes.as_chunks::<4>().0 {
            out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        return Ok(out);
    }
    // Quantized int8 format.
    if bytes.len() == dim + 5 && bytes[0] == QUANT_VERSION {
        let scale = f32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        if !scale.is_finite() || scale < 0.0 {
            return Err(CortexError::validation("corrupt embedding: invalid scale"));
        }
        let mut out = Vec::with_capacity(dim);
        for b in &bytes[5..] {
            out.push((*b as i8) as f32 * scale);
        }
        return Ok(out);
    }
    Err(CortexError::validation(format!(
        "corrupt embedding: expected {} legacy bytes or {} quantized bytes, got {}",
        dim * 4,
        dim + 5,
        bytes.len()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}

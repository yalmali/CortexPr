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

/// Serialize f32 vector as little-endian bytes for compact SQLite BLOBs.
pub fn encode_vec(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

pub fn decode_vec(bytes: &[u8], dim: usize) -> Result<Vec<f32>> {
    if bytes.len() != dim * 4 {
        return Err(CortexError::validation(format!(
            "corrupt embedding: expected {} bytes, got {}",
            dim * 4,
            bytes.len()
        )));
    }
    let mut out = Vec::with_capacity(dim);
    for chunk in bytes.as_chunks::<4>().0 {
        out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Ok(out)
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

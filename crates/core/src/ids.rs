use crate::error::{CortexError, Result};

const HEX: &[u8; 16] = b"0123456789abcdef";

fn random_hex(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf)
        .map_err(|e| CortexError::Security(format!("random source unavailable: {}", e)))?;
    let mut out = String::with_capacity(bytes * 2);
    for b in buf {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    Ok(out)
}

/// Node / snapshot / verification identifiers: short, URL-safe, 64-bit random.
pub fn new_id(prefix: &str) -> Result<String> {
    Ok(format!("{}_{}", prefix, random_hex(8)?))
}

pub fn is_valid_id(id: &str) -> bool {
    let Some((prefix, rest)) = id.split_once('_') else {
        return false;
    };
    !prefix.is_empty()
        && prefix.len() <= 4
        && prefix.bytes().all(|b| b.is_ascii_lowercase())
        && rest.len() == 16
        && rest.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Deterministic short hex digest for content hashing and project ids.
pub fn short_hash(parts: &[&[u8]]) -> String {
    let mut hasher = blake3::Hasher::new();
    for p in parts {
        hasher.update(&(p.len() as u64).to_le_bytes());
        hasher.update(p);
    }
    let digest = hasher.finalize();
    let hex = digest.to_hex();
    hex[..12].to_string()
}

/// `full_hash` of a file of any size, without holding it in memory.
pub(crate) fn file_hash(path: &std::path::Path) -> std::io::Result<String> {
    let mut hasher = blake3::Hasher::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut hasher)?;
    Ok(hasher.finalize().to_hex().to_string())
}

pub fn full_hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

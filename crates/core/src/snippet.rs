//! Query-aware, block/fence-aware bounded snippets.
//!
//! Callers pass already-sanitized text. This module only selects a bounded
//! contiguous window around query matches; it never produces new text beyond
//! ellipses and never widens the character budget.

use crate::skill_route::fold_ascii;
use crate::store::query_tokens;
use crate::util::{collapse_ws, truncate_chars, truncate_words};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Paragraph,
    Fence,
}

#[derive(Debug, Clone, Copy)]
struct Block {
    start: usize,
    end: usize,
    kind: BlockKind,
}

#[derive(Debug, Clone)]
struct Token {
    start_char: usize,
    end_char: usize,
    folded: String,
}

fn line_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in text.char_indices() {
        if ch == '\n' {
            let mut end = idx;
            if end > start && text.as_bytes()[end - 1] == b'\r' {
                end -= 1;
            }
            spans.push((start, end));
            start = idx + 1;
        }
    }
    let mut end = text.len();
    if end > start && text.as_bytes().get(end - 1) == Some(&b'\r') {
        end -= 1;
    }
    spans.push((start, end));
    spans
}

fn fence_open(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start();
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|c| *c == first).count();
    (count >= 3).then_some((first, count))
}

fn fence_close(line: &str, ch: char, len: usize) -> bool {
    let trimmed = line.trim();
    let count = trimmed.chars().take_while(|c| *c == ch).count();
    count >= len && trimmed.chars().skip(count).all(|c| c.is_whitespace())
}

fn parse_blocks(text: &str) -> Vec<Block> {
    let spans = line_spans(text);
    let mut blocks = Vec::new();
    let mut i = 0usize;
    while i < spans.len() {
        let (start, end) = spans[i];
        let line = &text[start..end];
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        if let Some((ch, len)) = fence_open(line) {
            let block_start = start;
            let mut block_end = end;
            i += 1;
            while i < spans.len() {
                let (cs, ce) = spans[i];
                block_end = ce;
                let is_close = fence_close(&text[cs..ce], ch, len);
                i += 1;
                if is_close {
                    break;
                }
            }
            blocks.push(Block {
                start: block_start,
                end: block_end,
                kind: BlockKind::Fence,
            });
        } else {
            let block_start = start;
            let mut block_end = end;
            i += 1;
            while i < spans.len() {
                let (ns, ne) = spans[i];
                let next = &text[ns..ne];
                if next.trim().is_empty() || fence_open(next).is_some() {
                    break;
                }
                block_end = ne;
                i += 1;
            }
            blocks.push(Block {
                start: block_start,
                end: block_end,
                kind: BlockKind::Paragraph,
            });
        }
    }
    blocks
}

fn tokens_with_chars(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut current_start = 0usize;
    let mut char_idx = 0usize;
    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            if current.is_empty() {
                current_start = char_idx;
            }
            if ch.is_ascii() {
                current.push(ch.to_ascii_lowercase());
            } else {
                current.push_str(&fold_ascii(ch.encode_utf8(&mut [0; 4])));
            }
        } else if !current.is_empty() {
            out.push(Token {
                start_char: current_start,
                end_char: char_idx,
                folded: std::mem::take(&mut current),
            });
        }
        char_idx += 1;
    }
    if !current.is_empty() {
        out.push(Token {
            start_char: current_start,
            end_char: char_idx,
            folded: current,
        });
    }
    out
}

fn effective_terms(query: &str) -> Vec<String> {
    // Many people type Turkish without its letters: `gorev` for `görev`.
    let mut terms: Vec<String> = query_tokens(query).iter().map(|t| fold_ascii(t)).collect();
    if terms.is_empty() {
        terms = tokens_with_chars(query)
            .into_iter()
            .map(|t| t.folded)
            .filter(|t| !t.is_empty())
            .collect();
    }
    terms.sort();
    terms.dedup();
    terms
}

fn token_matches(token: &str, term: &str) -> bool {
    if token == term {
        return true;
    }
    let term_len = term.chars().count();
    if term_len >= 3 && token.contains(term) {
        return true;
    }
    let token_len = token.chars().count();
    token_len >= 4 && term_len == token_len + 1 && term.starts_with(token)
}

/// Distinct query terms present in sanitized `text`, in deterministic order,
/// capped by `limit` and shortened to `max_chars`.
pub fn matched_terms(text: &str, query: &str, limit: usize, max_chars: usize) -> Vec<String> {
    let terms = effective_terms(query);
    if terms.is_empty() || limit == 0 || max_chars == 0 {
        return Vec::new();
    }
    let tokens: Vec<String> = tokens_with_chars(text)
        .into_iter()
        .map(|t| t.folded)
        .collect();
    let mut out = Vec::new();
    for term in terms {
        if tokens
            .iter()
            .any(|token| token_matches(token, &term) || token_matches(&term, token))
        {
            out.push(truncate_chars(&term, max_chars));
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

/// Number of distinct query terms present in sanitized `text`.
pub fn query_match_score(text: &str, query: &str) -> usize {
    let terms = effective_terms(query);
    if terms.is_empty() {
        return 0;
    }
    let mut matched = vec![false; terms.len()];
    for token in tokens_with_chars(text) {
        for (idx, term) in terms.iter().enumerate() {
            if !matched[idx] && token_matches(&token.folded, term) {
                matched[idx] = true;
            }
        }
    }
    matched.into_iter().filter(|m| *m).count()
}

fn bounded_window(text: &str, focus_start: usize, focus_end: usize, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    if n <= max_chars {
        return text.trim().to_string();
    }
    let content_budget = max_chars.saturating_sub(2).max(1);
    let focus_mid = (focus_start + focus_end) / 2;
    let mut start = focus_mid.saturating_sub(content_budget / 2);
    if start + content_budget > n {
        start = n.saturating_sub(content_budget);
    }
    let mut end = (start + content_budget).min(n);
    if start > 0 {
        let mut s = start;
        while s < focus_start && !chars[s].is_whitespace() {
            s += 1;
        }
        if s < focus_start {
            start = s;
        }
    }
    if end < n {
        let mut e = end;
        while e > focus_end.min(n.saturating_sub(1)) && !chars[e - 1].is_whitespace() {
            e -= 1;
        }
        if e > focus_start {
            end = e;
        }
    }
    if end <= start {
        start = focus_start.min(n.saturating_sub(1));
        end = n.min(start + content_budget.max(1));
    }
    let slice: String = chars[start..end].iter().collect();
    let trimmed = slice.trim();
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(trimmed);
    if end < n {
        out.push('…');
    }
    truncate_chars(&out, max_chars)
}

fn synthetic_close(open_line: &str, ch: char, len: usize) -> String {
    let indent_len = open_line.chars().take_while(|c| c.is_whitespace()).count();
    let mut out: String = std::iter::repeat_n(' ', indent_len).collect();
    out.extend(std::iter::repeat_n(ch, len));
    out
}

fn fence_window(block: &str, focus_start: usize, focus_end: usize, max_chars: usize) -> String {
    let lines: Vec<&str> = block.lines().collect();
    if lines.is_empty() {
        return String::new();
    }
    let open_line = lines[0].trim_end();
    let (fence_ch, fence_len) = fence_open(open_line).unwrap_or(('`', 3));
    let has_close = lines.len() >= 2 && fence_close(lines[lines.len() - 1], fence_ch, fence_len);
    let close_owned;
    let close_line = if has_close {
        lines[lines.len() - 1].trim_end()
    } else {
        close_owned = synthetic_close(open_line, fence_ch, fence_len);
        close_owned.as_str()
    };
    let total_chars = block.chars().count();
    if total_chars <= max_chars && has_close {
        return block.trim().to_string();
    }
    let inner = if has_close {
        if lines.len() > 2 {
            lines[1..lines.len() - 1].join("\n")
        } else {
            String::new()
        }
    } else if lines.len() > 1 {
        lines[1..].join("\n")
    } else {
        String::new()
    };
    let open_display = if open_line.chars().count() > (max_chars / 3).max(8) {
        truncate_chars(open_line, (max_chars / 3).max(8))
    } else {
        open_line.to_string()
    };
    let open_chars = open_display.chars().count();
    let close_chars = close_line.chars().count();
    let overhead = open_chars + close_chars + 2;
    if max_chars <= overhead + 8 {
        return truncate_chars(&collapse_ws(block), max_chars);
    }
    let inner_budget = max_chars - overhead;
    let open_prefix_chars = open_line.chars().count() + 1;
    let inner_focus_start = focus_start.saturating_sub(open_prefix_chars);
    let inner_focus_end = focus_end
        .saturating_sub(open_prefix_chars)
        .max(inner_focus_start + 1);
    let inner_window = bounded_window(&inner, inner_focus_start, inner_focus_end, inner_budget);
    let mut out = String::new();
    out.push_str(&open_display);
    out.push('\n');
    out.push_str(&inner_window);
    out.push('\n');
    out.push_str(close_line);
    truncate_chars(&out, max_chars)
}

/// Pick the best paragraph or fenced-code block containing query terms and
/// return a bounded window around the match. When no query term occurs, falls
/// back to the beginning of the collapsed text (the legacy excerpt behavior).
/// Input must already be sanitized; the result never exceeds `max_chars`.
pub fn select_snippet(text: &str, query: &str, max_chars: usize) -> String {
    if max_chars == 0 || text.trim().is_empty() {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.trim().to_string();
    }
    let terms = effective_terms(query);
    if terms.is_empty() {
        return truncate_words(&collapse_ws(text), max_chars);
    }
    // Positions are counted in the text and used in its joined lines.
    let text = &text.replace("\r\n", "\n");
    let blocks = parse_blocks(text);
    let mut best: Option<(usize, usize, usize, usize, usize)> = None;
    for (idx, block) in blocks.iter().enumerate() {
        let slice = &text[block.start..block.end];
        let mut matched = vec![false; terms.len()];
        let mut occurrences = 0usize;
        let mut first: Option<(usize, usize)> = None;
        for token in tokens_with_chars(slice) {
            let mut hit = false;
            for (ti, term) in terms.iter().enumerate() {
                if token_matches(&token.folded, term) {
                    matched[ti] = true;
                    hit = true;
                }
            }
            if hit {
                occurrences += 1;
                if first.is_none() {
                    first = Some((token.start_char, token.end_char));
                }
            }
        }
        let distinct = matched.into_iter().filter(|m| *m).count();
        if distinct == 0 {
            continue;
        }
        let Some((fs, fe)) = first else {
            continue;
        };
        let candidate = (distinct, occurrences, idx, fs, fe);
        if best
            .as_ref()
            .is_none_or(|b| (distinct, occurrences) > (b.0, b.1))
        {
            best = Some(candidate);
        }
    }
    if let Some((_, _, idx, fs, fe)) = best {
        let block = blocks[idx];
        let slice = &text[block.start..block.end];
        return match block.kind {
            BlockKind::Fence => fence_window(slice, fs, fe, max_chars),
            BlockKind::Paragraph => bounded_window(slice, fs, fe, max_chars),
        };
    }
    truncate_words(&collapse_ws(text), max_chars)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_target_paragraph_at_end_of_long_text() {
        let filler = "alpha beta gamma delta epsilon zeta eta theta iota kappa. ".repeat(40);
        let text = format!(
            "{filler}\n\nordinary paragraph.\n\nThe final paragraph mentions Zephyrquartz exactly once.\n"
        );
        let out = select_snippet(&text, "Zephyrquartz", 120);
        assert!(out.contains("Zephyrquartz"), "{out}");
        assert!(out.chars().count() <= 120, "{}", out.chars().count());
        assert!(!out.contains("alpha beta gamma"), "{out}");
    }

    #[test]
    fn turkish_query_terms_are_folded() {
        let filler = "Deneme metni burada tekrar ediyor. ".repeat(40);
        let text = format!("{filler}\n\nSon paragrafta Kullanıcı tercihleri saklanır.\n");
        let out = select_snippet(&text, "kullanici", 100);
        assert!(out.contains("Kullanıcı"), "{out}");
        assert!(out.chars().count() <= 100);
    }

    #[test]
    fn fenced_code_block_keeps_balanced_bounded_fence() {
        let filler = "Paragraph before the code. ".repeat(30);
        let code = format!(
            "```rust\n{}\nlet answer = compute_target_value();\n```",
            (0..12)
                .map(|i| format!("let step_{i} = {i};"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let text = format!("{filler}\n\n{code}\n");
        let free = select_snippet(&text, "compute_target_value", 400);
        assert!(free.contains("compute_target_value"), "{free}");
        assert_eq!(free.matches("```").count(), 2, "{free}");
        assert!(free.contains("let step_0 = 0;"), "{free}");

        let bounded = select_snippet(&text, "compute_target_value", 120);
        assert!(bounded.contains("compute_target_value"), "{bounded}");
        assert_eq!(bounded.matches("```").count(), 2, "{bounded}");
        assert!(
            bounded.chars().count() <= 120,
            "{}",
            bounded.chars().count()
        );
    }

    #[test]
    fn no_match_falls_back_to_bounded_prefix() {
        let text = "Beginning words here. ".repeat(30);
        let out = select_snippet(&text, "nomatchterm", 80);
        assert!(out.starts_with("Beginning words"), "{out}");
        assert!(out.chars().count() <= 80);
    }

    #[test]
    fn matched_terms_fold_diacritics_and_turkish_suffixes_with_caps() {
        let text = "Görev çerez iframe.";
        let terms = matched_terms(text, "gorev çerezlerin iframe", 2, 20);
        assert_eq!(terms, vec!["cerezlerin".to_string(), "gorev".to_string()]);
        let terms = matched_terms(text, "gorev çerezlerin", 4, 6);
        assert_eq!(terms, vec!["cerez…".to_string(), "gorev".to_string()]);
        assert!(matched_terms(text, "", 2, 8).is_empty());
    }
}

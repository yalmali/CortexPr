//! Short ways to read the answers of the server.

use serde_json::Value;

pub trait Read {
    fn text(&self, name: &str) -> &str;
    fn whole(&self, name: &str) -> i64;
    fn real(&self, name: &str) -> f64;
    fn is(&self, name: &str) -> bool;
    fn list(&self, name: &str) -> &[Value];
    fn count(&self, name: &str) -> u64 {
        u64::try_from(self.whole(name)).unwrap_or(0)
    }
}

impl Read for Value {
    fn text(&self, name: &str) -> &str {
        self[name].as_str().unwrap_or_default()
    }
    fn whole(&self, name: &str) -> i64 {
        self[name].as_i64().unwrap_or_default()
    }
    fn real(&self, name: &str) -> f64 {
        self[name].as_f64().unwrap_or_default()
    }
    fn is(&self, name: &str) -> bool {
        self[name] == true
    }
    fn list(&self, name: &str) -> &[Value] {
        self[name].as_array().map_or(&[], Vec::as_slice)
    }
}

/// Marks that turn or hide a part of a text would make a command look like
/// another one.
pub fn exact(text: &str) -> String {
    let hides = |c: char| {
        (c.is_control() && !matches!(c, '\n' | '\t'))
            || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if hides(c) {
            out.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn hidden_marks_are_shown() {
        assert_eq!(
            super::exact("rm \u{202e}a\r\n\tş"),
            "rm \\u{202e}a\\u{d}\n\tş"
        );
    }
}

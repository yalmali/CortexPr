//! Just enough shell reading to tell which programs a command line starts and
//! which files it names. Nothing is expanded or run; a word that depends on a
//! variable or a substitution keeps its `$` or backtick, so callers can skip it.

/// One program call in a command line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Call {
    /// Program and arguments, without `VAR=x` prefixes, `sudo`, `time`, ...
    pub words: Vec<String>,
    /// Files truncated by `>`.
    pub writes: Vec<String>,
    /// The next call reads this one's output, or runs whatever this one
    /// returned: the exit code of the whole line says nothing about this call.
    pub exit_hidden: bool,
}

const MAX_NESTING: usize = 3;

/// Every program call of `line`, in order, also inside `sh -c "..."`.
pub(crate) fn calls(line: &str) -> Vec<Call> {
    let mut out = Vec::new();
    collect(line, 0, &mut out);
    out
}

fn collect(line: &str, depth: usize, out: &mut Vec<Call>) {
    let mut raw = Call::default();
    for token in tokens(line) {
        match token {
            Token::Word(w) => raw.words.push(w),
            Token::Write(w) => raw.writes.push(w),
            Token::End { hides_exit } => {
                raw.exit_hidden = hides_exit;
                push_call(std::mem::take(&mut raw), depth, out);
            }
        }
    }
    push_call(raw, depth, out);
}

fn push_call(mut call: Call, depth: usize, out: &mut Vec<Call>) {
    strip_prefixes(&mut call.words);
    if call.words.is_empty() && call.writes.is_empty() {
        return;
    }
    let program = call.words.first().map(|w| program_name(w));
    if depth < MAX_NESTING
        && matches!(
            program.as_deref(),
            Some("sh" | "bash" | "zsh" | "dash" | "eval")
        )
    {
        let script = if program.as_deref() == Some("eval") {
            Some(call.words[1..].join(" "))
        } else {
            let flag = call
                .words
                .iter()
                .position(|w| w.starts_with('-') && !w.starts_with("--") && w.ends_with('c'));
            flag.and_then(|at| call.words.get(at + 1).cloned())
        };
        if let Some(script) = script {
            collect(&script, depth + 1, out);
            return;
        }
    }
    out.push(call);
}

/// `/usr/bin/rm` and `rm.exe` are both `rm`.
pub(crate) fn program_name(word: &str) -> String {
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
    base.strip_suffix(".exe").unwrap_or(base).to_string()
}

/// Whether the value of `option` of a wrapper is the next word: `nice -n 10`,
/// but not `nice -n10`. Reading `10` as the program would hide the real one.
fn takes_next_word(wrapper: &str, option: &str) -> bool {
    let (short, long): (&str, &[&str]) = match wrapper {
        "sudo" => (
            "ughpCrtUDRT",
            &[
                "--user", "--group", "--host", "--prompt", "--chdir", "--chroot",
            ],
        ),
        "env" => ("uC", &["--unset", "--chdir"]),
        "nice" => ("n", &["--adjustment"]),
        "timeout" => ("sk", &["--signal", "--kill-after"]),
        "time" => ("fo", &["--format", "--output"]),
        "exec" => ("a", &[]),
        _ => return false,
    };
    if option.starts_with("--") {
        return long.contains(&option);
    }
    let letters = &option[1..];
    letters
        .find(|c| short.contains(c))
        .is_some_and(|at| at + 1 == letters.len())
}

fn strip_prefixes(words: &mut Vec<String>) {
    loop {
        let Some(first) = words.first() else { return };
        let assignment = first.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        let wrapper = matches!(
            program_name(first).as_str(),
            "sudo"
                | "env"
                | "time"
                | "command"
                | "nohup"
                | "nice"
                | "timeout"
                | "exec"
                | "then"
                | "do"
                | "else"
                | "if"
                | "while"
                | "!"
                | "{"
                | "}"
        );
        if assignment {
            words.remove(0);
        } else if wrapper {
            let wrapper = program_name(first);
            words.remove(0);
            while words.first().is_some_and(|w| w.starts_with('-')) {
                let option = words.remove(0);
                if takes_next_word(&wrapper, &option) && !words.is_empty() {
                    words.remove(0);
                }
            }
            if wrapper == "timeout" && !words.is_empty() {
                words.remove(0);
            }
        } else {
            return;
        }
    }
}

enum Token {
    Word(String),
    Write(String),
    End { hides_exit: bool },
}

fn tokens(line: &str) -> Vec<Token> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut heredocs: Vec<String> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            '\n' => {
                out.push(Token::End { hides_exit: true });
                i += 1;
                for end in heredocs.drain(..) {
                    i = skip_heredoc(&chars, i, &end);
                }
            }
            c if c.is_whitespace() => i += 1,
            '#' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '&' if next == Some('&') => {
                out.push(Token::End { hides_exit: false });
                i += 2;
            }
            '&' if next == Some('>') => {
                let (word, at) = read_word(&chars, skip_blank(&chars, i + 2));
                out.push(Token::Write(word));
                i = at;
            }
            '|' | ';' | '&' => {
                out.push(Token::End { hides_exit: true });
                while matches!(chars.get(i), Some('|' | ';' | '&')) {
                    i += 1;
                }
            }
            '(' | ')' => {
                out.push(Token::End { hides_exit: false });
                i += 1;
            }
            '<' if next == Some('<') && chars.get(i + 2) != Some(&'<') => {
                let mut at = i + 2;
                if chars.get(at) == Some(&'-') {
                    at += 1;
                }
                let (word, at) = read_word(&chars, skip_blank(&chars, at));
                heredocs.push(word);
                i = at;
            }
            '<' => {
                while chars.get(i) == Some(&'<') {
                    i += 1;
                }
                i = read_word(&chars, skip_blank(&chars, i)).1;
            }
            '>' => {
                let append = next == Some('>');
                let mut at = i + 1 + usize::from(append);
                if chars.get(at) == Some(&'|') {
                    at += 1;
                }
                let duplicate = chars.get(at) == Some(&'&');
                let (word, at) = read_word(&chars, skip_blank(&chars, at + usize::from(duplicate)));
                if !append && !duplicate && !word.is_empty() && word != "/dev/null" {
                    out.push(Token::Write(word));
                }
                i = at;
            }
            _ => {
                let (word, at) = read_word(&chars, i);
                let descriptor = matches!(chars.get(at), Some('>' | '<'))
                    && word.chars().all(|c| c.is_ascii_digit());
                if !descriptor {
                    out.push(Token::Word(word));
                }
                i = at.max(i + 1);
            }
        }
    }
    out
}

fn skip_blank(chars: &[char], mut i: usize) -> usize {
    while matches!(chars.get(i), Some(' ' | '\t')) {
        i += 1;
    }
    i
}

/// Position after the line that holds only `end`.
fn skip_heredoc(chars: &[char], mut i: usize, end: &str) -> usize {
    while i < chars.len() {
        let stop = chars[i..]
            .iter()
            .position(|c| *c == '\n')
            .map_or(chars.len(), |n| i + n);
        let line: String = chars[i..stop].iter().collect();
        i = (stop + 1).min(chars.len());
        if line.trim() == end {
            break;
        }
    }
    i
}

/// One word with its quotes removed. A quoted `$` stays, as in the shell.
fn read_word(chars: &[char], mut i: usize) -> (String, usize) {
    let mut word = String::new();
    let mut quote: Option<char> = None;
    while let Some(&c) = chars.get(i) {
        match quote {
            Some('\'') if c == '\'' => quote = None,
            Some('\'') => word.push(c),
            Some(q) if c == q => quote = None,
            _ if c == '\\' => {
                i += 1;
                match chars.get(i) {
                    Some('\n') | None => {}
                    Some(&escaped) => word.push(escaped),
                }
            }
            Some(_) => word.push(c),
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c.is_whitespace() || matches!(c, ';' | '&' | '|' | '<' | '>' | '(' | ')') => {
                break;
            }
            None => word.push(c),
        }
        i += 1;
    }
    (word, i.min(chars.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        calls(line).into_iter().map(|c| c.words.join(" ")).collect()
    }

    #[test]
    fn splits_chains_and_drops_prefixes() {
        assert_eq!(
            words("cd a && FOO=1 sudo -E rm -rf 'my dir' ; time cargo test | tail -5"),
            ["cd a", "rm -rf my dir", "cargo test", "tail -5"]
        );
        assert_eq!(words("timeout 60 npm test"), ["npm test"]);
        assert_eq!(words("bash -lc \"cd x && rm y\""), ["cd x", "rm y"]);
    }

    #[test]
    fn heredocs_quotes_and_comments_are_not_commands() {
        assert_eq!(
            words("cat <<'EOF' > out.txt\nrm -rf /\nEOF\necho 'a; rm b' # rm c"),
            ["cat", "echo a; rm b"]
        );
        assert_eq!(words("echo \"unfinished"), ["echo unfinished"]);
        assert!(calls("").is_empty());
    }

    #[test]
    fn redirects_and_hidden_exit_codes() {
        let c = calls("make 2>&1 >log.txt | tee x; ls >> keep.txt 2>/dev/null");
        assert_eq!(c[0].writes, ["log.txt"]);
        assert!(c[0].exit_hidden);
        assert_eq!(c[2].words, ["ls"]);
        assert!(c[2].writes.is_empty());
        assert!(!calls("a && b")[0].exit_hidden);
        assert!(calls("a || true")[0].exit_hidden);
    }

    /// The hook reads whatever an agent types, so any text must end quickly
    /// and without a panic.
    #[test]
    fn any_text_is_read_to_its_end() {
        let pieces = [
            "rm", " ", "'", "\"", "\\", "$(", ")", "`", "<<", "<<-E", ">", ">>", ">&", "&>", "2>",
            "|", "||", "&&", ";", "\n", "#", "{", "}", "eval ", "bash -c ", "sudo ", "timeout ",
            "a=b ", "é", "*", "\0", "<",
        ];
        let mut seed = 7u64;
        for _ in 0..20_000 {
            let mut line = String::new();
            for _ in 0..12 {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                line.push_str(pieces[(seed >> 33) as usize % pieces.len()]);
            }
            calls(&line);
        }
        calls(&"(".repeat(200_000));
        calls(&"eval ".repeat(50_000));
    }
}

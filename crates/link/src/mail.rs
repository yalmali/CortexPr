//! The user's mailbox at a provider: read what is new, and send one message.
//!
//! Reading changes nothing there: the folder is opened with EXAMINE and texts
//! are taken with BODY.PEEK, so nothing becomes read, moves or is deleted.
//! Everything that comes in is text of strangers. The password lies in the
//! file of keys and goes only to the two servers of the account.

use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use cortex_core::{CortexError, Result};
use data_encoding::BASE64;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::fetch::{is_local, sockets};
use crate::keys::Keys;
use crate::wire::Wire;

const CONNECT_TIME: Duration = Duration::from_secs(10);
const WHOLE_TIME: Duration = Duration::from_secs(120);
/// Of a message the beginning is taken; the text comes before attachments.
const TAKEN_BYTES: usize = 256 * 1024;
const MAX_LINE: usize = 1024 * 1024;
/// Messages taken at once.
pub const AT_ONCE: usize = 50;
/// The problem of an account whose password is not accepted.
pub const WRONG_PASSWORD: &str = "mail_password";

/// Where a mailbox is. Without its password.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Account {
    /// The mail address.
    pub address: String,
    /// The name to sign in with; for most providers the address.
    pub user: String,
    /// Host and port for reading, such as `imap.example.com:993`.
    pub imap: String,
    /// Host and port for sending; empty if this mailbox only reads.
    pub smtp: String,
}

/// Providers whose servers have other names than `imap.` and `smtp.` with the
/// end of the address.
const PROVIDERS: [(&[&str], &str, &str); 9] = [
    (
        &["gmail.com", "googlemail.com"],
        "imap.gmail.com:993",
        "smtp.gmail.com:465",
    ),
    (
        &["icloud.com", "me.com", "mac.com"],
        "imap.mail.me.com:993",
        "smtp.mail.me.com:587",
    ),
    (
        &["yandex.com", "yandex.com.tr", "yandex.ru", "ya.ru"],
        "imap.yandex.com:993",
        "smtp.yandex.com:465",
    ),
    (
        &["yahoo.com", "ymail.com", "rocketmail.com"],
        "imap.mail.yahoo.com:993",
        "smtp.mail.yahoo.com:465",
    ),
    (
        &["fastmail.com", "fastmail.fm"],
        "imap.fastmail.com:993",
        "smtp.fastmail.com:465",
    ),
    (
        &["gmx.net", "gmx.de", "gmx.at", "gmx.ch"],
        "imap.gmx.net:993",
        "mail.gmx.net:465",
    ),
    (&["gmx.com"], "imap.gmx.com:993", "mail.gmx.com:465"),
    (&["web.de"], "imap.web.de:993", "smtp.web.de:587"),
    (
        &["zoho.com", "zohomail.com"],
        "imap.zoho.com:993",
        "smtp.zoho.com:465",
    ),
];
/// These take no password from a program any more, only a sign-in on a page
/// of Microsoft for programs that are registered there.
const WITHOUT_PASSWORD: [&str; 5] = ["outlook.", "hotmail.", "live.", "msn.", "passport."];

/// One address, without a name around it.
pub fn is_address(text: &str) -> bool {
    let Some((name, domain)) = text.rsplit_once('@') else {
        return false;
    };
    !name.is_empty()
        && domain.contains('.')
        && text.len() <= 254
        && text
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"<>()[],;:\\\"".contains(&b))
        && !name.contains('@')
}

impl Account {
    /// The account of an address, with the servers that its provider has.
    pub fn of(address: &str) -> Result<Self> {
        let address = address.trim().to_string();
        if !is_address(&address) {
            return Err(CortexError::invalid("this is no mail address"));
        }
        let domain = address.rsplit('@').next().unwrap_or_default();
        let domain = domain.to_ascii_lowercase();
        if WITHOUT_PASSWORD.iter().any(|p| domain.starts_with(p)) {
            return Err(CortexError::Unavailable("mail_microsoft".into()));
        }
        let known = PROVIDERS
            .iter()
            .find(|(domains, ..)| domains.contains(&domain.as_str()));
        let (imap, smtp) = match known {
            Some((_, imap, smtp)) => (imap.to_string(), smtp.to_string()),
            None => (format!("imap.{domain}:993"), format!("smtp.{domain}:465")),
        };
        Ok(Self {
            user: address.clone(),
            address,
            imap,
            smtp,
        })
    }
}

/// How far a mailbox was read: the number of its folder, which changes when
/// all others count anew, and the last message.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Mark {
    pub folder: u32,
    pub last: u32,
}

#[derive(Debug, PartialEq)]
pub struct Raw {
    pub number: u32,
    /// The whole message or its beginning.
    pub data: Vec<u8>,
    pub is_cut: bool,
}

#[derive(Debug)]
pub struct Arrived {
    pub mark: Mark,
    pub messages: Vec<Raw>,
    /// There is more; ask again.
    pub more: bool,
}

fn gone() -> CortexError {
    CortexError::Unavailable("the mail server closed the connection".into())
}

fn slow() -> CortexError {
    CortexError::Unavailable("the mail server needs too long to answer".into())
}

fn strange() -> CortexError {
    CortexError::Unavailable("the mail server answers in an unknown way".into())
}

fn failed(e: std::io::Error) -> CortexError {
    match e.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => slow(),
        ErrorKind::InvalidData => CortexError::security(format!("the connection is not safe: {e}")),
        _ => gone(),
    }
}

/// A connection that is spoken over in lines.
struct Talk {
    wire: Wire,
    data: Vec<u8>,
    deadline: Instant,
}

impl Talk {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        self.wire
            .write_all(data)
            .and_then(|()| self.wire.flush())
            .map_err(failed)
    }

    fn more(&mut self) -> Result<()> {
        let left = self.deadline.checked_duration_since(Instant::now());
        let left = left.filter(|l| !l.is_zero()).ok_or_else(slow)?;
        self.wire.set_read_timeout(Some(left))?;
        let mut chunk = [0; 16 * 1024];
        match self.wire.read(&mut chunk) {
            Ok(0) => Err(gone()),
            Ok(n) => {
                self.data.extend_from_slice(&chunk[..n]);
                Ok(())
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => Ok(()),
            Err(e) => Err(failed(e)),
        }
    }

    /// One line without its end.
    fn line(&mut self) -> Result<String> {
        loop {
            if let Some(end) = self.data.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.data.drain(..=end).collect();
                let line = String::from_utf8_lossy(&line);
                return Ok(line.trim_end_matches(['\r', '\n']).to_string());
            }
            if self.data.len() > MAX_LINE {
                return Err(strange());
            }
            self.more()?;
        }
    }

    fn bytes(&mut self, n: usize) -> Result<Vec<u8>> {
        if n > TAKEN_BYTES + MAX_LINE {
            return Err(strange());
        }
        while self.data.len() < n {
            self.more()?;
        }
        Ok(self.data.drain(..n).collect())
    }
}

/// Connect to `host:port`. The ports for it are encrypted from the first byte;
/// on others `start` asks for encryption in the words of the protocol.
fn open(place: &str, start: impl Fn(&mut Talk) -> Result<()>) -> Result<(Talk, bool)> {
    let wrong = || CortexError::invalid("write the mail server as imap.example.com:993");
    let url = Url::parse(&format!("https://{place}")).map_err(|_| wrong())?;
    let (Some(host), true) = (url.host(), url.path() == "/" && url.username().is_empty()) else {
        return Err(wrong());
    };
    let port = url.port_or_known_default().ok_or_else(wrong)?;
    let host = host.to_owned();
    let found = sockets(&url, is_local(&url))?;
    let here = found.iter().all(|a| a.ip().is_loopback());
    let stream = found
        .iter()
        .find_map(|a| TcpStream::connect_timeout(a, CONNECT_TIME).ok())
        .ok_or_else(|| CortexError::Unavailable(format!("nothing answers at {place}")))?;
    stream.set_write_timeout(Some(CONNECT_TIME))?;
    let deadline = Instant::now() + WHOLE_TIME;
    let talk = |wire| Talk {
        wire,
        data: Vec::new(),
        deadline,
    };
    if matches!(port, 993 | 465) {
        return Ok((talk(Wire::encrypted(stream, &host)?), true));
    }
    // A program on this computer, such as a bridge: nobody is on the way.
    if here {
        return Ok((talk(Wire::Plain(stream)), true));
    }
    let mut plain = talk(Wire::Plain(stream.try_clone()?));
    start(&mut plain)?;
    // What came before the encryption could be from somebody on the way.
    if !plain.data.is_empty() {
        return Err(CortexError::security("the mail server is not safe to use"));
    }
    Ok((talk(Wire::encrypted(stream, &host)?), false))
}

/// The password as the provider wants it. Google and Apple show theirs in
/// groups, and only for the eye.
fn plain_password(password: &str) -> Result<String> {
    let password = password.trim();
    let groups: Vec<&str> = password.split(' ').collect();
    let is_shown_in_groups = groups.len() == 4 && groups.iter().all(|g| g.len() == 4);
    if password.is_empty() || password.len() > 1024 || password.chars().any(char::is_control) {
        return Err(CortexError::invalid("this does not look like a password"));
    }
    Ok(if is_shown_in_groups {
        groups.concat()
    } else {
        password.to_string()
    })
}

fn name_of_key(account: &Account) -> String {
    format!("mail:{}", account.address.to_ascii_lowercase())
}

/// Keep the password of this account; it cannot be read back.
pub fn keep_password(keys: &Keys, account: &Account, password: &str) -> Result<()> {
    keys.keep(&name_of_key(account), &plain_password(password)?)
}

pub fn forget_password(keys: &Keys, account: &Account) -> Result<()> {
    keys.forget(&name_of_key(account))
}

fn password(keys: &Keys, account: &Account) -> Result<String> {
    keys.get(&name_of_key(account))?
        .ok_or_else(|| CortexError::Unavailable(WRONG_PASSWORD.into()))
}

// --- Reading ---

struct Mailbox {
    talk: Talk,
    count: u32,
}

/// Lines about a command, with the texts that came in one piece.
type Told = Vec<(String, Vec<Vec<u8>>)>;

impl Mailbox {
    /// One line, with the pieces that it announces.
    fn told(&mut self) -> Result<(String, Vec<Vec<u8>>)> {
        let (mut text, mut pieces) = (self.talk.line()?, Vec::new());
        while let Some(n) = announced(&text) {
            pieces.push(self.talk.bytes(n)?);
            text.push_str(&self.talk.line()?);
            if text.len() > MAX_LINE {
                return Err(strange());
            }
        }
        Ok((text, pieces))
    }

    /// Send a command in parts. Between two of them the server is asked to go
    /// on: so a name or password can have any letters.
    fn ask(&mut self, parts: &[&str]) -> Result<std::result::Result<Told, String>> {
        self.count += 1;
        let tag = format!("c{}", self.count);
        let mut told = Vec::new();
        let ended = |text: &str| -> Option<std::result::Result<(), String>> {
            let answer = text.strip_prefix(&tag)?.strip_prefix(' ')?;
            Some(match answer.split_once(' ') {
                Some(("OK", _)) => Ok(()),
                _ if answer == "OK" => Ok(()),
                _ => Err(answer.chars().take(200).collect()),
            })
        };
        for (at, part) in parts.iter().enumerate() {
            let start = if at == 0 {
                format!("{tag} ")
            } else {
                String::new()
            };
            let next = parts.get(at + 1);
            let end = next.map_or(String::new(), |n| format!("{{{}}}", n.trim_end().len()));
            // The space behind a name that was sent in one piece.
            let line = format!("{start}{part}{end}\r\n");
            self.talk.write(line.as_bytes())?;
            while next.is_some() {
                let one = self.told()?;
                if one.0.starts_with('+') {
                    break;
                }
                if let Some(Err(why)) = ended(&one.0) {
                    return Ok(Err(why));
                }
                told.push(one);
            }
        }
        loop {
            let one = self.told()?;
            match ended(&one.0) {
                Some(Ok(())) => return Ok(Ok(told)),
                Some(Err(why)) => return Ok(Err(why)),
                None => told.push(one),
            }
        }
    }

    fn must(&mut self, command: &str) -> Result<Told> {
        self.ask(&[command])?
            .map_err(|why| CortexError::Unavailable(format!("the mail server says: {why}")))
    }

    fn sign_in(account: &Account, password: &str) -> Result<Self> {
        let start = |talk: &mut Talk| {
            talk.line()?;
            talk.write(b"s STARTTLS\r\n")?;
            loop {
                let line = talk.line()?;
                match line.strip_prefix("s ") {
                    Some(end) if end.starts_with("OK") => return Ok(()),
                    Some(_) => return Err(not_encrypted()),
                    None => {}
                }
            }
        };
        let (mut talk, greets) = open(&account.imap, start)?;
        if greets && !talk.line()?.starts_with("* ") {
            return Err(strange());
        }
        let mut mailbox = Self { talk, count: 0 };
        let user = format!("{} ", account.user);
        match mailbox.ask(&["LOGIN ", &user, password])? {
            Ok(_) => Ok(mailbox),
            // Too many programs at once is another thing than a wrong password.
            Err(why) if why.contains("UNAVAILABLE") || why.contains("LIMIT") => Err(
                CortexError::Unavailable(format!("the mail server says: {why}")),
            ),
            Err(_) => Err(CortexError::Unavailable(WRONG_PASSWORD.into())),
        }
    }
}

fn not_encrypted() -> CortexError {
    CortexError::security("the mail server offers no encrypted connection")
}

/// `… {123}` at the end of a line: so many bytes follow.
fn announced(line: &str) -> Option<usize> {
    let inside = line.strip_suffix('}')?;
    let number = &inside[inside.rfind('{')? + 1..];
    number.trim_end_matches('+').parse().ok()
}

/// The number behind a word, as in `[UIDVALIDITY 17]`.
fn number_behind(told: &Told, word: &str) -> Option<u32> {
    told.iter().find_map(|(line, _)| {
        let at = line.find(word)? + word.len();
        let digits: String = line[at..]
            .trim_start()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        digits.parse().ok()
    })
}

/// What is new since `mark`. The first time that is what came since the day
/// `since`, written as `2-Jan-2027`.
pub fn read(keys: &Keys, account: &Account, mark: Mark, since: &str) -> Result<Arrived> {
    let mut mailbox = Mailbox::sign_in(account, &password(keys, account)?)?;
    let opened = mailbox.must("EXAMINE INBOX")?;
    let folder = number_behind(&opened, "[UIDVALIDITY").ok_or_else(strange)?;
    let is_first = mark.folder != folder;
    let newest = number_behind(&opened, "[UIDNEXT").map_or(0, |n| n.saturating_sub(1));
    let search = if is_first {
        format!("UID SEARCH SINCE {since}")
    } else {
        format!("UID SEARCH UID {}:*", mark.last.saturating_add(1))
    };
    let mut found: Vec<u32> = mailbox
        .must(&search)?
        .iter()
        .filter_map(|(line, _)| line.strip_prefix("* SEARCH"))
        .flat_map(str::split_whitespace)
        .filter_map(|n| n.parse().ok())
        // `*` is the last message, also if it is older.
        .filter(|n| is_first || *n > mark.last)
        .collect();
    found.sort_unstable();
    let more = !is_first && found.len() > AT_ONCE;
    if is_first {
        found = found.split_off(found.len().saturating_sub(AT_ONCE));
    } else {
        found.truncate(AT_ONCE);
    }
    let mut messages = Vec::new();
    let mut done = 0;
    let mut stopped = false;
    for number in &found {
        let told = match mailbox.must(&format!(
            "UID FETCH {number} (BODY.PEEK[]<0.{TAKEN_BYTES}>)"
        )) {
            Ok(told) => told,
            // On a slow line the rest comes with the next look.
            Err(_) if done > 0 => {
                stopped = true;
                break;
            }
            Err(e) => return Err(e),
        };
        done = *number;
        let own = told
            .into_iter()
            .find(|(line, pieces)| line.contains("BODY[]") && !pieces.is_empty());
        // One that was deleted meanwhile has none.
        if let Some((_, mut pieces)) = own {
            let data = pieces.swap_remove(0);
            messages.push(Raw {
                number: *number,
                is_cut: data.len() >= TAKEN_BYTES,
                data,
            });
        }
    }
    let last = if stopped {
        done
    } else {
        // Good manners; what was read counts without it.
        let _ = mailbox.must("LOGOUT");
        done.max(if is_first { newest } else { mark.last })
    };
    Ok(Arrived {
        mark: Mark { folder, last },
        messages,
        more: more || stopped,
    })
}

// --- Sending ---

/// A message as the user approved it.
#[derive(Debug, Default)]
pub struct Letter<'a> {
    pub to: &'a [String],
    pub cc: &'a [String],
    pub subject: &'a str,
    pub text: &'a str,
    /// `Message-ID` of what it answers.
    pub answers: &'a str,
    /// The time as mail has it: `Wed, 30 Dec 2026 20:15:00 +0300`.
    pub date: &'a str,
    /// Random, for its own `Message-ID`.
    pub id: &'a str,
}

#[derive(Debug)]
pub enum NotSent {
    /// Certainly nothing went out.
    No(CortexError),
    /// The connection ended while the server was taking it.
    Unknown,
}

impl From<CortexError> for NotSent {
    fn from(e: CortexError) -> Self {
        Self::No(e)
    }
}

/// The title of a message, in letters that every mail server carries.
fn encoded(text: &str) -> String {
    if text.bytes().all(|b| (b' '..=b'~').contains(&b)) && !text.contains("=?") && text.len() < 900
    {
        return text.to_string();
    }
    let mut parts = vec![String::new()];
    for c in text.chars() {
        // An encoded word has at most 75 letters.
        if parts.last().is_some_and(|p| p.len() + c.len_utf8() > 39) {
            parts.push(String::new());
        }
        if let Some(part) = parts.last_mut() {
            part.push(c);
        }
    }
    let words = parts
        .iter()
        .map(|p| format!("=?UTF-8?B?{}?=", BASE64.encode(p.as_bytes())));
    words.collect::<Vec<_>>().join("\r\n ")
}

fn written(from: &str, letter: &Letter) -> Result<String> {
    let all = letter.to.iter().chain(letter.cc);
    if letter.to.is_empty() || !all.clone().all(|a| is_address(a)) {
        return Err(CortexError::invalid("one of the mail addresses is none"));
    }
    let is_line = |text: &str| !text.chars().any(char::is_control);
    let answers = letter.answers;
    if !is_line(letter.subject) || !is_line(answers) || !answers.is_ascii() || !is_line(letter.date)
    {
        return Err(CortexError::invalid("the title has to be one line"));
    }
    let domain = from.rsplit('@').next().unwrap_or("localhost");
    let mut head = format!(
        "From: {from}\r\nTo: {}\r\n",
        letter.to.join(",\r\n ").trim_end()
    );
    if !letter.cc.is_empty() {
        head.push_str(&format!("Cc: {}\r\n", letter.cc.join(",\r\n ")));
    }
    head.push_str(&format!(
        "Subject: {}\r\nDate: {}\r\nMessage-ID: <{}@{domain}>\r\n",
        encoded(letter.subject),
        letter.date,
        letter.id
    ));
    if !answers.is_empty() {
        head.push_str(&format!(
            "In-Reply-To: {answers}\r\nReferences: {answers}\r\n"
        ));
    }
    head.push_str(
        "MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n",
    );
    let text = letter.text.replace("\r\n", "\n").replace('\n', "\r\n");
    let text = BASE64.encode(text.as_bytes());
    // In base64 no line begins with a dot, which would end the message.
    for line in text.as_bytes().chunks(76) {
        head.push_str(&String::from_utf8_lossy(line));
        head.push_str("\r\n");
    }
    Ok(head)
}

/// The answer of a mail server for sending: its number and its lines.
fn heard(talk: &mut Talk) -> Result<(u16, Vec<String>)> {
    let mut lines = Vec::new();
    loop {
        let line = talk.line()?;
        let code = line.get(..3).and_then(|c| c.parse().ok());
        let code: u16 = code.ok_or_else(strange)?;
        let goes_on = line.as_bytes().get(3) == Some(&b'-');
        lines.push(line.get(4..).unwrap_or_default().to_string());
        if !goes_on {
            return Ok((code, lines));
        }
        if lines.len() > 200 {
            return Err(strange());
        }
    }
}

fn say(talk: &mut Talk, line: &str) -> Result<(u16, Vec<String>)> {
    talk.write(format!("{line}\r\n").as_bytes())?;
    heard(talk)
}

fn wants(answer: (u16, Vec<String>), from: u16) -> Result<Vec<String>> {
    if (from..from + 100).contains(&answer.0) {
        return Ok(answer.1);
    }
    let why: String = answer.1.join(" ").chars().take(200).collect();
    Err(CortexError::Unavailable(format!(
        "the mail server says: {} {why}",
        answer.0
    )))
}

const HELLO: &str = "EHLO [127.0.0.1]";

fn sender(account: &Account, password: &str) -> Result<Talk> {
    let start = |talk: &mut Talk| {
        wants(heard(talk)?, 200)?;
        wants(say(talk, HELLO)?, 200)?;
        match say(talk, "STARTTLS")?.0 {
            220 => Ok(()),
            _ => Err(not_encrypted()),
        }
    };
    let (mut talk, greets) = open(&account.smtp, start)?;
    if greets {
        wants(heard(&mut talk)?, 200)?;
    }
    let offers = wants(say(&mut talk, HELLO)?, 200)?;
    let ways = offers.iter().find_map(|l| l.strip_prefix("AUTH "));
    let ways = ways.unwrap_or_default().to_ascii_uppercase();
    let (code, why) = if ways.split(' ').any(|w| w == "PLAIN") || ways.is_empty() {
        let both = format!("\0{}\0{password}", account.user);
        say(
            &mut talk,
            &format!("AUTH PLAIN {}", BASE64.encode(both.as_bytes())),
        )?
    } else {
        let mut last = say(&mut talk, "AUTH LOGIN")?;
        for part in [&account.user, password] {
            if last.0 == 334 {
                last = say(&mut talk, &BASE64.encode(part.as_bytes()))?;
            }
        }
        last
    };
    match code {
        235 => Ok(talk),
        535 | 534 => Err(CortexError::Unavailable(WRONG_PASSWORD.into())),
        _ => Err(wants((code, why), 200).err().unwrap_or_else(strange)),
    }
}

/// Send one message, once.
pub fn send(keys: &Keys, account: &Account, letter: &Letter) -> std::result::Result<(), NotSent> {
    if account.smtp.is_empty() {
        return Err(CortexError::invalid("this mailbox has no server for sending").into());
    }
    let message = written(&account.address, letter)?;
    let mut talk = sender(account, &password(keys, account)?)?;
    wants(
        say(&mut talk, &format!("MAIL FROM:<{}>", account.address))?,
        200,
    )?;
    for to in letter.to.iter().chain(letter.cc) {
        wants(say(&mut talk, &format!("RCPT TO:<{to}>"))?, 200)?;
    }
    wants(say(&mut talk, "DATA")?, 300)?;
    // From here on it may arrive although the answer does not.
    let taken = talk
        .write(format!("{message}.\r\n").as_bytes())
        .and_then(|()| heard(&mut talk))
        .map_err(|_| NotSent::Unknown)?;
    wants(taken, 200)?;
    let _ = say(&mut talk, "QUIT");
    Ok(())
}

/// Whether both servers take this password; nothing is read or sent.
pub fn try_out(account: &Account, password: &str) -> Result<()> {
    let password = plain_password(password)?;
    let _ = Mailbox::sign_in(account, &password)?.must("LOGOUT");
    if !account.smtp.is_empty() {
        let _ = say(&mut sender(account, &password)?, "QUIT");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_servers_of_an_address_are_known() {
        let account = Account::of(" ada@gmail.com ").unwrap();
        assert_eq!(account.imap, "imap.gmail.com:993");
        let account = Account::of("ada@Example.org").unwrap();
        assert_eq!(account.smtp, "smtp.example.org:465");
        assert_eq!(account.user, "ada@Example.org");
        for wrong in ["ada", "a@b@c.org", "Ada <ada@x.org>", "@x.org", "a b@x.org"] {
            assert!(Account::of(wrong).is_err(), "{wrong}");
        }
        let why = Account::of("ada@hotmail.com").unwrap_err().to_string();
        assert!(why.contains("mail_microsoft"), "{why}");
    }

    #[test]
    fn a_letter_has_nothing_that_was_smuggled_in() {
        let to = ["b@example.org".to_string()];
        let letter = Letter {
            to: &to,
            subject: "Çay saati, yarın öğleden sonra bahçede hep birlikte",
            text: ".\nMerhaba\r\n",
            date: "Wed, 30 Dec 2026 20:15:00 +0300",
            id: "x1",
            ..Letter::default()
        };
        let mail = written("a@example.org", &letter).unwrap();
        assert!(mail.is_ascii());
        assert!(mail.lines().all(|l| l.len() <= 76 && l != "."), "{mail}");
        let body = mail.split("\r\n\r\n").nth(1).unwrap().replace("\r\n", "");
        assert_eq!(BASE64.decode(body.as_bytes()).unwrap(), b".\r\nMerhaba\r\n");
        for bad in [
            Letter {
                subject: "x\r\nBcc: c@example.org",
                ..letter
            },
            Letter {
                to: &["b@example.org>\r\nRCPT TO:<c@x.org".to_string()],
                ..letter
            },
            Letter { to: &[], ..letter },
        ] {
            assert!(written("a@example.org", &bad).is_err());
        }
    }

    #[test]
    fn passwords_shown_in_groups_are_put_together() {
        assert_eq!(
            plain_password("abcd efgh ijkl mnop ").unwrap(),
            "abcdefghijklmnop"
        );
        assert_eq!(plain_password("my own word").unwrap(), "my own word");
        assert!(plain_password("a\nb").is_err());
    }

    #[test]
    fn a_piece_is_announced_at_the_end_of_a_line() {
        assert_eq!(announced("* 1 FETCH (BODY[]<0> {12}"), Some(12));
        assert_eq!(announced("* OK {no}"), None);
        assert_eq!(announced("* 1 FETCH (UID 3)"), None);
    }
}

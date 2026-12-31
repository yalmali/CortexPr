//! Connections that this server reads by itself: feeds of news and calendars
//! of others.
//!
//! Each one says honestly how it does: when it was last asked, when that last
//! worked, and why not. Everything that comes in is text of strangers; it is
//! stored as plain text and never as something to run or to follow.

use std::time::Duration;

use anyhow::Result;
use cortex_core::CortexError;
use cortex_link::fetch::{Fetched, Known, Page, fetch};
use cortex_link::mail::Mark;
use feed_rs::model::{Entry, Feed};
use quick_xml::events::Event;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use crate::calendar;
use crate::store::{ServerStore, now_ms};

const MINUTE: i64 = 60_000;
/// How often a source is asked, in minutes.
const USUAL: i64 = 60;
pub const FASTEST: i64 = 15;
const SLOWEST: i64 = 7 * 24 * 60;
/// One that does not work is asked less often, but at least once a day.
const LONGEST_PAUSE: i64 = 24 * 60;
/// Failures after which it counts as broken.
const BROKEN: i64 = 3;
/// A feed without anything new for this long may have ended.
const QUIET: i64 = 90 * 24 * 60 * MINUTE;
const MAX_SOURCES: i64 = 500;
/// Newest entries taken at once, and kept of one source.
const MAX_ENTRIES: usize = 300;
const KEPT_ENTRIES: i64 = 1_000;
/// Texts are deleted after this time; title and note stay.
const KEPT_TEXT: i64 = 90 * 24 * 60 * MINUTE;
const MAX_TEXT_CHARS: usize = 20_000;
const MAX_LINE_CHARS: usize = 300;
/// Entries of a new source that the model reads; the others are old.
const FIRST_READ: usize = 3;
/// The same for one that sends many at once.
const MOST_READ: usize = 20;
const MAX_LISTED: i64 = 100;

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub id: i64,
    /// `feed`, `calendar` or `mail`.
    pub kind: String,
    pub title: String,
    pub address: String,
    /// Minutes between two looks.
    pub every: i64,
    /// Whether the model reads what is new.
    pub reads: bool,
    pub on: bool,
    pub by_agent: bool,
    pub checked_at: Option<i64>,
    pub ok_at: Option<i64>,
    pub next_at: i64,
    pub failures: i64,
    /// Why the last look failed; empty if it worked.
    pub problem: String,
    /// `works`, `shaky`, `broken`, `quiet`, `new`, `off`, or `proposed` by the agent.
    pub state: String,
    pub newest_at: Option<i64>,
    pub unseen: i64,
    /// What the model read last.
    pub last_read: Option<LastRead>,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LastRead {
    pub id: i64,
    pub title: String,
    pub at: i64,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: i64,
    pub source: i64,
    pub source_title: String,
    /// `feed` or `mail`.
    pub kind: String,
    pub title: String,
    pub address: String,
    pub author: String,
    pub published_at: Option<i64>,
    pub found_at: i64,
    /// Whether the owner opened it. That the model read it is another thing.
    pub seen: bool,
    /// Empty, `waiting`, `done` or `failed`.
    pub note_state: String,
    /// What the model thought of it, or why it could not read it.
    pub note: serde_json::Value,
    pub note_at: Option<i64>,
    pub model: String,
    /// Only for a single one.
    pub text: String,
}

/// An entry of a feed as it is stored.
#[derive(Debug, PartialEq)]
pub(crate) struct New {
    pub key: String,
    pub title: String,
    pub address: String,
    pub author: String,
    pub published_at: Option<i64>,
    pub text: String,
}

/// Whose entries are listed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum From {
    Source(i64),
    Feeds,
    Mail,
    /// The mailboxes that the owner opened to the model.
    OpenMail,
}

impl From {
    fn filter(self) -> String {
        match self {
            Self::Source(id) => format!("s.id = {id}"),
            Self::Feeds => "s.kind <> 'mail'".into(),
            Self::Mail => "s.kind = 'mail'".into(),
            Self::OpenMail => "s.kind = 'mail' AND s.reads".into(),
        }
    }
}

/// What an address turned out to be.
pub(crate) enum Content {
    Feed {
        title: String,
        entries: Vec<New>,
    },
    Calendar {
        title: String,
        body: String,
    },
    Mail {
        /// The account, as it was.
        body: String,
        entries: Vec<New>,
        mark: Mark,
        more: bool,
    },
}

#[derive(Debug, PartialEq)]
pub enum NotAdded {
    /// Neither a feed nor a calendar, and the page names none.
    NoFeed,
    Exists,
    TooMany,
    Unreachable(String),
}

pub(crate) fn one_line(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").chars().take(MAX_LINE_CHARS).collect()
}

/// Without letters that are not seen but can hide or turn around text.
fn is_visible(c: char) -> bool {
    !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}'
        | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
        && (!c.is_control() || matches!(c, '\n' | '\t'))
}

/// The text of a page without its markup.
pub fn plain_text(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        text.push_str(&rest[..at]);
        rest = &rest[at..];
        // A comment can contain `>`.
        let (end, skipped) = if rest.starts_with("<!--") {
            (rest.find("-->").map(|e| e + 3), None)
        } else if !rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || "/!?".contains(c)) {
            text.push('<');
            (Some(1), None)
        } else {
            let name: String = rest[1..]
                .chars()
                .take_while(|c| *c == '/' || c.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase();
            if matches!(
                name.trim_matches('/'),
                "p" | "br" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "blockquote" | "pre"
            ) {
                text.push('\n');
            }
            let hidden = matches!(name.as_str(), "script" | "style" | "template" | "svg");
            (
                rest.find('>').map(|e| e + 1),
                hidden.then(|| format!("</{name}")),
            )
        };
        rest = end.map_or("", |e| &rest[e..]);
        if let Some(close) = skipped {
            let lower = rest.to_ascii_lowercase();
            rest = lower.find(&close).map_or("", |at| &rest[at..]);
        }
    }
    text.push_str(rest);
    let text = unescape(&text);
    let mut clean = String::new();
    for line in text.lines() {
        let line: String = line.chars().filter(|c| is_visible(*c)).collect();
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            if !clean.is_empty() && !clean.ends_with("\n\n") {
                clean.push('\n');
            }
        } else {
            clean.push_str(&line);
            clean.push('\n');
        }
    }
    clean.trim().chars().take(MAX_TEXT_CHARS).collect()
}

/// `&uuml;` and `&#252;`; what is none stays as it is.
fn unescape(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        plain.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.bytes().take(33).position(|b| b == b';');
        let found = end.and_then(|end| {
            quick_xml::escape::unescape_with(&rest[..=end], quick_xml::escape::resolve_html5_entity)
                .ok()
                .map(|c| (end, c.into_owned()))
        });
        match found {
            Some((end, c)) => {
                plain.push_str(&c);
                rest = &rest[end + 1..];
            }
            None => {
                plain.push('&');
                rest = &rest[1..];
            }
        }
    }
    plain.push_str(rest);
    plain
}

fn entry(entry: Entry) -> New {
    let link = entry
        .links
        .iter()
        .find(|l| l.rel.as_deref().is_none_or(|r| r == "alternate"))
        .or(entry.links.first())
        .map(|l| l.href.clone())
        .filter(|l| l.starts_with("https://") || l.starts_with("http://"));
    let summary = entry.summary.map(|s| s.content).unwrap_or_default();
    let content = entry.content.and_then(|c| c.body).unwrap_or_default();
    let media = entry
        .media
        .into_iter()
        .find_map(|m| m.description.map(|d| d.content))
        .unwrap_or_default();
    let longest = [content, summary, media]
        .into_iter()
        .max_by_key(String::len)
        .unwrap_or_default();
    let text = plain_text(&longest);
    let title = one_line(&plain_text(
        &entry.title.map(|t| t.content).unwrap_or_default(),
    ));
    let title = if title.is_empty() {
        text.lines().next().map(one_line).unwrap_or_default()
    } else {
        title
    };
    let time = entry.published.or(entry.updated);
    New {
        key: entry.id,
        title,
        address: link.unwrap_or_default(),
        author: one_line(
            entry
                .authors
                .first()
                .map_or("", |a| a.name.as_deref().unwrap_or_default()),
        ),
        published_at: time.map(|t| t.timestamp().as_millisecond()),
        text,
    }
}

/// Newest first, as most feeds have it anyway.
fn entries(feed: Feed) -> Vec<New> {
    let mut entries: Vec<New> = feed.entries.into_iter().map(entry).collect();
    entries.sort_by_key(|e| std::cmp::Reverse(e.published_at));
    entries.truncate(MAX_ENTRIES);
    entries
}

fn understand(page: &Page) -> Option<Content> {
    let start = page.body.iter().position(|b| !b.is_ascii_whitespace())?;
    let body = page.body[start..]
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(&page.body[start..]);
    if body.len() > 15 && body[..15].eq_ignore_ascii_case(b"BEGIN:VCALENDAR") {
        let body = String::from_utf8_lossy(body).into_owned();
        let title = calendar::title(&body)?;
        // If its content breaks the reader, that happens here and not on each
        // look at the calendar.
        calendar::try_out(&body);
        return Some(Content::Calendar { title, body });
    }
    let parser = feed_rs::parser::Builder::new()
        .base_uri(Some(&page.address))
        .build();
    let feed = parser.parse(body).ok()?;
    Some(Content::Feed {
        title: one_line(&plain_text(
            feed.title.as_ref().map_or("", |t| t.content.as_str()),
        )),
        entries: entries(feed),
    })
}

/// The feed that a page names in its head.
fn named_feed(page: &Page) -> Option<String> {
    let html = String::from_utf8_lossy(&page.body);
    let base = cortex_link::fetch::clean(&page.address).ok()?;
    html.split('<').find_map(|tag| {
        let tag = tag.split('>').next()?;
        let small = tag.to_ascii_lowercase();
        let is_feed = small.starts_with("link")
            && small.contains("alternate")
            && [
                "application/rss+xml",
                "application/atom+xml",
                "application/feed+json",
            ]
            .iter()
            .any(|kind| small.contains(kind));
        if !is_feed {
            return None;
        }
        let at = small.find("href=")? + "href=".len();
        let quote = tag[at..].chars().next().filter(|c| "\"'".contains(*c));
        let value = match quote {
            Some(quote) => tag[at + 1..].split(quote).next()?,
            None => tag[at..].split_whitespace().next()?,
        };
        // A page must not point this server at the owner's own network.
        let url = base.join(&unescape(value)).ok()?;
        let is_allowed = !cortex_link::fetch::is_local(&url) || url.origin() == base.origin();
        is_allowed.then(|| url.to_string())
    })
}

/// Where the news of a project on GitHub are; its page does not name them.
fn known_place(address: &str) -> Option<String> {
    let url = cortex_link::fetch::clean(address).ok()?;
    let parts: Vec<&str> = url.path().split('/').filter(|p| !p.is_empty()).collect();
    match (url.host_str()?, parts.as_slice()) {
        ("github.com", [owner, project] | [owner, project, "releases"]) => Some(format!(
            "https://github.com/{owner}/{project}/releases.atom"
        )),
        _ => None,
    }
}

/// Without the kind of the error, which says nothing to the owner.
pub(crate) fn said(error: &CortexError) -> String {
    match error {
        CortexError::Security(why) | CortexError::Unavailable(why) => why.clone(),
        other => other.to_string(),
    }
}

fn unreachable(why: impl ToString) -> NotAdded {
    NotAdded::Unreachable(why.to_string())
}

fn page(address: &str) -> std::result::Result<Page, NotAdded> {
    match fetch(address, &Known::default()) {
        Ok(Fetched::Page(page)) => Ok(page),
        Ok(Fetched::Refused { status, .. }) => Err(unreachable(format!("HTTP {status}"))),
        Ok(Fetched::Same) => Err(unreachable("HTTP 304")),
        Err(e) => Err(unreachable(said(&e))),
    }
}

/// Look what is at an address; gives also where it really is.
fn find(address: &str) -> std::result::Result<(String, Page, Content), NotAdded> {
    let address = known_place(address).unwrap_or_else(|| address.to_string());
    let first = page(&address)?;
    if let Some(content) = understand(&first) {
        return Ok((address, first, content));
    }
    let named = named_feed(&first).ok_or(NotAdded::NoFeed)?;
    let second = page(&named)?;
    let content = understand(&second).ok_or(NotAdded::NoFeed)?;
    Ok((named, second, content))
}

const COLUMNS: &str = "id, kind, title, address, every, reads, is_on, by_agent, checked_at, ok_at, \
                       next_at, failures, problem";
const ITEM_COLUMNS: &str = "i.id, i.source_id, s.title, i.title, i.address, i.author, \
                            i.published_at, i.found_at, i.seen, i.note_state, i.note, i.note_at, \
                            i.model, s.kind";

impl ServerStore {
    pub fn sources(&self) -> Result<Vec<Source>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS},
                    (SELECT MAX(COALESCE(published_at, found_at)) FROM items
                     WHERE source_id = sources.id),
                    (SELECT COUNT(*) FROM items WHERE source_id = sources.id AND NOT seen)
             FROM sources ORDER BY title COLLATE NOCASE, id"
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok(Source {
                id: r.get(0)?,
                kind: r.get(1)?,
                title: r.get(2)?,
                address: r.get(3)?,
                every: r.get(4)?,
                reads: r.get(5)?,
                on: r.get(6)?,
                by_agent: r.get(7)?,
                checked_at: r.get(8)?,
                ok_at: r.get(9)?,
                next_at: r.get(10)?,
                failures: r.get(11)?,
                problem: r.get(12)?,
                newest_at: r.get(13)?,
                unseen: r.get(14)?,
                state: String::new(),
                last_read: None,
            })
        })?;
        let mut sources: Vec<Source> = rows.collect::<rusqlite::Result<_>>()?;
        let mut last = conn.prepare(
            "SELECT id, title, note_at FROM items WHERE source_id = ?1 AND note_state = 'done'
             ORDER BY note_at DESC LIMIT 1",
        )?;
        for source in &mut sources {
            source.state = state(source).to_string();
            let read = last.query_row([source.id], |r| {
                Ok(LastRead {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    at: r.get(2)?,
                })
            });
            source.last_read = read.optional()?;
        }
        Ok(sources)
    }

    pub fn source(&self, id: i64) -> Result<Option<Source>> {
        Ok(self.sources()?.into_iter().find(|s| s.id == id))
    }

    /// Add what is at an address. One that the agent proposes stays off until
    /// the owner turns it on, and is not even looked at: an address can carry
    /// away what a misled agent knows.
    pub fn add_source(
        &self,
        address: &str,
        reads: bool,
        by_agent: bool,
    ) -> Result<std::result::Result<i64, NotAdded>> {
        let count = "SELECT COUNT(*) FROM sources";
        if self.conn().query_row(count, [], |r| r.get::<_, i64>(0))? >= MAX_SOURCES {
            return Ok(Err(NotAdded::TooMany));
        }
        if by_agent {
            let address = match cortex_link::fetch::clean(address) {
                Ok(url) => url.to_string(),
                Err(e) => return Ok(Err(unreachable(said(&e)))),
            };
            return self.enter("feed", &address, &address, reads, true);
        }
        let (address, page, content) = match find(address) {
            Ok(found) => found,
            Err(why) => return Ok(Err(why)),
        };
        let (kind, title) = match &content {
            Content::Feed { title, .. } => ("feed", title),
            Content::Calendar { title, .. } => ("calendar", title),
            Content::Mail { .. } => return Ok(Err(NotAdded::NoFeed)),
        };
        let title = if title.is_empty() { &address } else { title };
        let id = match self.enter(kind, title, &address, reads, false)? {
            Ok(id) => id,
            Err(why) => return Ok(Err(why)),
        };
        self.take_in(id, &page.known, content)?;
        Ok(Ok(id))
    }

    pub(crate) fn enter(
        &self,
        kind: &str,
        title: &str,
        address: &str,
        reads: bool,
        by_agent: bool,
    ) -> Result<std::result::Result<i64, NotAdded>> {
        let conn = self.conn();
        let added = conn.execute(
            "INSERT OR IGNORE INTO sources(kind, title, address, every, reads, is_on, by_agent)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![kind, title, address, USUAL, reads, !by_agent, by_agent],
        )?;
        Ok(if added == 1 {
            Ok(conn.last_insert_rowid())
        } else {
            Err(NotAdded::Exists)
        })
    }

    /// Store what a source sent.
    fn take_in(&self, id: i64, known: &Known, content: Content) -> Result<()> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let (kind, body) = match &content {
            Content::Feed { .. } => ("feed", ""),
            Content::Calendar { body, .. } => ("calendar", body.as_str()),
            Content::Mail { body, .. } => ("mail", body.as_str()),
        };
        tx.execute(
            "UPDATE sources SET kind = ?2, body = ?3, etag = ?4, modified = ?5, ok_at = ?6,
                                checked_at = ?6, failures = 0, problem = '',
                                next_at = ?6 + every * ?7
             WHERE id = ?1",
            params![id, kind, body, known.etag, known.modified, now, MINUTE],
        )?;
        let (title, entries) = match content {
            Content::Feed { title, entries } => (title, Some(entries)),
            Content::Mail {
                entries,
                mark,
                more,
                ..
            } => {
                let sql = "UPDATE sources SET etag = ?2, modified = ?3,
                                              next_at = CASE WHEN ?4 THEN 0 ELSE next_at END
                           WHERE id = ?1";
                let (folder, last) = (mark.folder.to_string(), mark.last.to_string());
                tx.execute(sql, params![id, folder, last, more])?;
                (String::new(), Some(entries))
            }
            Content::Calendar { .. } => (String::new(), None),
        };
        if let Some(entries) = entries {
            // One that the agent proposed or a list named had only its address.
            tx.execute(
                "UPDATE sources SET title = ?2 WHERE id = ?1 AND title = address AND ?2 <> ''",
                params![id, title],
            )?;
            let counted = "SELECT COUNT(*) FROM items WHERE source_id = ?1";
            let is_first = tx.query_row(counted, [id], |r| r.get::<_, i64>(0))? == 0;
            let reads = "SELECT reads FROM sources WHERE id = ?1";
            let reads: bool = tx.query_row(reads, [id], |r| r.get(0))?;
            let mut to_read = match (reads, is_first) {
                (false, _) => 0,
                (true, true) => FIRST_READ,
                (true, false) => MOST_READ,
            };
            let mut news = Vec::new();
            for new in entries {
                let known = "SELECT EXISTS (SELECT 1 FROM items WHERE source_id = ?1 AND key = ?2)";
                if !tx.query_row(known, params![id, new.key], |r| r.get::<_, bool>(0))? {
                    let state = if to_read > 0 { "waiting" } else { "" };
                    to_read = usize::saturating_sub(to_read, 1);
                    news.push((new, state));
                }
            }
            // Oldest first, so that the numbers follow the time.
            for (new, state) in news.into_iter().rev() {
                tx.execute(
                    "INSERT OR IGNORE INTO items(source_id, key, address, title, author,
                                                 published_at, found_at, text, seen, note_state)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        id,
                        new.key,
                        new.address,
                        new.title,
                        new.author,
                        new.published_at,
                        now,
                        new.text,
                        // What was there before is no news.
                        is_first && state.is_empty(),
                        state
                    ],
                )?;
            }
            tx.execute(
                "DELETE FROM items WHERE source_id = ?1 AND id NOT IN (
                     SELECT id FROM items WHERE source_id = ?1 ORDER BY id DESC LIMIT ?2)",
                [id, KEPT_ENTRIES],
            )?;
            tx.execute(
                "UPDATE items SET text = '' WHERE text <> '' AND found_at < ?1",
                [now - KEPT_TEXT],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The source that has waited longest, if one is due.
    pub fn due_source(&self) -> Result<Option<i64>> {
        let sql = "SELECT id FROM sources WHERE is_on AND next_at <= ?1 ORDER BY next_at LIMIT 1";
        let conn = self.conn();
        Ok(conn.query_row(sql, [now_ms()], |r| r.get(0)).optional()?)
    }

    /// Ask a source now. Gives whether it has just become broken.
    pub fn check_source(&self, id: i64) -> Result<bool> {
        let found = self.conn().query_row(
            "SELECT address, etag, modified, every, failures, kind, body FROM sources
             WHERE id = ?1",
            [id],
            |r| {
                let known = Known {
                    etag: r.get(1)?,
                    modified: r.get(2)?,
                };
                Ok((
                    r.get::<_, String>(0)?,
                    known,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    (r.get::<_, String>(5)?, r.get::<_, String>(6)?),
                ))
            },
        );
        let Some((address, known, every, failures, (kind, body))) = found.optional()? else {
            return Ok(false);
        };
        let failures = failures + 1;
        let pause = (every << failures.min(8)).min(LONGEST_PAUSE.max(every)) * MINUTE;
        // Entered as failed until it worked: a content that ends this program
        // must not be read again as soon as it is back.
        let failed = |problem: &str, wait: Option<Duration>| {
            let pause = pause.max(wait.map_or(0, |w| w.as_millis() as i64));
            self.conn().execute(
                "UPDATE sources SET failures = ?2, problem = ?3, checked_at = ?4, next_at = ?5
                 WHERE id = ?1",
                params![id, failures, problem, now_ms(), now_ms() + pause],
            )
        };
        failed("interrupted", None)?;
        if kind == "mail" {
            match crate::mail::look(&body, &known.etag, &known.modified) {
                Ok(content) => {
                    self.take_in(id, &known, content)?;
                    return Ok(false);
                }
                Err(e) => failed(&said(&e), None)?,
            };
            return Ok(failures == BROKEN);
        }
        match fetch(&address, &known) {
            Ok(Fetched::Same) => {
                self.conn().execute(
                    "UPDATE sources SET ok_at = ?2, checked_at = ?2, failures = 0, problem = '',
                                        next_at = ?2 + every * ?3
                     WHERE id = ?1",
                    [id, now_ms(), MINUTE],
                )?;
                return Ok(false);
            }
            Ok(Fetched::Page(page)) => {
                if let Some(content) = understand(&page) {
                    self.take_in(id, &page.known, content)?;
                    return Ok(false);
                }
                failed("not_a_feed", None)?;
            }
            Ok(Fetched::Refused { status, wait }) => {
                failed(&format!("HTTP {status}"), wait)?;
            }
            Err(e) => {
                failed(&said(&e), None)?;
            }
        }
        Ok(failures == BROKEN)
    }

    /// Change a source; what is None stays.
    pub fn change_source(&self, id: i64, change: &Change) -> Result<bool> {
        let every = change.every.map(|e| e.clamp(FASTEST, SLOWEST));
        let title = change.title.as_deref().map(one_line);
        let changed = self.conn().execute(
            "UPDATE sources SET title = COALESCE(NULLIF(?2, ''), title), every = COALESCE(?3, every),
                                reads = COALESCE(?4, reads), is_on = COALESCE(?5, is_on),
                                by_agent = CASE WHEN ?5 THEN 0 ELSE by_agent END,
                                next_at = CASE WHEN ?5 AND NOT is_on THEN 0 ELSE next_at END
             WHERE id = ?1",
            params![id, title, every, change.reads, change.on],
        )?;
        if change.reads == Some(false) {
            let sql =
                "UPDATE items SET note_state = '' WHERE source_id = ?1 AND note_state = 'waiting'";
            self.conn().execute(sql, [id])?;
        }
        Ok(changed == 1)
    }

    pub fn remove_source(&self, id: i64) -> Result<bool> {
        self.forget_mailbox(id)?;
        let sql = "DELETE FROM sources WHERE id = ?1";
        Ok(self.conn().execute(sql, [id])? == 1)
    }

    /// Newest first, with these words in title, sender, text or note.
    pub fn items(&self, from: From, words: &str, before: i64) -> Result<Vec<Item>> {
        let like = format!(
            "%{}%",
            words
                .trim()
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        self.read_items(
            &format!(
                "{} AND ?1 AND i.id < ?3
                 AND (i.title LIKE ?2 ESCAPE '\\' OR i.text LIKE ?2 ESCAPE '\\'
                      OR i.author LIKE ?2 ESCAPE '\\' OR i.note LIKE ?2 ESCAPE '\\')",
                from.filter()
            ),
            params![1, like, before, MAX_LISTED],
            "''",
        )
    }

    pub fn item(&self, id: i64) -> Result<Option<Item>> {
        Ok(self
            .read_items("i.id = ?1", params![id, "", 0, 1], "i.text")?
            .pop())
    }

    pub(crate) fn read_items(
        &self,
        filter: &str,
        values: &[&dyn rusqlite::ToSql],
        text: &str,
    ) -> Result<Vec<Item>> {
        let conn = self.conn();
        // The unused ones are named, too, so that every number has a value.
        let mut stmt = conn.prepare(&format!(
            "SELECT {ITEM_COLUMNS}, {text} FROM items i JOIN sources s ON s.id = i.source_id
             WHERE {filter} AND (?2 IS NOT NULL OR ?3 IS NOT NULL OR 1)
             ORDER BY i.id DESC LIMIT ?4"
        ))?;
        let rows = stmt.query_map(values, |r| {
            Ok(Item {
                id: r.get(0)?,
                source: r.get(1)?,
                source_title: r.get(2)?,
                title: r.get(3)?,
                address: r.get(4)?,
                author: r.get(5)?,
                published_at: r.get(6)?,
                found_at: r.get(7)?,
                seen: r.get(8)?,
                note_state: r.get(9)?,
                note: serde_json::from_str(&r.get::<_, String>(10)?).unwrap_or_default(),
                note_at: r.get(11)?,
                model: r.get(12)?,
                kind: r.get(13)?,
                text: r.get(14)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The owner opened one.
    pub fn mark_seen(&self, item: i64) -> Result<()> {
        let sql = "UPDATE items SET seen = 1 WHERE NOT seen AND id = ?1";
        self.conn().execute(sql, [item])?;
        Ok(())
    }

    /// The owner has seen enough of all these.
    pub fn mark_all_seen(&self, from: From) -> Result<()> {
        let sql = format!(
            "UPDATE items SET seen = 1 WHERE NOT seen
             AND source_id IN (SELECT s.id FROM sources s WHERE {})",
            from.filter()
        );
        self.conn().execute(&sql, [])?;
        Ok(())
    }

    /// The feeds as a list that other readers understand.
    pub fn export_sources(&self) -> Result<String> {
        let mut list = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n  \
             <head><title>Cortex</title></head>\n  <body>\n",
        );
        for source in self.sources()?.iter().filter(|s| s.kind == "feed") {
            let title = quick_xml::escape::escape(source.title.as_str());
            let address = quick_xml::escape::escape(source.address.as_str());
            list.push_str(&format!(
                "    <outline type=\"rss\" text=\"{title}\" title=\"{title}\" \
                 xmlUrl=\"{address}\"/>\n"
            ));
        }
        list.push_str("  </body>\n</opml>\n");
        Ok(list)
    }

    /// Take the feeds of another reader; they are asked soon. Gives how many
    /// were new and how many were already here, or None if it is no such list.
    pub fn import_sources(&self, list: &str, reads: bool) -> Result<Option<(usize, usize)>> {
        let mut reader = quick_xml::Reader::from_str(list);
        reader.config_mut().check_end_names = false;
        let mut found = Vec::new();
        loop {
            match reader.read_event() {
                Ok(Event::Start(tag) | Event::Empty(tag)) => {
                    let value = |name: &str| {
                        let mut all = tag.attributes();
                        all.with_checks(false);
                        let mut fits = all
                            .flatten()
                            .filter(|a| a.key.as_ref().eq_ignore_ascii_case(name));
                        let raw = fits.next()?.value;
                        Some(unescape(&raw))
                    };
                    if let Some(address) = value("xmlUrl") {
                        let title = value("title").or_else(|| value("text"));
                        found.push((address, title.unwrap_or_default()));
                    }
                }
                Ok(Event::Eof) => break,
                Err(_) => return Ok(None),
                _ => {}
            }
        }
        if found.is_empty() {
            return Ok(None);
        }
        let (mut added, mut known) = (0, 0);
        for (address, title) in found.into_iter().take(MAX_SOURCES as usize) {
            let Ok(url) = cortex_link::fetch::clean(&address) else {
                continue;
            };
            let title = one_line(&title);
            let title = if title.is_empty() {
                url.as_str()
            } else {
                &title
            };
            match self.enter("feed", title, url.as_str(), reads, false)? {
                Ok(_) => added += 1,
                Err(_) => known += 1,
            }
        }
        Ok(Some((added, known)))
    }
}

#[derive(Debug, Default)]
pub struct Change {
    pub title: Option<String>,
    pub every: Option<i64>,
    pub reads: Option<bool>,
    pub on: Option<bool>,
}

fn state(s: &Source) -> &'static str {
    let is_old = |at: i64| now_ms() - at > QUIET;
    match s {
        _ if !s.on && s.by_agent => "proposed",
        _ if !s.on => "off",
        _ if s.failures >= BROKEN => "broken",
        _ if s.failures > 0 => "shaky",
        _ if s.checked_at.is_none() => "new",
        _ if s.newest_at.is_some_and(is_old) => "quiet",
        _ => "works",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_goes_and_the_text_stays() {
        let html = "<p>Merhaba&nbsp;d&uuml;nya &amp; <b>herkes</b></p><script>a<b>c()</script>\
                    <!-- > hidden --><style>p{}</style><ul><li>1 &lt; 2<li>a < b &foo; </ul>\
                     ignore\u{200b}d\u{202e}";
        let text = plain_text(html);
        assert_eq!(text, "Merhaba dünya & herkes\n\n1 < 2\na < b &foo; ignored");
        assert_eq!(plain_text("<p unfinished"), "");
        assert_eq!(plain_text("<İ <ß>x"), "<İ <ß>x");
    }

    #[test]
    fn a_page_names_its_feed() {
        let page = Page {
            address: "https://example.com/blog/".into(),
            body: b"<head><LINK rel=\"alternate\" type='application/rss+xml' \
                    title=x href=\"../feed?a=1&amp;b=2\"></head>"
                .to_vec(),
            known: Known::default(),
        };
        assert_eq!(
            named_feed(&page).unwrap(),
            "https://example.com/feed?a=1&b=2"
        );
        let inside = Page {
            body: b"<link rel=alternate type=application/atom+xml href=http://192.168.1.1/x>"
                .to_vec(),
            ..page
        };
        assert_eq!(named_feed(&inside), None);
        assert_eq!(
            known_place("github.com/rust-lang/rust").unwrap(),
            "https://github.com/rust-lang/rust/releases.atom"
        );
    }
}

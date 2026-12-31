//! What the owner should know without looking for it.
//!
//! The page and the terminal show them. If the owner entered an address of a
//! service such as ntfy, a phone gets a sign, too. That sign never says what it
//! is about: it goes through the computers of others.

use anyhow::Result;
use rusqlite::params;
use serde::Serialize;

use crate::store::{ServerStore, now_ms};

const KEPT: i64 = 500;
const LISTED: i64 = 100;
const ADDRESS: &str = "notices.address";
const SENT: &str = "notices.sent";
const PROBLEM: &str = "notices.problem";
/// Time for an owner who is at the page anyway.
const PATIENCE: i64 = 20_000;

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub id: i64,
    pub at: i64,
    /// `approval`, `proposed`, `job_done`, `job_failed`, `job_missed`,
    /// `source_broken`, `event_soon`, `news_important`, `mail_broken`,
    /// `mail_important`, `draft` or `update_failed`.
    pub kind: String,
    /// The title of what it is about.
    pub detail: String,
    /// A chat, a source or an entry; for an event the time when it starts.
    pub target: Option<i64>,
    pub seen: bool,
}

impl ServerStore {
    pub fn notice(&self, kind: &str, detail: &str, target: Option<i64>) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO notices(at, kind, detail, target) VALUES (?1, ?2, ?3, ?4)",
            params![now_ms(), kind, detail, target],
        )?;
        conn.execute(
            "DELETE FROM notices WHERE id <= (SELECT MAX(id) FROM notices) - ?1",
            [KEPT],
        )?;
        Ok(())
    }

    /// Newest first.
    pub fn notices(&self) -> Result<Vec<Notice>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, at, kind, detail, target, seen FROM notices ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([LISTED], |r| {
            Ok(Notice {
                id: r.get(0)?,
                at: r.get(1)?,
                kind: r.get(2)?,
                detail: r.get(3)?,
                target: r.get(4)?,
                seen: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Up to this one all are seen.
    pub fn see_notices(&self, last: i64) -> Result<()> {
        let sql = "UPDATE notices SET seen = 1 WHERE NOT seen AND id <= ?1";
        self.conn().execute(sql, [last])?;
        Ok(())
    }

    /// The owner decided in this chat, so that notice has done its work.
    pub(crate) fn see_approvals(&self, chat: i64) -> Result<()> {
        let sql = "UPDATE notices SET seen = 1 WHERE kind = 'approval' AND target = ?1";
        self.conn().execute(sql, [chat])?;
        Ok(())
    }

    /// Where a sign is sent, and why the last one did not arrive.
    pub fn notice_address(&self) -> Result<(String, String)> {
        Ok((self.setting(ADDRESS)?, self.setting(PROBLEM)?))
    }

    /// An empty address sends nothing. A new one is tried first.
    pub fn set_notice_address(&self, address: &str) -> Result<cortex_core::Result<()>> {
        let mut address = address.trim().to_string();
        if !address.is_empty() {
            address = match cortex_link::fetch::clean(&address) {
                Ok(url) => url.to_string(),
                Err(e) => return Ok(Err(e)),
            };
            if let Err(e) = cortex_link::fetch::notify(&address, self.sign(0)?) {
                return Ok(Err(e));
            }
        }
        self.set_setting(SENT, &self.newest()?.to_string())?;
        self.set_setting(PROBLEM, "")?;
        self.set_setting(ADDRESS, &address)?;
        Ok(Ok(()))
    }

    fn newest(&self) -> Result<i64> {
        let sql = "SELECT COALESCE(MAX(id), 0) FROM notices";
        Ok(self.conn().query_row(sql, [], |r| r.get(0))?)
    }

    fn sign(&self, waiting: usize) -> Result<&'static str> {
        Ok(match (self.setting("language")?.as_str(), waiting) {
            ("tr", 0) => "Cortex: bildirimler bu adrese gelecek.",
            (_, 0) => "Cortex: notices will arrive here.",
            ("tr", _) => "Cortex: sunucunda yeni bir bildirim var.",
            _ => "Cortex: there is a new notice on your server.",
        })
    }

    /// Send a sign for what the owner has not seen for a while.
    pub fn send_sign(&self) -> Result<()> {
        let address = self.setting(ADDRESS)?;
        if address.is_empty() {
            return Ok(());
        }
        let sent: i64 = self.setting(SENT)?.parse().unwrap_or(0);
        let (last, waiting): (i64, usize) = self.conn().query_row(
            "SELECT COALESCE(MAX(id), 0), COALESCE(SUM(NOT seen), 0) FROM notices
             WHERE id > ?1 AND at < ?2",
            [sent, now_ms() - PATIENCE],
            |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)),
        )?;
        if last == 0 {
            return Ok(());
        }
        // Entered first: a service that is away must not get many at once.
        self.set_setting(SENT, &last.to_string())?;
        if waiting > 0 {
            let sent = cortex_link::fetch::notify(&address, self.sign(waiting)?);
            let problem = sent
                .err()
                .map(|e| crate::sources::said(&e))
                .unwrap_or_default();
            self.set_setting(PROBLEM, &problem)?;
        }
        Ok(())
    }
}

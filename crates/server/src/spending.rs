//! What the chat model of a provider costs, and a limit for a month.
//!
//! The cost is what the provider reports, or its counted tokens times the
//! prices that the owner entered. Before a question is sent, an estimate of it
//! is entered; the answer replaces it. So several questions at once cannot all
//! pass the limit, and what a crash leaves behind counts. One long answer can
//! still end above the limit.
//!
//! Money is counted in millionths of a dollar.

use anyhow::Result;
use cortex_link::chat::Usage;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use crate::chat::{Model, Refused};
use crate::store::{ServerStore, now_ms};

const MILLION: f64 = 1_000_000.0;
/// Highest price or limit that is taken, in dollars.
const MOST: f64 = 1_000_000.0;
/// Tokens that an answer is expected to have at most, usually.
const LONG_ANSWER: u64 = 4_000;
const THIS_MONTH: &str =
    "at >= CAST(strftime('%s', 'now', 'localtime', 'start of month', 'utc') AS INTEGER) * 1000";

/// Dollars for a million tokens.
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct Price {
    pub read: f64,
    pub written: f64,
}

impl Price {
    fn micros(&self, read: u64, written: u64) -> i64 {
        (read as f64 * self.read + written as f64 * self.written).ceil() as i64
    }
}

/// What was spent since the first day of this month.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Spending {
    pub dollars: f64,
    pub read: i64,
    pub written: i64,
    /// Answers whose cost is not known, because no price was entered.
    pub unpriced: i64,
    pub price: Option<Price>,
    pub limit: Option<f64>,
}

/// Turkish has fewer characters in a token than English.
fn tokens(chars: usize) -> u64 {
    chars.div_ceil(2) as u64
}

impl ServerStore {
    fn amount(&self, key: &str) -> Result<Option<f64>> {
        Ok(self.setting(key)?.parse().ok())
    }

    fn price(&self) -> Result<Option<Price>> {
        let (read, written) = (self.amount("price.read")?, self.amount("price.written")?);
        Ok(read
            .zip(written)
            .map(|(read, written)| Price { read, written }))
    }

    pub fn spending(&self) -> Result<Spending> {
        let (price, limit) = (self.price()?, self.amount("limit.month")?);
        let sql = format!(
            "SELECT COALESCE(SUM(micros), 0), COALESCE(SUM(read), 0), COALESCE(SUM(written), 0),
                    COUNT(*) - COUNT(micros) FROM spending WHERE {THIS_MONTH}"
        );
        let row = self.conn().query_row(&sql, [], |r| {
            Ok(Spending {
                dollars: r.get::<_, i64>(0)? as f64 / MILLION,
                read: r.get(1)?,
                written: r.get(2)?,
                unpriced: r.get(3)?,
                price,
                limit,
            })
        })?;
        Ok(row)
    }

    /// Set prices and limit; None forgets one. False if an amount makes no
    /// sense, or a limit has no price to count with.
    pub fn set_spending(&self, price: Option<Price>, limit: Option<f64>) -> Result<bool> {
        let amounts = [price.map(|p| p.read), price.map(|p| p.written), limit];
        let sensible = |a: &f64| (0.0..=MOST).contains(a);
        if !amounts.iter().flatten().all(sensible) || (limit.is_some() && price.is_none()) {
            return Ok(false);
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        for (key, amount) in ["price.read", "price.written", "limit.month"]
            .iter()
            .zip(amounts)
        {
            tx.execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, amount.map(|a| a.to_string()).unwrap_or_default()],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Enter a question of this many characters before it is sent.
    pub(crate) fn plan(&self, model: &Model, chars: usize) -> Result<Result<i64, Refused>> {
        let (price, limit) = (self.price()?, self.amount("limit.month")?);
        let (read, written) = (tokens(chars), LONG_ANSWER);
        let micros = price.map(|p| p.micros(read, written));
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(limit) = limit {
            // The prices belong to one model and went with it.
            let Some(micros) = micros else {
                return Ok(Err(Refused::NoPrice));
            };
            let sql = format!("SELECT COALESCE(SUM(micros), 0) FROM spending WHERE {THIS_MONTH}");
            let spent: i64 = tx.query_row(&sql, [], |r| r.get(0))?;
            if (spent + micros) as f64 > limit * MILLION {
                return Ok(Err(Refused::Limit));
            }
        }
        tx.execute(
            "INSERT INTO spending(at, address, model, read, written, micros)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                now_ms(),
                model.address,
                model.name,
                read as i64,
                written as i64,
                micros
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(Ok(id))
    }

    /// Put what an answer took in place of the estimate. Without a report of
    /// the provider its length counts; a question that got no answer at all is
    /// taken as refused, and costs nothing.
    pub(crate) fn settle(&self, planned: i64, usage: Option<Usage>, answer: usize) -> Result<()> {
        let price = self.price()?;
        let conn = self.conn();
        if usage.is_none() && answer == 0 {
            conn.execute("DELETE FROM spending WHERE id = ?1", [planned])?;
            return Ok(());
        }
        let read: Option<i64> = conn
            .query_row("SELECT read FROM spending WHERE id = ?1", [planned], |r| {
                r.get(0)
            })
            .optional()?;
        let usage = usage.unwrap_or(Usage {
            read: read.unwrap_or_default() as u64,
            written: tokens(answer),
            dollars: None,
        });
        let micros = match usage.dollars {
            Some(dollars) => Some((dollars * MILLION).ceil() as i64),
            None => price.map(|p| p.micros(usage.read, usage.written)),
        };
        conn.execute(
            "UPDATE spending SET read = ?1, written = ?2, micros = ?3 WHERE id = ?4",
            params![usage.read as i64, usage.written as i64, micros, planned],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRICE: Price = Price {
        read: 1.0,
        written: 10.0,
    };

    fn store() -> (tempfile::TempDir, ServerStore, Model) {
        let dir = tempfile::tempdir().unwrap();
        let store = ServerStore::open(dir.path()).unwrap();
        let model = Model {
            address: "https://provider.example/v1".into(),
            name: "m".into(),
        };
        (dir, store, model)
    }

    #[test]
    fn questions_at_once_cannot_all_pass_the_limit() {
        let (_dir, store, model) = store();
        // Each is expected to cost 0.04 + 0.001 dollars.
        assert!(store.set_spending(Some(PRICE), Some(0.1)).unwrap());
        let first = store.plan(&model, 2_000).unwrap().unwrap();
        store.plan(&model, 2_000).unwrap().unwrap();
        let third = store.plan(&model, 2_000).unwrap();
        assert_eq!(third, Err(Refused::Limit));
        // The answer was short, so there is room again.
        let usage = Usage {
            read: 900,
            written: 10,
            dollars: None,
        };
        store.settle(first, Some(usage), 20).unwrap();
        assert_eq!(store.spending().unwrap().dollars, 0.041 + 0.001);
        store.plan(&model, 2_000).unwrap().unwrap();
    }

    #[test]
    fn what_the_provider_reports_counts_more_than_prices() {
        let (_dir, store, model) = store();
        let ask = || store.plan(&model, 100).unwrap().unwrap();
        let usage = |dollars| Usage {
            read: 1,
            written: 1,
            dollars,
        };
        store.settle(ask(), Some(usage(Some(0.5))), 4).unwrap();
        store.settle(ask(), Some(usage(None)), 4).unwrap();
        store.settle(ask(), None, 0).unwrap();
        let spent = store.spending().unwrap();
        assert_eq!((spent.dollars, spent.read, spent.unpriced), (0.5, 2, 1));
    }

    #[test]
    fn a_limit_needs_a_price_and_an_old_month_does_not_count() {
        let (_dir, store, model) = store();
        for (price, limit) in [
            (None, Some(5.0)),
            (Some(PRICE), Some(-1.0)),
            (Some(PRICE), Some(f64::NAN)),
        ] {
            assert!(!store.set_spending(price, limit).unwrap(), "{limit:?}");
        }
        assert!(store.set_spending(Some(PRICE), Some(5.0)).unwrap());
        store.plan(&model, 100).unwrap().unwrap();
        store
            .conn()
            .execute("UPDATE spending SET at = at - 32 * 86400000", [])
            .unwrap();
        assert_eq!(store.spending().unwrap().dollars, 0.0);
        // Another model has other prices: not guessed, asked for.
        store.set_model(&model.address, "other").unwrap().unwrap();
        assert_eq!(store.plan(&model, 100).unwrap(), Err(Refused::NoPrice));
    }
}

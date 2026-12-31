//! Jobs that the agent does by a schedule.
//!
//! A run is entered before it starts, so a crash cannot make it happen twice.
//! What was due while the server was off is caught up once, if that is not
//! long ago. Each run is a chat of its own, with the same approvals as any.

use anyhow::Result;
use jiff::civil::{DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ToSpan};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::chat::{By, Chats, Refused};
use crate::store::{ServerStore, now_ms};

const MINUTE: i64 = 60_000;
/// Later than this a job is no longer caught up.
const TOO_LATE: i64 = 24 * 60 * MINUTE;
/// Each run costs something.
const FASTEST: i64 = 15;
const SLOWEST: i64 = 31 * 24 * 60;
const MAX_JOBS: i64 = 200;
pub(crate) const MAX_TITLE: usize = 100;
pub(crate) const MAX_TEXT: usize = 8_000;
const KEPT_RUNS: i64 = 20;

/// When a job is due, on the clock of this server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Plan {
    /// Once: `2027-01-03T09:00`.
    Once { at: String },
    /// On days of the week, 1 is Monday, at `09:00`.
    Days { days: Vec<i8>, time: String },
    /// Again and again after so many minutes.
    Every { every: i64 },
}

impl Plan {
    pub(crate) fn is_good(&self) -> bool {
        match self {
            Self::Once { at } => at.parse::<DateTime>().is_ok(),
            Self::Days { days, time } => {
                !days.is_empty()
                    && days.iter().all(|d| (1..=7).contains(d))
                    && time.parse::<Time>().is_ok()
            }
            Self::Every { every } => (FASTEST..=SLOWEST).contains(every),
        }
    }

    /// The first time after `after` (milliseconds since 1970).
    pub fn next(&self, after: i64, zone: &TimeZone) -> Option<i64> {
        let place = |at: DateTime| -> Option<i64> {
            let at = at.to_zoned_datetime(zone.clone()).ok()?;
            Some(at.timestamp().as_millisecond())
        };
        let next = match self {
            Self::Once { at } => place(at.parse().ok()?)?,
            Self::Every { every } => after + every * MINUTE,
            Self::Days { days, time } => {
                let time: Time = time.parse().ok()?;
                let now = Timestamp::from_millisecond(after).ok()?;
                let today = now.to_zoned_datetime(zone.clone()).datetime().date();
                (0..=7).find_map(|ahead| {
                    let day = today.checked_add(ahead.days()).ok()?;
                    let fits = days.contains(&day.weekday().to_monday_one_offset());
                    place(day.to_datetime(time)).filter(|at| fits && *at > after)
                })?
            }
        };
        (next > after).then_some(next)
    }
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: i64,
    pub title: String,
    pub text: String,
    pub plan: Plan,
    pub on: bool,
    /// The agent proposed it, and the owner has not turned it on yet.
    pub proposed: bool,
    pub next_at: Option<i64>,
    /// Newest first.
    pub runs: Vec<Run>,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub due_at: i64,
    pub started_at: i64,
    pub chat: Option<i64>,
    /// `starting`, `running`, `done`, `failed`, `missed`, or `skipped` because
    /// the one before was not finished; or why it could not start.
    pub state: String,
}

struct Claimed {
    run: i64,
    job: i64,
    title: String,
    text: String,
    due: i64,
    late: bool,
    was_open: bool,
}

impl ServerStore {
    pub fn jobs(&self) -> Result<Vec<Job>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, title, text, plan, is_on, by_agent, next_at FROM jobs ORDER BY id",
        )?;
        let mut runs = conn.prepare(
            "SELECT due_at, started_at, chat_id, state FROM runs WHERE job_id = ?1
             ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                Job {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    text: r.get(2)?,
                    plan: Plan::Every { every: FASTEST },
                    on: r.get(4)?,
                    proposed: r.get(5)?,
                    next_at: r.get(6)?,
                    runs: Vec::new(),
                },
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut jobs = Vec::new();
        for row in rows {
            let (mut job, plan) = row?;
            job.plan = serde_json::from_str(&plan)?;
            let rows = runs.query_map([job.id, KEPT_RUNS], |r| {
                Ok(Run {
                    due_at: r.get(0)?,
                    started_at: r.get(1)?,
                    chat: r.get(2)?,
                    state: r.get(3)?,
                })
            })?;
            job.runs = rows.collect::<rusqlite::Result<_>>()?;
            jobs.push(job);
        }
        Ok(jobs)
    }

    /// Enter a job, or change the one with this id. None if it makes no sense,
    /// is not there, or there are too many. One of the agent stays off until
    /// the owner turns it on.
    pub fn put_job(
        &self,
        id: Option<i64>,
        title: &str,
        text: &str,
        plan: &Plan,
        by_agent: bool,
    ) -> Result<Option<i64>> {
        let (title, text) = (title.trim(), text.trim());
        let title: String = title.chars().take(MAX_TITLE).collect();
        let next = plan.next(now_ms(), &TimeZone::system());
        if title.is_empty()
            || text.is_empty()
            || text.chars().count() > MAX_TEXT
            || !plan.is_good()
            || next.is_none()
        {
            return Ok(None);
        }
        let plan = serde_json::to_string(plan)?;
        let conn = self.conn();
        if let Some(id) = id {
            let changed = conn.execute(
                "UPDATE jobs SET title = ?2, text = ?3, plan = ?4,
                                 next_at = CASE WHEN is_on THEN ?5 END WHERE id = ?1",
                params![id, title, text, plan, next],
            )?;
            return Ok((changed == 1).then_some(id));
        }
        let added = conn.execute(
            "INSERT INTO jobs(title, text, plan, is_on, by_agent, next_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE (SELECT COUNT(*) FROM jobs) < ?7",
            params![
                title,
                text,
                plan,
                !by_agent,
                by_agent,
                next.filter(|_| !by_agent),
                MAX_JOBS
            ],
        )?;
        Ok((added == 1).then(|| conn.last_insert_rowid()))
    }

    /// False if there is no such job, or its only time has passed.
    pub fn switch_job(&self, id: i64, on: bool) -> Result<bool> {
        let conn = self.conn();
        let sql = "SELECT plan FROM jobs WHERE id = ?1";
        let plan: Option<String> = conn.query_row(sql, [id], |r| r.get(0)).optional()?;
        let Some(plan) = plan else {
            return Ok(false);
        };
        let plan: Plan = serde_json::from_str(&plan)?;
        let next = plan.next(now_ms(), &TimeZone::system()).filter(|_| on);
        if on && next.is_none() {
            return Ok(false);
        }
        conn.execute(
            "UPDATE jobs SET is_on = ?2, next_at = ?3,
                             by_agent = CASE WHEN ?2 THEN 0 ELSE by_agent END WHERE id = ?1",
            params![id, on, next],
        )?;
        Ok(true)
    }

    pub fn remove_job(&self, id: i64) -> Result<bool> {
        let sql = "DELETE FROM jobs WHERE id = ?1";
        Ok(self.conn().execute(sql, [id])? == 1)
    }

    /// Take the job that is due longest, or this one, and enter its run.
    fn claim(&self, only: Option<i64>) -> Result<Option<Claimed>> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let found = tx.query_row(
            "SELECT id, title, text, plan, next_at,
                    EXISTS (SELECT 1 FROM runs JOIN messages ON messages.chat_id = runs.chat_id
                            WHERE job_id = jobs.id AND messages.state = 'running')
             FROM jobs WHERE CASE WHEN ?1 IS NULL THEN is_on AND next_at <= ?2 ELSE id = ?1 END
             ORDER BY next_at LIMIT 1",
            params![only, now],
            |r| {
                let claimed = Claimed {
                    run: 0,
                    job: r.get(0)?,
                    title: r.get(1)?,
                    text: r.get(2)?,
                    due: r.get::<_, Option<i64>>(4)?.unwrap_or(now),
                    late: false,
                    was_open: r.get(5)?,
                };
                Ok((claimed, r.get::<_, String>(3)?))
            },
        );
        let Some((mut job, plan)) = found.optional()? else {
            return Ok(None);
        };
        if only.is_some() {
            // By hand: the schedule stays as it is.
            job.due = now;
        } else {
            let plan: Plan = serde_json::from_str(&plan)?;
            job.late = now - job.due > TOO_LATE && !matches!(plan, Plan::Every { .. });
            let next = plan.next(now, &TimeZone::system());
            tx.execute(
                "UPDATE jobs SET next_at = ?2, is_on = ?2 IS NOT NULL WHERE id = ?1",
                params![job.job, next],
            )?;
        }
        let state = match &job {
            j if j.late => "missed",
            j if j.was_open => "skipped",
            _ => "starting",
        };
        tx.execute(
            "INSERT INTO runs(job_id, due_at, started_at, state) VALUES (?1, ?2, ?3, ?4)",
            params![job.job, job.due, now, state],
        )?;
        job.run = tx.last_insert_rowid();
        tx.commit()?;
        Ok(Some(job))
    }

    fn end_run(&self, run: i64, state: &str) -> Result<()> {
        let sql = "UPDATE runs SET state = ?2 WHERE id = ?1";
        self.conn().execute(sql, params![run, state])?;
        Ok(())
    }

    /// Runs that a crash cut off before they had a chat. Nobody knows what
    /// they did, so they are not repeated.
    pub fn end_interrupted_runs(&self) -> Result<()> {
        let sql = "UPDATE runs SET state = 'failed' WHERE state = 'starting'";
        self.conn().execute(sql, [])?;
        Ok(())
    }

    /// Enter how runs ended, and tell the owner.
    fn follow_runs(&self) -> Result<()> {
        let ended: Vec<(i64, i64, String, String)> = {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT runs.id, runs.chat_id, jobs.title, messages.state
                 FROM runs JOIN jobs ON jobs.id = runs.job_id
                 JOIN messages ON messages.id = (SELECT MIN(id) FROM messages
                     WHERE chat_id = runs.chat_id AND role = 'assistant')
                 WHERE runs.state = 'running' AND messages.state <> 'running'",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (run, chat, title, state) in ended {
            let done = state == "done";
            self.end_run(run, if done { "done" } else { "failed" })?;
            let kind = if done { "job_done" } else { "job_failed" };
            self.notice(kind, &title, Some(chat))?;
        }
        Ok(())
    }

    /// Chats of runs that are too old to be kept. One in which the owner went
    /// on is theirs.
    fn old_runs(&self, job: i64) -> Result<Vec<i64>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT chat_id FROM runs WHERE job_id = ?1 AND chat_id IS NOT NULL
                 AND id NOT IN (SELECT id FROM runs WHERE job_id = ?1 ORDER BY id DESC LIMIT ?2)
                 AND (SELECT COUNT(*) FROM messages WHERE chat_id = runs.chat_id) <= 2",
        )?;
        let chats = stmt.query_map([job, KEPT_RUNS], |r| r.get(0))?;
        Ok(chats.collect::<rusqlite::Result<_>>()?)
    }
}

impl Chats {
    /// Start what is due, and see what has ended.
    pub fn do_jobs(&self) -> Result<()> {
        self.store.follow_runs()?;
        // After an emergency stop nothing starts; it is caught up later.
        while !self.store.is_halted()? {
            let Some(job) = self.store.claim(None)? else {
                break;
            };
            if job.late {
                self.store.notice("job_missed", &job.title, None)?;
            } else if !job.was_open
                && let Err(Refused::Busy) = self.start(&job)?
            {
                break;
            }
        }
        Ok(())
    }

    /// Do a job now, whatever its schedule says. None if it is not there.
    pub fn do_now(&self, id: i64) -> Result<Option<std::result::Result<i64, Refused>>> {
        let Some(job) = self.store.claim(Some(id))? else {
            return Ok(None);
        };
        if job.was_open {
            return Ok(Some(Err(Refused::Busy)));
        }
        let started = self.start(&job)?;
        if started == Err(Refused::Busy) {
            // The owner was told; only what was planned is tried again.
            let sql = "UPDATE jobs SET next_at = NULL WHERE id = ?1 AND NOT is_on";
            self.store.conn().execute(sql, [id])?;
        }
        Ok(Some(started))
    }

    fn start(&self, job: &Claimed) -> Result<std::result::Result<i64, Refused>> {
        let by = By::Job(job.job, &job.title);
        let started = self.send_from(None, "", true, &job.text, by)?;
        match &started {
            Ok(chat) => {
                self.store.conn().execute(
                    "UPDATE runs SET state = 'running', chat_id = ?2 WHERE id = ?1",
                    [job.run, *chat],
                )?;
                for old in self.store.old_runs(job.job)? {
                    self.delete(old)?;
                }
            }
            Err(Refused::Busy) => {
                let mut conn = self.store.conn();
                let tx = conn.transaction()?;
                tx.execute("DELETE FROM runs WHERE id = ?1", [job.run])?;
                tx.execute(
                    "UPDATE jobs SET next_at = MIN(?2, COALESCE(next_at, ?2)), is_on = 1
                     WHERE id = ?1",
                    [job.job, job.due],
                )?;
                tx.commit()?;
            }
            Err(why) => {
                self.store.end_run(job.run, why.code())?;
                self.store.notice("job_failed", &job.title, None)?;
            }
        }
        Ok(started)
    }
}

/// Milliseconds since 1970 of the last midnight here.
pub fn midnight() -> i64 {
    let zone = TimeZone::system();
    let now = Timestamp::now().to_zoned_datetime(zone.clone()).datetime();
    let day = now.date().to_datetime(Time::midnight());
    let at = day.to_zoned_datetime(zone).map(|at| at.timestamp());
    at.unwrap_or(Timestamp::now() - SignedDuration::from_hours(24))
        .as_millisecond()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> i64 {
        text.parse::<Timestamp>().unwrap().as_millisecond()
    }

    #[test]
    fn a_job_keeps_its_hour_when_the_clocks_change() {
        let zone = TimeZone::get("Europe/Berlin").unwrap();
        let plan: Plan = serde_json::from_str(r#"{"days":[6,7,1],"time":"02:30"}"#).unwrap();
        assert!(plan.is_good());
        let mut now = at("2027-03-26T12:00:00Z");
        let mut times = Vec::new();
        for _ in 0..3 {
            now = plan.next(now, &zone).unwrap();
            times.push(now);
        }
        // On 28 March 2027 there is no 02:30; it is done at 03:30.
        assert_eq!(
            times,
            [
                at("2027-03-27T01:30:00Z"),
                at("2027-03-28T01:30:00Z"),
                at("2027-03-29T00:30:00Z")
            ]
        );
    }

    #[test]
    fn a_job_once_has_no_second_time_and_nonsense_is_refused() {
        let once = Plan::Once {
            at: "2027-01-03T09:00".into(),
        };
        let first = once.next(at("2027-01-01T00:00:00Z"), &TimeZone::UTC);
        assert_eq!(first, Some(at("2027-01-03T09:00:00Z")));
        assert_eq!(once.next(first.unwrap(), &TimeZone::UTC), None);
        for bad in [
            r#"{"days":[],"time":"09:00"}"#,
            r#"{"days":[8],"time":"09:00"}"#,
            r#"{"days":[1],"time":"25:00"}"#,
            r#"{"every":1}"#,
            r#"{"at":"soon"}"#,
        ] {
            assert!(
                !serde_json::from_str::<Plan>(bad).unwrap().is_good(),
                "{bad}"
            );
        }
        assert!(serde_json::from_str::<Plan>(r#"{"every":60,"at":"x"}"#).is_err());
    }
}

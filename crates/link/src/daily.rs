//! News, calendar, jobs and notices of the server from a terminal. The words
//! are the same in `cortex-server` and in `cortex server`.

use std::io::{ErrorKind, Write};

use clap::Args;
use cortex_core::{CortexError, Result};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Value, json};

use crate::agent::exact;
use crate::client::Client;

const DAY: i64 = 24 * 60 * 60 * 1000;

#[derive(Args, Debug)]
#[group(skip)] // The command around it has a group of the same name.
pub struct News {
    /// `list` the entries, `show` or `read` one (again) by its number, `sources`; `add` an address; `check`, `on`, `off` or `remove` a source by its number
    #[arg(value_parser = ["list", "show", "read", "sources", "add", "check", "on", "off", "remove"], default_value = "list")]
    what: String,
    value: Option<String>,
    /// Only entries with these words
    #[arg(long, default_value = "")]
    search: String,
    /// With `add`: the model does not read the entries
    #[arg(long)]
    unread: bool,
}

#[derive(Args, Debug)]
#[group(skip)] // The command around it has a group of the same name.
pub struct Calendar {
    /// `list` the next days, `add` an event with this title, `remove` one by its number, or print all of your own as an ICS file with `export`
    #[arg(value_parser = ["list", "add", "remove", "export"], default_value = "list")]
    what: String,
    value: Option<String>,
    /// How many days to list
    #[arg(long, default_value_t = 7)]
    days: u16,
    /// 2027-01-03T09:00, or 2027-01-03 for whole days
    #[arg(long, default_value = "")]
    starts: String,
    /// The same way; for whole days the last one [default: one hour later, or the same day]
    #[arg(long, default_value = "")]
    ends: String,
    #[arg(long, default_value = "", value_parser = ["", "daily", "weekdays", "weekly", "monthly", "yearly"])]
    repeats: String,
    /// Last day of the repetition
    #[arg(long, default_value = "")]
    until: String,
    /// Minutes before
    #[arg(long)]
    remind: Option<i64>,
    #[arg(long, default_value = "")]
    place: String,
    #[arg(long, default_value = "")]
    notes: String,
}

#[derive(Args, Debug)]
#[group(skip)] // The command around it has a group of the same name.
pub struct Jobs {
    /// `list` them, `add` one with this order; `on`, `off`, `run` (now) or `remove` one by its number
    #[arg(value_parser = ["list", "add", "on", "off", "run", "remove"], default_value = "list")]
    what: String,
    value: Option<String>,
    /// Name of the new job
    #[arg(long)]
    title: Option<String>,
    /// Time of the day: 09:00
    #[arg(long, conflicts_with_all = ["at", "every"])]
    time: Option<String>,
    /// With --time, only on these days: 1 is Monday, 7 is Sunday (1,2,5)
    #[arg(long, value_delimiter = ',', requires = "time")]
    days: Vec<i64>,
    /// Once: 2027-01-03T09:00
    #[arg(long, conflicts_with = "every")]
    at: Option<String>,
    /// Again and again after so many minutes, 15 or more
    #[arg(long)]
    every: Option<i64>,
}

#[derive(Args, Debug)]
#[group(skip)] // The command around it has a group of the same name.
pub struct Notices {
    /// Send a sign without any content to this address of ntfy or a similar service, too; "" ends it
    #[arg(long)]
    address: Option<String>,
}

/// `println!`, but the end of a program that reads it, as `head`, is no error.
macro_rules! out {
    ($($text:tt)*) => {
        match writeln!(std::io::stdout(), $($text)*) {
            Err(e) if e.kind() == ErrorKind::BrokenPipe => return Ok(()),
            done => done?,
        }
    };
}

/// Texts of strangers: nothing hidden, and always one line.
pub(crate) fn line(text: &Value) -> String {
    exact(text.as_str().unwrap_or_default()).replace(['\n', '\t'], " ")
}

pub(crate) fn rows<'a>(list: &'a Value, name: &str) -> impl Iterator<Item = &'a Value> {
    list[name].as_array().into_iter().flatten()
}

pub(crate) fn clock(at: &Value, zone: &TimeZone) -> String {
    let Some(at) = at
        .as_i64()
        .and_then(|t| Timestamp::from_millisecond(t).ok())
    else {
        return "-".into();
    };
    let at = at.to_zoned_datetime(zone.clone());
    at.strftime("%Y-%m-%d %H:%M").to_string()
}

/// The clock of the server, which can stand elsewhere.
fn zone_of(answer: &Value) -> TimeZone {
    let name = answer["zone"].as_str().unwrap_or_default();
    TimeZone::get(name).unwrap_or_else(|_| TimeZone::system())
}

pub(crate) fn needed<'a>(value: Option<&'a str>, what: &str) -> Result<&'a str> {
    let value = value.map(str::trim).filter(|v| !v.is_empty());
    value.ok_or_else(|| CortexError::invalid(format!("give {what}")))
}

pub(crate) fn number(value: Option<&str>) -> Result<i64> {
    let number = value.and_then(|v| v.parse().ok());
    number.ok_or_else(|| CortexError::invalid("give the number from the list"))
}

/// One hour after a start, or the same day.
fn end_after(starts: &str) -> Result<String> {
    if !starts.contains('T') {
        return Ok(starts.into());
    }
    let wrong = |_| CortexError::invalid("write the start as 2027-01-03T09:00");
    let time: jiff::civil::DateTime = starts.parse().map_err(wrong)?;
    let end = time.saturating_add(jiff::Span::new().hours(1));
    Ok(end.strftime("%Y-%m-%dT%H:%M").to_string())
}

fn plan(plan: &Value) -> String {
    if let Some(at) = plan["at"].as_str() {
        return format!("once, {at}");
    }
    if let Some(minutes) = plan["every"].as_i64() {
        return format!("every {minutes} minutes");
    }
    let names = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let days: Vec<&str> = rows(plan, "days")
        .filter_map(|d| names.get(usize::try_from(d.as_i64()? - 1).ok()?).copied())
        .collect();
    let days = if days.len() == 7 {
        "every day".into()
    } else {
        days.join(", ")
    };
    format!("{days} at {}", line(&plan["time"]))
}

fn notice(n: &Value) -> String {
    let detail = line(&n["detail"]);
    let what = match n["kind"].as_str().unwrap_or_default() {
        "approval" => "the agent waits for your decision",
        "proposed" => "the agent proposes",
        "job_done" => "job done",
        "job_failed" => "job not done",
        "job_missed" => "job missed, the server was off",
        "source_broken" => "does not work any more",
        "event_soon" => "event",
        "news_important" => "important news",
        "mail_important" => "important mail",
        "tools_new" => "tools are new or changed, look at them",
        "tools_broken" => "the program does not work any more",
        "mail_broken" => "the mailbox does not work any more",
        "draft" => "the agent wrote a draft",
        "update_failed" => {
            "this new version did not work, so the one before is back; it is not offered again"
        }
        other => other,
    };
    format!("{what}: {detail}")
}

impl Client {
    pub fn news(&self, ask: &News) -> Result<()> {
        let value = ask.value.as_deref();
        let source = |id: i64, change: Value| {
            self.ask("POST", &format!("/api/sources/{id}"), &change)?;
            println!("done");
            Ok(())
        };
        match ask.what.as_str() {
            "show" => self.show_item(number(value)?),
            "read" => {
                self.ask(
                    "POST",
                    &format!("/api/items/{}/read", number(value)?),
                    &json!({}),
                )?;
                println!("the model will read it");
                Ok(())
            }
            "sources" => self.list_sources(),
            "add" => {
                let address = needed(value, "an address")?;
                let input = json!({ "address": address, "reads": !ask.unread });
                let made = self.ask("POST", "/api/sources", &input)?;
                println!("connected: {}", made["id"]);
                Ok(())
            }
            "check" => {
                let path = format!("/api/sources/{}/check", number(value)?);
                let found = self.ask("POST", &path, &json!({}))?;
                println!("{}", line(&found["state"]));
                Ok(())
            }
            "on" | "off" => source(number(value)?, json!({ "on": ask.what == "on" })),
            "remove" => {
                self.ask(
                    "DELETE",
                    &format!("/api/sources/{}", number(value)?),
                    &Value::Null,
                )?;
                println!("removed");
                Ok(())
            }
            _ => {
                let found = self.ask("POST", "/api/items", &json!({ "search": ask.search }))?;
                for item in rows(&found, "items") {
                    let new = if item["seen"] == true { ' ' } else { '*' };
                    let at = match &item["publishedAt"] {
                        Value::Null => &item["foundAt"],
                        at => at,
                    };
                    let at = clock(at, &TimeZone::system());
                    let from = line(&item["sourceTitle"]);
                    out!(
                        "{new} {}\t{at}\t{from}\t{}",
                        item["id"],
                        line(&item["title"])
                    );
                    if item["noteState"] == "done" {
                        out!("    {}", line(&item["note"]["summary"]));
                    }
                }
                Ok(())
            }
        }
    }

    pub(crate) fn show_item(&self, id: i64) -> Result<()> {
        let item = self.ask("GET", &format!("/api/items/{id}"), &Value::Null)?;
        let from = line(&item["author"]);
        out!("{}\n{}", line(&item["title"]), line(&item["address"]));
        if item["kind"] == "mail" {
            out!("from {from}");
        }
        if item["noteState"] == "done" {
            let at = clock(&item["noteAt"], &TimeZone::system());
            out!("\nread by {}, {at}", line(&item["model"]));
            for (name, title) in [("summary", "short"), ("why", "for you"), ("doubt", "doubt")] {
                let text = line(&item["note"][name]);
                if !text.is_empty() {
                    out!("{title}: {text}");
                }
            }
            out!("importance: {} of 4", item["note"]["importance"]);
        }
        out!("\n{}", exact(item["text"].as_str().unwrap_or_default()));
        Ok(())
    }

    fn list_sources(&self) -> Result<()> {
        let found = self.ask("GET", "/api/sources", &Value::Null)?;
        for source in rows(&found, "sources") {
            let state = line(&source["state"]);
            let worked = clock(&source["okAt"], &TimeZone::system());
            let title = line(&source["title"]);
            out!("{}\t{state}\tlast read {worked}\t{title}", source["id"]);
            out!("    {}", line(&source["address"]));
            if let Some(why) = source["problem"].as_str().filter(|w| !w.is_empty()) {
                out!("    problem: {}", line(&json!(why)));
            }
            if !source["lastRead"].is_null() {
                let at = clock(&source["lastRead"]["at"], &TimeZone::system());
                let title = line(&source["lastRead"]["title"]);
                out!("    the model last read, {at}: {title}");
            }
        }
        Ok(())
    }

    pub fn calendar(&self, ask: &Calendar) -> Result<()> {
        let value = ask.value.as_deref();
        match ask.what.as_str() {
            "add" => {
                let starts = needed(Some(&ask.starts), "the start with --starts")?;
                let ends = match ask.ends.as_str() {
                    "" => end_after(starts)?,
                    ends => ends.into(),
                };
                let event = json!({
                    "id": 0, "title": needed(value, "a title")?, "starts": starts, "ends": ends,
                    "repeats": ask.repeats, "until": ask.until, "remind": ask.remind,
                    "place": ask.place, "notes": ask.notes, "zone": "", "skips": "",
                    "byAgent": false,
                });
                let made = self.ask("POST", "/api/events", &event)?;
                println!("entered: {}", made["id"]);
            }
            "remove" => {
                self.ask(
                    "DELETE",
                    &format!("/api/events/{}", number(value)?),
                    &Value::Null,
                )?;
                println!("removed");
            }
            "export" => {
                let made = self.ask("GET", "/api/events/ics", &Value::Null)?;
                out!("{}", made["text"].as_str().unwrap_or_default());
            }
            _ => {
                let now = Timestamp::now().as_millisecond();
                let input = json!({ "from": now, "to": now + i64::from(ask.days) * DAY });
                let found = self.ask("POST", "/api/events/between", &input)?;
                let zone = zone_of(&found);
                for event in rows(&found, "events") {
                    let at = if event["allDay"] == true {
                        line(&event["day"])
                    } else {
                        clock(&event["start"], &zone)
                    };
                    // Only the owner's own events have a number.
                    let id = event["event"]
                        .as_i64()
                        .map_or("-".into(), |id| id.to_string());
                    let (title, place) = (line(&event["title"]), line(&event["place"]));
                    out!("{}", format!("{id}\t{at:<16}\t{title}\t{place}").trim_end());
                }
            }
        }
        Ok(())
    }

    pub fn jobs(&self, ask: &Jobs) -> Result<()> {
        let value = ask.value.as_deref();
        match ask.what.as_str() {
            "add" => {
                let text = needed(value, "the order")?;
                let plan = match (&ask.at, ask.every, &ask.time) {
                    (Some(at), _, _) => json!({ "at": at }),
                    (_, Some(every), _) => json!({ "every": every }),
                    (_, _, Some(time)) if ask.days.is_empty() => {
                        json!({ "days": [1, 2, 3, 4, 5, 6, 7], "time": time })
                    }
                    (_, _, Some(time)) => json!({ "days": ask.days, "time": time }),
                    _ => return Err(CortexError::invalid("give --time, --at or --every")),
                };
                let short: String = text.chars().take(60).collect();
                let title = ask.title.as_deref().unwrap_or(&short);
                let input = json!({ "title": title, "text": text, "plan": plan });
                let made = self.ask("POST", "/api/jobs", &input)?;
                println!("entered: {}", made["id"]);
            }
            "on" | "off" => {
                let path = format!("/api/jobs/{}/on", number(value)?);
                self.ask("POST", &path, &json!({ "on": ask.what == "on" }))?;
                println!("done");
            }
            "run" => {
                let path = format!("/api/jobs/{}/now", number(value)?);
                let made = self.ask("POST", &path, &json!({}))?;
                println!("started; `chat --chat {}` goes on with it", made["chat"]);
            }
            "remove" => {
                self.ask(
                    "DELETE",
                    &format!("/api/jobs/{}", number(value)?),
                    &Value::Null,
                )?;
                println!("removed");
            }
            _ => {
                let found = self.ask("GET", "/api/jobs", &Value::Null)?;
                let zone = zone_of(&found);
                for job in rows(&found, "jobs") {
                    let state = if job["on"] == true {
                        format!("next {}", clock(&job["nextAt"], &zone))
                    } else if job["proposed"] == true {
                        "off, proposed by the agent".into()
                    } else {
                        "off".into()
                    };
                    let (title, plan) = (line(&job["title"]), plan(&job["plan"]));
                    out!("{}\t{title}\t{plan}\t{state}", job["id"]);
                    out!("    {}", line(&job["text"]));
                    if let Some(run) = rows(job, "runs").next() {
                        let at = clock(&run["startedAt"], &zone);
                        out!("    last run {at}: {}", line(&run["state"]));
                    }
                }
            }
        }
        Ok(())
    }

    /// Everything since the last time, which then counts as seen.
    pub fn notices(&self, ask: &Notices) -> Result<()> {
        if let Some(address) = &ask.address {
            let input = json!({ "address": address.trim() });
            self.ask("POST", "/api/notices/address", &input)?;
            println!("saved");
            return Ok(());
        }
        let found = self.ask("GET", "/api/notices", &Value::Null)?;
        for n in rows(&found, "notices").filter(|n| n["seen"] == false) {
            let at = clock(&n["at"], &TimeZone::system());
            out!("{at}\t{}", notice(n));
        }
        if let Some(newest) = rows(&found, "notices").next() {
            self.ask(
                "POST",
                "/api/notices/seen",
                &json!({ "last": newest["id"] }),
            )?;
        }
        if let Some(why) = found["problem"].as_str().filter(|w| !w.is_empty()) {
            eprintln!("the last sign did not arrive: {}", line(&json!(why)));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_and_ends_are_written_as_expected() {
        let days = json!({ "days": [1, 5], "time": "09:00" });
        assert_eq!(plan(&days), "Mon, Fri at 09:00");
        let all = json!({ "days": [1, 2, 3, 4, 5, 6, 7], "time": "09:00" });
        assert_eq!(plan(&all), "every day at 09:00");
        assert_eq!(end_after("2026-12-31T23:30").unwrap(), "2027-01-01T00:30");
        assert_eq!(end_after("2026-12-31").unwrap(), "2026-12-31");
        assert!(end_after("tomorrowT9").is_err());
    }

    #[test]
    fn a_title_of_a_stranger_stays_one_harmless_line() {
        let title = json!("a\nb\u{1b}[2J\u{202e}c");
        assert_eq!(line(&title), "a b\\u{1b}[2J\\u{202e}c");
    }
}

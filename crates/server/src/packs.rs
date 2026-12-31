//! Packs: one folder of somebody else that brings a whole feature, as feeds,
//! jobs, skills, programs with tools, and screens that show what a tool says.
//!
//! The owner first sees what is in it. What was seen and what gets in are
//! compared by content, so an address cannot show one thing and give another.
//! Its programs run shut in like every connected program, and a pack whose
//! files changed later does not run any more. The agent can propose none.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use cortex_core::redact::sanitize_untrusted;
use cortex_link::mcp::Called;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::acts::{Acts, new_id};
use crate::jobs::{self, Plan};
use crate::landing::remove_folder;
use crate::skills::{Found, copy_to, files_in, find_in, mark_of, read_text};
use crate::sources::one_line;
use crate::store::{ServerStore, now_ms};
use crate::tools::{NewConnection, is_name, is_secret_name};

const FILE: &str = "cortex-pack.toml";
const SKILLS: &str = "skills";
const MAX_PACKS: i64 = 50;
/// Of each kind in one pack.
const MAX_PARTS: usize = 20;
const MAX_ABOUT: usize = 600;
const MAX_ROWS: usize = 500;
const MAX_COLUMNS: usize = 12;

/// The file that describes a pack. A word that is not known here is refused:
/// the owner would not see it before saying yes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Content {
    pub name: String,
    pub version: String,
    pub about: String,
    #[serde(rename = "feed")]
    pub feeds: Vec<Feed>,
    #[serde(rename = "job")]
    pub jobs: Vec<Job>,
    #[serde(rename = "tool")]
    pub tools: Vec<Tool>,
    #[serde(rename = "screen")]
    pub screens: Vec<Screen>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feed {
    pub title: String,
    pub address: String,
    /// Whether the model reads what is new.
    #[serde(default)]
    pub reads: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub title: String,
    /// What the agent is asked each time.
    pub text: String,
    pub when: Plan,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tool {
    pub name: String,
    /// `./` in front of a word stands for the folder of the pack.
    pub command: String,
    pub url: String,
    /// Names of the variables or headers that the owner has to fill in.
    pub secrets: Vec<String>,
    pub network: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Screen {
    pub title: String,
    /// Name of a tool of this pack, and what is called there.
    pub tool: String,
    pub call: String,
    #[serde(default)]
    pub input: Map<String, Value>,
    /// What the user types first.
    #[serde(default, rename = "field")]
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub name: String,
    pub label: String,
}

/// What a pack brought, by number.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Parts {
    feeds: Vec<i64>,
    jobs: Vec<i64>,
    skills: Vec<i64>,
    tools: BTreeMap<String, i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pack {
    pub id: i64,
    /// An address, or a folder or ZIP file of this server.
    pub place: String,
    pub content: Content,
    /// Its files are not those that the owner saw; its programs do not run.
    pub changed: bool,
    pub at: i64,
}

/// What the owner sees before saying yes.
#[derive(Debug, Serialize)]
pub struct Shown {
    pub content: Content,
    pub skills: Vec<Found>,
    pub files: Vec<String>,
    /// Something in it reads like an order to go around the owner.
    pub careful: bool,
    /// What was seen, as one number.
    pub mark: String,
    /// One with this name is there and would be replaced.
    pub replaces: bool,
}

impl Content {
    fn read(folder: &Path) -> Result<Self> {
        let path = folder.join(FILE);
        if !path.is_file() {
            bail!("there is no {FILE} there");
        }
        let content: Self = toml::from_str(&read_text(&path)?)
            .map_err(|e| anyhow::anyhow!("{FILE}: {}", e.to_string().trim()))?;
        content.check(folder).with_context(|| FILE.to_string())?;
        Ok(content)
    }

    fn check(&self, folder: &Path) -> Result<()> {
        if !is_name(&self.name) {
            bail!("`name` has to be a short name of letters and digits");
        }
        if self.about.trim().is_empty() || self.about.chars().count() > MAX_ABOUT {
            bail!("`about` has to say what the pack is for");
        }
        let counts = [
            self.feeds.len(),
            self.jobs.len(),
            self.tools.len(),
            self.screens.len(),
        ];
        if counts.iter().any(|n| *n > MAX_PARTS) {
            bail!("a pack can have {MAX_PARTS} of each");
        }
        for feed in &self.feeds {
            let address = cortex_link::fetch::clean(&feed.address)?;
            if cortex_link::fetch::is_local(&address) {
                bail!("a feed cannot lie on this server: {}", feed.address);
            }
        }
        for job in &self.jobs {
            let (title, text) = (job.title.trim(), job.text.trim());
            let fits = title.chars().count() <= jobs::MAX_TITLE
                && text.chars().count() <= jobs::MAX_TEXT
                && !title.is_empty()
                && !text.is_empty();
            if !fits || !job.when.is_good() {
                bail!("the job `{title}` has no good title, text or time");
            }
        }
        let mut names = BTreeSet::new();
        for tool in &self.tools {
            tool.check(folder)
                .with_context(|| format!("tool `{}`", tool.name))?;
            if !names.insert(&tool.name) {
                bail!("there are two tools `{}`", tool.name);
            }
        }
        for screen in &self.screens {
            if screen.title.trim().is_empty() || !names.contains(&screen.tool) {
                bail!("a screen needs a title and a tool of this pack");
            }
        }
        Ok(())
    }
}

impl Tool {
    fn check(&self, folder: &Path) -> Result<()> {
        if !is_name(&self.name) || !self.secrets.iter().all(|s| is_secret_name(s)) {
            bail!("its name, or that of a secret, cannot be used");
        }
        let words = shlex::split(&self.command).unwrap_or_default();
        if words.is_empty() == self.url.is_empty() {
            bail!("it needs either a `command` or a `url`");
        }
        if !self.url.is_empty() && !self.url.starts_with("https://") {
            bail!("its `url` has to begin with https://");
        }
        let files = files_in(folder)?;
        for word in words.iter().filter_map(|w| w.strip_prefix("./")) {
            // Only what is listed: no way out of the folder.
            if !files.iter().any(|f| f == Path::new(word)) {
                bail!("there is no file ./{word}");
            }
        }
        Ok(())
    }

    fn as_new(&self) -> NewConnection {
        NewConnection {
            name: self.name.clone(),
            command: self.command.clone(),
            url: self.url.clone(),
            network: self.network || !self.url.is_empty(),
            ..NewConnection::default()
        }
    }
}

struct Row {
    id: i64,
    place: String,
    mark: String,
    content: Content,
    parts: Parts,
    at: i64,
}

impl ServerStore {
    fn pack_folder(&self, name: &str) -> PathBuf {
        self.work_dir().join("packs").join(name)
    }

    fn pack_rows(&self) -> Result<Vec<Row>> {
        let conn = self.conn();
        let mut stmt =
            conn.prepare("SELECT id, place, mark, content, parts, at FROM packs ORDER BY name")?;
        let rows = stmt.query_map([], |r| {
            Ok(Row {
                id: r.get(0)?,
                place: r.get(1)?,
                mark: r.get(2)?,
                content: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                parts: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
                at: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn is_changed(&self, row: &Row) -> bool {
        let now = mark_of(&self.pack_folder(&row.content.name));
        now.ok().as_ref() != Some(&row.mark)
    }

    pub fn packs(&self) -> Result<Vec<Pack>> {
        let rows = self.pack_rows()?.into_iter().map(|row| Pack {
            changed: self.is_changed(&row),
            id: row.id,
            place: row.place,
            content: row.content,
            at: row.at,
        });
        Ok(rows.collect())
    }

    /// The folder of the pack that a connection came with, if it came with one.
    pub(crate) fn folder_of_pack_with(&self, connection: i64) -> Result<Option<PathBuf>> {
        let mut rows = self.pack_rows()?.into_iter();
        let Some(row) = rows.find(|r| r.parts.tools.values().any(|id| *id == connection)) else {
            return Ok(None);
        };
        if self.is_changed(&row) {
            bail!("the files of its pack are not those that you added; add the pack again");
        }
        Ok(Some(self.pack_folder(&row.content.name)))
    }

    /// Feeds, jobs and skills of `row` that `keep` does not have.
    fn remove_parts(&self, parts: &Parts, keep: &Parts) -> Result<()> {
        let gone = |all: &[i64], keep: &[i64]| -> Vec<i64> {
            let gone = all.iter().filter(|id| !keep.contains(id));
            gone.copied().collect()
        };
        for id in gone(&parts.feeds, &keep.feeds) {
            self.remove_source(id)?;
        }
        for id in gone(&parts.jobs, &keep.jobs) {
            self.remove_job(id)?;
        }
        for id in gone(&parts.skills, &keep.skills) {
            self.remove_skill(id)?;
        }
        Ok(())
    }

    /// Enter what the content names. What the pack had before keeps its number,
    /// so also whether the owner turned it off.
    fn enter_feeds_and_jobs(
        &self,
        content: &Content,
        had: &Parts,
        parts: &mut Parts,
    ) -> Result<()> {
        for feed in &content.feeds {
            let address = cortex_link::fetch::clean(&feed.address)?.to_string();
            let known: Option<i64> = {
                let sql = "SELECT id FROM sources WHERE address = ?1";
                let conn = self.conn();
                conn.query_row(sql, [&address], |r| r.get(0)).optional()?
            };
            match known {
                Some(id) if had.feeds.contains(&id) => parts.feeds.push(id),
                // The owner follows it already.
                Some(_) => {}
                None => {
                    let title = one_line(&feed.title);
                    let made = self.enter("feed", &title, &address, feed.reads, false)?;
                    parts.feeds.extend(made.ok());
                }
            }
        }
        let known = self.jobs()?;
        for job in &content.jobs {
            let same = known.iter().find(|k| {
                had.jobs.contains(&k.id)
                    && k.title == job.title.trim()
                    && k.text == job.text.trim()
                    && k.plan == job.when
            });
            if let Some(same) = same {
                parts.jobs.push(same.id);
                continue;
            }
            let made = self.put_job(None, &job.title, &job.text, &job.when, false)?;
            let made = made.with_context(|| {
                format!(
                    "the job `{}` has no time left, or there are too many",
                    job.title
                )
            })?;
            parts.jobs.push(made);
        }
        Ok(())
    }
}

/// A list of things that all have the same kind of values, as a table.
fn as_table(text: &str) -> Option<Value> {
    let rows: Vec<Map<String, Value>> = serde_json::from_str(text).ok()?;
    let columns: Vec<&String> = rows.first()?.keys().take(MAX_COLUMNS).collect();
    let cell = |value: Option<&Value>| match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(value) => value.to_string(),
    };
    let lines: Vec<Vec<String>> = rows
        .iter()
        .take(MAX_ROWS)
        .map(|row| columns.iter().map(|c| cell(row.get(*c))).collect())
        .collect();
    Some(json!({ "columns": columns, "rows": lines, "all": rows.len() }))
}

impl Acts {
    fn look_at_pack(&self, place: &str, work: &Path) -> Result<(PathBuf, Shown)> {
        let mut folder = self.fetch_folder(place, work)?;
        // A ZIP file from a forge has everything in one more folder.
        if !folder.join(FILE).is_file() {
            let inside = std::fs::read_dir(&folder)?.flatten();
            let mut inside: Vec<PathBuf> = inside.map(|e| e.path()).collect();
            inside.retain(|p| p.join(FILE).is_file());
            if let [only] = &inside[..] {
                folder.clone_from(only);
            }
        }
        // First here, then read: what is looked at cannot change any more.
        let copy = work.join("pack");
        copy_to(&folder, &copy)?;
        let content = Content::read(&copy)?;
        let skills = match copy.join(SKILLS) {
            skills if skills.is_dir() => find_in(&skills)?,
            _ => Vec::new(),
        };
        let is_empty = content.feeds.is_empty()
            && content.jobs.is_empty()
            && content.tools.is_empty()
            && skills.is_empty();
        if is_empty {
            bail!("there is nothing in this pack");
        }
        let careful = sanitize_untrusted(&serde_json::to_string(&content)?).1
            || skills.iter().any(|s| s.careful);
        let files = files_in(&copy)?;
        let shown = Shown {
            replaces: self
                .store
                .pack_rows()?
                .iter()
                .any(|r| r.content.name == content.name),
            files: files.iter().map(|p| p.display().to_string()).collect(),
            mark: mark_of(&copy)?,
            content,
            skills,
            careful,
        };
        Ok((copy, shown))
    }

    /// What a pack would bring. Nothing of it runs and nothing stays.
    pub fn show_pack(&self, place: &str) -> Result<Shown> {
        let work = tempfile::TempDir::new_in(self.store.work_dir())?;
        Ok(self.look_at_pack(place, work.path())?.1)
    }

    /// Add the pack that the owner saw, which is the one with this mark, or
    /// put it in the place of an earlier one.
    pub fn add_pack(&self, place: &str, mark: &str) -> Result<i64> {
        let work = tempfile::TempDir::new_in(self.store.work_dir())?;
        let (folder, shown) = self.look_at_pack(place, work.path())?;
        if shown.mark != mark {
            bail!("it is not what it was a moment ago; look at it again");
        }
        let content = &shown.content;
        let rows = self.store.pack_rows()?;
        let before = rows.iter().find(|r| r.content.name == content.name);
        if before.is_none() && rows.len() as i64 >= MAX_PACKS {
            bail!("there are {MAX_PACKS} packs already");
        }
        let none = Parts::default();
        let had = before.map_or(&none, |b| &b.parts);
        self.check_names(&shown, had)?;

        // From here on its programs are ended, and start with the new files.
        for id in had.tools.values() {
            self.close(*id)?;
        }
        let to = self.store.pack_folder(&content.name);
        let aside = self.store.pack_folder(&format!(".old-{}", new_id()?));
        std::fs::create_dir_all(to.parent().context("no folder")?)?;
        if to.exists() {
            std::fs::rename(&to, &aside)?;
        }
        let mut parts = Parts::default();
        let entered = std::fs::rename(&folder, &to)
            .map_err(anyhow::Error::from)
            .and_then(|()| self.enter_pack(&shown, place, had, &mut parts));
        match entered {
            Ok(id) => {
                remove_folder(&aside);
                self.store.remove_parts(had, &parts)?;
                for (_, id) in had
                    .tools
                    .iter()
                    .filter(|(n, _)| !parts.tools.contains_key(*n))
                {
                    self.remove_connection(*id)?;
                }
                for id in parts.tools.values() {
                    self.check_connection(*id)?;
                }
                Ok(id)
            }
            Err(why) => {
                self.store.remove_parts(&parts, had)?;
                for (_, id) in parts
                    .tools
                    .iter()
                    .filter(|(n, _)| !had.tools.contains_key(*n))
                {
                    self.remove_connection(*id)?;
                }
                remove_folder(&to);
                if aside.exists() {
                    std::fs::rename(&aside, &to)?;
                }
                Err(why)
            }
        }
    }

    /// Names that something else has already are found before anything changes.
    fn check_names(&self, shown: &Shown, had: &Parts) -> Result<()> {
        let known = self.store.connections()?;
        for tool in &shown.content.tools {
            let taken = known.iter().find(|c| c.name == tool.name);
            if taken.is_some_and(|c| had.tools.get(&tool.name) != Some(&c.id)) {
                bail!("there is a connected program `{}` already", tool.name);
            }
        }
        let known = self.store.skills()?;
        for skill in &shown.skills {
            let taken = known.iter().find(|k| k.name == skill.name);
            if taken.is_some_and(|k| !had.skills.contains(&k.id)) {
                bail!("there is a skill `{}` already", skill.name);
            }
        }
        Ok(())
    }

    fn enter_pack(
        &self,
        shown: &Shown,
        place: &str,
        had: &Parts,
        parts: &mut Parts,
    ) -> Result<i64> {
        let (store, content) = (&self.store, &shown.content);
        store.enter_feeds_and_jobs(content, had, parts)?;
        // They were found in a folder that has been moved since.
        let skills = store.pack_folder(&content.name).join(SKILLS);
        for skill in find_in(&skills).unwrap_or_default() {
            store.enter_skill(&skill, place)?;
            let id = store.conn().query_row(
                "SELECT id FROM skills WHERE name = ?1",
                [&skill.name],
                |r| r.get(0),
            )?;
            parts.skills.push(id);
        }
        for tool in &content.tools {
            let id = match had.tools.get(&tool.name) {
                Some(id) => *id,
                None => match store.add_connection(&tool.as_new())? {
                    Ok(id) => id,
                    Err(why) => bail!("the program `{}` was not added: {why}", tool.name),
                },
            };
            parts.tools.insert(tool.name.clone(), id);
        }
        let mut conn = store.conn();
        let tx = conn.transaction()?;
        for tool in content.tools.iter().map(Tool::as_new) {
            // Its keys and the owner's words about its tools stay.
            tx.execute(
                "UPDATE connections SET command = ?2, url = ?3, network = ?4 WHERE id = ?1",
                params![
                    parts.tools[&tool.name],
                    tool.command,
                    tool.url,
                    tool.network
                ],
            )?;
        }
        tx.execute(
            "INSERT INTO packs(name, place, mark, content, parts, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(name) DO UPDATE SET place = excluded.place, mark = excluded.mark,
                 content = excluded.content, parts = excluded.parts, at = excluded.at",
            params![
                content.name,
                place,
                shown.mark,
                serde_json::to_string(content)?,
                serde_json::to_string(parts)?,
                now_ms()
            ],
        )?;
        let sql = "SELECT id FROM packs WHERE name = ?1";
        let id = tx.query_row(sql, [&content.name], |r| r.get(0))?;
        tx.commit()?;
        Ok(id)
    }

    /// Remove a pack with everything that it brought.
    pub fn remove_pack(&self, id: i64) -> Result<bool> {
        let rows = self.store.pack_rows()?;
        let Some(row) = rows.iter().find(|r| r.id == id) else {
            return Ok(false);
        };
        for id in row.parts.tools.values() {
            self.remove_connection(*id)?;
        }
        self.store.remove_parts(&row.parts, &Parts::default())?;
        let sql = "DELETE FROM packs WHERE id = ?1";
        self.store.conn().execute(sql, [id])?;
        remove_folder(&self.store.pack_folder(&row.content.name));
        Ok(true)
    }

    /// What a screen shows now. The owner opened it, so nobody is asked; a
    /// tool that the owner switched off, or that is another one now, stays shut.
    pub fn show_screen(&self, pack: i64, screen: usize, typed: &Value) -> Result<Option<Value>> {
        let rows = self.store.pack_rows()?;
        let row = rows.iter().find(|r| r.id == pack);
        let Some((row, screen)) = row.and_then(|r| Some((r, r.content.screens.get(screen)?)))
        else {
            return Ok(None);
        };
        let connection = row.parts.tools.get(&screen.tool).copied().unwrap_or(-1);
        let c = self.store.connection(connection)?.filter(|c| c.on);
        let c = c.with_context(|| format!("`{}` is switched off", screen.tool))?;
        let tool = c.tools.iter().find(|t| t.tool.name == screen.call);
        let kinds = tool.map(|t| &t.tool.input["properties"]);
        let mut input = screen.input.clone();
        for field in &screen.fields {
            let text = typed[&field.name].as_str().unwrap_or_default().trim();
            let kind = kinds.map(|k| k[&field.name]["type"].as_str().unwrap_or_default());
            let value = match kind {
                _ if text.is_empty() => continue,
                Some("number" | "integer" | "boolean") => {
                    let read = serde_json::from_str(&text.replace(',', "."));
                    read.with_context(|| format!("{}: {text}", field.label))?
                }
                _ => json!(text),
            };
            input.insert(field.name.clone(), value);
        }
        let goes_on = || {
            let there = self.store.connection(c.id);
            there.is_ok_and(|c| c.is_some_and(|c| c.on)) && !self.store.is_halted().unwrap_or(true)
        };
        let Called { text, failed } = self.call_tool(&c, &screen.call, &json!(input), &goes_on)?;
        let table = as_table(&text).filter(|_| !failed);
        Ok(Some(
            json!({ "text": text, "failed": failed, "table": table }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Content> {
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join(FILE), text)?;
        std::fs::write(dir.path().join("it.py"), "")?;
        Content::read(dir.path())
    }

    #[test]
    fn only_what_the_owner_would_see_is_taken() {
        let head = "name = 'Weather'\nabout = 'Rain'\n";
        let good = format!(
            "{head}[[tool]]\nname = 'w'\ncommand = 'python3 ./it.py'\n\
             [[job]]\ntitle = 'a'\ntext = 'b'\nwhen = {{ days = [1], time = '09:00' }}\n\
             [[screen]]\ntitle = 'c'\ntool = 'w'\ncall = 'rain'\n"
        );
        let content = read(&good).unwrap();
        assert!(
            !content.tools[0].network,
            "the network is opened without a word"
        );
        for bad in [
            "about = 'no name'",
            "name = '../x'\nabout = 'x'",
            &format!("{head}secret_plan = 1"),
            &format!("{head}[[tool]]\nname = 'w'\ncommand = 'a'\nfolders = ['/']"),
            &format!("{head}[[tool]]\nname = 'w'\ncommand = 'python3 ./../x.py'"),
            &format!("{head}[[tool]]\nname = 'w'\ncommand = 'a'\nurl = 'https://a.org'"),
            &format!("{head}[[tool]]\nname = 'w'\nurl = 'http://a.org'"),
            &format!("{head}[[feed]]\ntitle = 'x'\naddress = 'http://127.0.0.1/x'"),
            &format!("{head}[[job]]\ntitle = 'a'\ntext = 'b'\nwhen = {{ every = 0 }}"),
            &format!("{head}[[screen]]\ntitle = 'a'\ntool = 'other'\ncall = 'b'"),
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_list_becomes_a_table() {
        let table = as_table(r#"[{"a":1,"b":"x"},{"b":"y"}]"#).unwrap();
        assert_eq!(table["rows"], json!([["1", "x"], ["", "y"]]));
        for text in ["[]", "[1]", "{}", "words"] {
            assert!(as_table(text).is_none(), "{text}");
        }
    }
}

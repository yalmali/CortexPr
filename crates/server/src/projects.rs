//! What people and their agents share about a project besides its code: who is
//! there, what is to be done and by whom, what was decided, and what was said.
//!
//! An agent works with the sign-in of its person, on the same computer, so the
//! server cannot tell the two apart. Therefore nobody accepts what came from
//! themselves: of the owner another device has to do it, of everybody else
//! another person.

use anyhow::Result;
use rusqlite::{OptionalExtension, Params, Row, params};
use serde::Serialize;
use serde_json::{Value, json};

use crate::people::Caller;
use crate::store::{ServerStore, now_ms};

const MAX_TITLE: usize = 200;
const MAX_TEXT: usize = 8_000;
const MAX_PATHS: usize = 50;
/// Of what is not needed any more only the newest are shown.
const SHOWN: i64 = 60;
const MAX_OPEN: i64 = 500;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Project {
    pub id: i64,
    pub name: String,
    /// Who accepts a change: `owner`, `other` (somebody else than its sender),
    /// or `check` (nobody, if the check passes).
    pub rule: String,
    pub check: Check,
}

/// How the owner wants changes to be tried.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Check {
    /// Empty: changes are not tried.
    pub script: String,
    pub minutes: u64,
    pub network: bool,
    /// Folders of the server that it may read, such as a compiler.
    pub reads: Vec<String>,
}

/// What somebody may do in a project.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Role {
    Owner,
    Member,
    Viewer,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Member => "member",
            Self::Viewer => "viewer",
        }
    }
}

/// Whether `caller` may accept what `person` sent from `device`.
pub fn may_accept(
    rule: &str,
    role: Role,
    caller: &Caller,
    person: Option<i64>,
    device: i64,
) -> bool {
    match role {
        Role::Owner => person.is_some() || caller.device != device,
        Role::Member => rule != "owner" && person != caller.person,
        Role::Viewer => false,
    }
}

/// One line for a title; None if nothing is left.
pub fn title_of(text: &str) -> Option<String> {
    let line = cortex_core::redact::sanitize_line(text).0;
    let line: String = line.trim().chars().take(MAX_TITLE).collect();
    (!line.is_empty()).then_some(line)
}

/// Several lines without anything that steers a terminal or hides a part.
pub fn clean_lines(text: &str) -> String {
    let lines = text.trim().lines();
    let lines = lines.map(cortex_core::redact::strip_control_chars);
    lines.collect::<Vec<_>>().join("\n")
}

pub fn text_of(text: &str) -> String {
    clean_lines(text).chars().take(MAX_TEXT).collect()
}

/// Files or folders of the project, as its own names.
fn paths_of(input: &Value) -> Vec<String> {
    let paths = input["paths"].as_array().into_iter().flatten();
    let paths = paths.filter_map(|p| title_of(p.as_str()?));
    let paths = paths.map(|p| p.trim_start_matches("./").trim_end_matches('/').to_string());
    paths.filter(|p| !p.is_empty()).take(MAX_PATHS).collect()
}

/// Whether one of them is the other or contains it.
fn overlap(one: &str, other: &str) -> bool {
    let inside = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|r| r.starts_with('/'));
    one == other || inside(one, other) || inside(other, one)
}

fn project(row: &Row) -> rusqlite::Result<Project> {
    Ok(Project {
        id: row.get(0)?,
        name: row.get(1)?,
        rule: row.get(2)?,
        check: Check {
            script: row.get(3)?,
            minutes: row.get::<_, i64>(4)?.unsigned_abs(),
            network: row.get(5)?,
            reads: serde_json::from_str(&row.get::<_, String>(6)?).unwrap_or_default(),
        },
    })
}

const PROJECT: &str = "SELECT id, name, rule, script, minutes, network, reads FROM projects";

impl ServerStore {
    pub(crate) fn rows(
        &self,
        sql: &str,
        with: impl Params,
        read: impl Fn(&Row) -> rusqlite::Result<Value>,
    ) -> Result<Vec<Value>> {
        let conn = self.conn();
        let mut found = conn.prepare(sql)?;
        let rows = found.query_map(with, read)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn project(&self, id: i64) -> Result<Option<Project>> {
        let sql = format!("{PROJECT} WHERE id = ?1");
        let found = self.conn().query_row(&sql, [id], project);
        Ok(found.optional()?)
    }

    pub fn projects(&self) -> Result<Vec<Project>> {
        let conn = self.conn();
        let mut found = conn.prepare(&format!("{PROJECT} ORDER BY name COLLATE NOCASE"))?;
        let rows = found.query_map([], project)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// None if the name is taken.
    pub fn add_project(&self, name: &str) -> Result<Option<i64>> {
        let conn = self.conn();
        let added = conn.execute(
            "INSERT INTO projects(name, created_at) SELECT ?1, ?2
             WHERE NOT EXISTS (SELECT 1 FROM projects WHERE name = ?1 COLLATE NOCASE)",
            params![name, now_ms()],
        )?;
        Ok((added == 1).then(|| conn.last_insert_rowid()))
    }

    pub fn remove_project(&self, id: i64) -> Result<()> {
        let sql = "DELETE FROM projects WHERE id = ?1";
        self.conn().execute(sql, [id])?;
        Ok(())
    }

    /// Changes that wait are tried again under the new rules.
    pub fn set_rules(&self, id: i64, rule: &str, check: &Check) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "UPDATE projects SET rule = ?2, script = ?3, minutes = ?4, network = ?5, reads = ?6
             WHERE id = ?1",
            params![
                id,
                rule,
                check.script,
                check.minutes as i64,
                check.network,
                json!(check.reads).to_string()
            ],
        )?;
        conn.execute(
            "UPDATE changes SET state = 'queued', checked_tree = ''
             WHERE project_id = ?1 AND state = 'waiting'",
            [id],
        )?;
        Ok(())
    }

    /// None if the caller has no place in it.
    pub fn role(&self, project: i64, caller: &Caller) -> Result<Option<Role>> {
        let Some(person) = caller.person else {
            return Ok(Some(Role::Owner));
        };
        let sql = "SELECT role FROM seats WHERE project_id = ?1 AND person_id = ?2";
        let conn = self.conn();
        let role: Option<String> = conn
            .query_row(sql, [project, person], |r| r.get(0))
            .optional()?;
        Ok(role.map(|role| match role.as_str() {
            "member" => Role::Member,
            _ => Role::Viewer,
        }))
    }

    pub fn seats(&self, project: i64) -> Result<Vec<Value>> {
        self.rows(
            "SELECT p.id, p.name, s.role,
                    (SELECT MAX(last_seen) FROM devices WHERE person_id = p.id)
             FROM seats s JOIN people p ON p.id = s.person_id
             WHERE s.project_id = ?1 ORDER BY p.name COLLATE NOCASE",
            [project],
            |r| {
                Ok(json!({
                    "person": r.get::<_, i64>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "role": r.get::<_, String>(2)?,
                    "lastSeen": r.get::<_, Option<i64>>(3)?,
                }))
            },
        )
    }

    /// What is to be done and what is being done first, then the newest of
    /// what is over.
    pub fn works(&self, project: i64) -> Result<Vec<Value>> {
        self.rows(
            "SELECT id, title, done_when, state, person_id, who, paths, note, touched_at
             FROM works WHERE project_id = ?1
             ORDER BY state NOT IN ('doing', 'open'), state != 'doing',
                      CASE WHEN state IN ('doing', 'open') THEN id ELSE -touched_at END
             LIMIT ?2",
            [project, MAX_OPEN + SHOWN],
            |r| {
                let paths: String = r.get(6)?;
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "title": r.get::<_, String>(1)?,
                    "doneWhen": r.get::<_, String>(2)?,
                    "state": r.get::<_, String>(3)?,
                    "person": r.get::<_, Option<i64>>(4)?,
                    "who": r.get::<_, String>(5)?,
                    "paths": serde_json::from_str::<Value>(&paths).unwrap_or_default(),
                    "note": r.get::<_, String>(7)?,
                    "touchedAt": r.get::<_, i64>(8)?,
                }))
            },
        )
    }

    /// None if there is no title or no room for more.
    pub fn add_work(&self, project: i64, input: &Value) -> Result<Option<i64>> {
        let Some(title) = title_of(input["title"].as_str().unwrap_or_default()) else {
            return Ok(None);
        };
        let conn = self.conn();
        let added = conn.execute(
            "INSERT INTO works(project_id, title, done_when, paths, touched_at)
             SELECT ?1, ?2, ?3, ?4, ?5
             WHERE (SELECT COUNT(*) FROM works
                    WHERE project_id = ?1 AND state IN ('open', 'doing')) < ?6",
            params![
                project,
                title,
                text_of(input["doneWhen"].as_str().unwrap_or_default()),
                json!(paths_of(input)).to_string(),
                now_ms(),
                MAX_OPEN
            ],
        )?;
        Ok((added == 1).then(|| conn.last_insert_rowid()))
    }

    /// Change a piece of work, or take it. The error is a code; `Ok` tells who
    /// else is at the same files. That is a warning and no lock: what decides is
    /// whether the changes can be joined.
    pub fn change_work(
        &self,
        project: i64,
        id: i64,
        caller: &Caller,
        input: &Value,
    ) -> Result<std::result::Result<Vec<Value>, &'static str>> {
        let works = self.works(project)?;
        let Some(work) = works.iter().find(|w| w["id"] == id) else {
            return Ok(Err("not_found"));
        };
        let text = |name: &str| input[name].as_str();
        let state = text("state").or(work["state"].as_str()).unwrap_or("open");
        if !matches!(state, "open" | "doing" | "done" | "dropped") {
            return Ok(Err("not_understood"));
        }
        let mine = work["person"].as_i64() == caller.person && work["who"] == caller.name.as_str();
        // The owner may change it, but takes it over only on purpose, too.
        let held = caller.person.is_some() || text("state") == Some("doing");
        if work["state"] == "doing" && !mine && held && input["over"] != true {
            return Ok(Err("taken"));
        }
        let takes = state == "doing" && (work["state"] != "doing" || input["over"] == true);
        let (person, who) = match state {
            "doing" if !takes => (
                work["person"].as_i64(),
                work["who"].as_str().unwrap_or_default().to_string(),
            ),
            "open" => (None, String::new()),
            _ => (caller.person, caller.name.clone()),
        };
        let paths = match input["paths"].is_array() {
            true => json!(paths_of(input)),
            false => work["paths"].clone(),
        };
        let kept = |name: &str| work[name].as_str().unwrap_or_default().to_string();
        let title = text("title").and_then(title_of);
        self.conn().execute(
            "UPDATE works SET title = ?2, done_when = ?3, state = ?4, person_id = ?5, who = ?6,
                    paths = ?7, note = ?8, touched_at = ?9 WHERE id = ?1",
            params![
                id,
                title.unwrap_or_else(|| kept("title")),
                text("doneWhen").map_or_else(|| kept("doneWhen"), text_of),
                state,
                person,
                who,
                paths.to_string(),
                text("note").map_or_else(|| kept("note"), text_of),
                now_ms()
            ],
        )?;
        let own: Vec<&str> = paths
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let others = works.iter().filter(|w| {
            let theirs = w["paths"].as_array().into_iter().flatten();
            let mut theirs = theirs.filter_map(Value::as_str);
            state == "doing"
                && w["id"] != id
                && w["state"] == "doing"
                && theirs.any(|t| own.iter().any(|o| overlap(o, t)))
        });
        let shown =
            |w: &Value| json!({ "who": w["who"], "title": w["title"], "paths": w["paths"] });
        Ok(Ok(others.map(shown).collect()))
    }

    pub fn finish_work(&self, id: i64, who: &str) -> Result<()> {
        let sql = "UPDATE works SET state = 'done', who = ?2, touched_at = ?3
                   WHERE id = ?1 AND state IN ('open', 'doing')";
        self.conn().execute(sql, params![id, who, now_ms()])?;
        Ok(())
    }

    pub fn decisions(&self, project: &Project, role: Role, caller: &Caller) -> Result<Vec<Value>> {
        self.rows(
            "SELECT id, title, text, state, who, decided_by, at, person_id, device FROM decisions
             WHERE project_id = ?1 ORDER BY state != 'proposed', id DESC LIMIT ?2",
            [project.id, MAX_OPEN],
            |r| {
                let state: String = r.get(3)?;
                let may = may_accept(&project.rule, role, caller, r.get(7)?, r.get(8)?);
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "title": r.get::<_, String>(1)?,
                    "text": r.get::<_, String>(2)?,
                    "who": r.get::<_, String>(4)?,
                    "decidedBy": r.get::<_, String>(5)?,
                    "at": r.get::<_, i64>(6)?,
                    "mayAccept": state == "proposed" && may,
                    "state": state,
                }))
            },
        )
    }

    pub fn propose(&self, project: i64, caller: &Caller, input: &Value) -> Result<Option<i64>> {
        let Some(title) = title_of(input["title"].as_str().unwrap_or_default()) else {
            return Ok(None);
        };
        let conn = self.conn();
        let added = conn.execute(
            "INSERT INTO decisions(project_id, person_id, device, who, title, text, at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7
             WHERE (SELECT COUNT(*) FROM decisions WHERE project_id = ?1) < ?8",
            params![
                project,
                caller.person,
                caller.device,
                caller.name,
                title,
                text_of(input["text"].as_str().unwrap_or_default()),
                now_ms(),
                MAX_OPEN
            ],
        )?;
        Ok((added == 1).then(|| conn.last_insert_rowid()))
    }

    /// `accepted`, `refused`, or `over` for one that does not hold any more.
    pub fn decide_on(&self, project: i64, id: i64, state: &str, who: &str) -> Result<bool> {
        let from = if state == "over" {
            "accepted"
        } else {
            "proposed"
        };
        let sql = "UPDATE decisions SET state = ?3, decided_by = ?4
                   WHERE id = ?1 AND project_id = ?2 AND state = ?5";
        let done = params![id, project, state, who, from];
        Ok(self.conn().execute(sql, done)? == 1)
    }

    pub fn talk(&self, project: i64) -> Result<Vec<Value>> {
        let mut talk = self.rows(
            "SELECT id, about, who, text, at FROM talk WHERE project_id = ?1
             ORDER BY id DESC LIMIT ?2",
            [project, SHOWN],
            |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "about": r.get::<_, String>(1)?,
                    "who": r.get::<_, String>(2)?,
                    "text": r.get::<_, String>(3)?,
                    "at": r.get::<_, i64>(4)?,
                }))
            },
        )?;
        talk.reverse();
        Ok(talk)
    }

    pub fn say(&self, project: i64, who: &str, about: &str, text: &str) -> Result<bool> {
        let text = text_of(text);
        if text.is_empty() {
            return Ok(false);
        }
        let about = title_of(about).unwrap_or_default();
        let sql = "INSERT INTO talk(project_id, about, who, text, at) VALUES (?1, ?2, ?3, ?4, ?5)";
        let said = params![project, about, who, text, now_ms()];
        self.conn().execute(sql, said)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_accepts_what_came_from_themselves() {
        let caller = |device, person| Caller {
            device,
            person,
            name: String::new(),
        };
        let owner = caller(1, None);
        assert!(!may_accept("owner", Role::Owner, &owner, None, 1));
        assert!(may_accept("owner", Role::Owner, &owner, None, 2));
        assert!(may_accept("owner", Role::Owner, &owner, Some(7), 3));
        let member = caller(4, Some(8));
        assert!(!may_accept("owner", Role::Member, &member, Some(7), 3));
        assert!(may_accept("other", Role::Member, &member, Some(7), 3));
        assert!(may_accept("other", Role::Member, &member, None, 1));
        // Another computer of the same person is no other person.
        assert!(!may_accept("other", Role::Member, &member, Some(8), 9));
        assert!(!may_accept("other", Role::Viewer, &member, Some(7), 3));
    }

    #[test]
    fn files_overlap_by_whole_names() {
        assert!(overlap("src", "src/a.rs") && overlap("src/a.rs", "src/a.rs"));
        assert!(!overlap("src/a", "src/a.rs") && !overlap("src", "srcs/a"));
    }
}

//! Other people who work on projects of this server.
//!
//! A person is invited with a code for one computer. What a person's computer
//! may ask for is limited at one place (`web::api`) to the shared projects: no
//! files of the server, no agent, no settings, no chats.

use std::time::Duration;

use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::store::{ServerStore, now_ms};

/// The other person may not be at the computer now.
pub const INVITATION_LIFE: Duration = Duration::from_secs(48 * 60 * 60);
const MAX_NAME_CHARS: usize = 40;

/// How the agent of the server is called in projects. No person may be.
pub const AGENT: &str = "Server agent";

/// Who asks for something.
#[derive(Debug, Clone, PartialEq)]
pub struct Caller {
    pub device: i64,
    /// None is the owner.
    pub person: Option<i64>,
    /// Empty for the owner.
    pub name: String,
}

/// What a name may be: one line that shows what it is.
pub fn clean_name(name: &str) -> Option<String> {
    let name = cortex_core::redact::sanitize_line(name).0;
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let fits = (1..=MAX_NAME_CHARS).contains(&name.chars().count());
    // A name is a part of paths and commands in the terminal.
    let is_free = !name.eq_ignore_ascii_case(AGENT);
    (fits && is_free && !name.starts_with(['-', '.']) && !name.contains(['/', '\\']))
        .then_some(name)
}

impl ServerStore {
    pub fn caller(&self, device: i64) -> Result<Caller> {
        let found = "SELECT p.id, p.name FROM devices d JOIN people p ON p.id = d.person_id
                     WHERE d.id = ?1";
        let person: Option<(i64, String)> = self
            .conn()
            .query_row(found, [device], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let (person, name) = person.map_or((None, String::new()), |(id, name)| (Some(id), name));
        Ok(Caller {
            device,
            person,
            name,
        })
    }

    /// Those who are not removed, with their projects.
    pub fn people(&self) -> Result<Vec<Value>> {
        let conn = self.conn();
        let mut found = conn.prepare(
            "SELECT id, name, created_at,
                    (SELECT MAX(last_seen) FROM devices WHERE person_id = people.id),
                    (SELECT COUNT(*) FROM devices WHERE person_id = people.id),
                    (SELECT json_group_array(json_object(
                         'project', p.id, 'name', p.name, 'role', s.role))
                     FROM seats s JOIN projects p ON p.id = s.project_id
                     WHERE s.person_id = people.id)
             FROM people WHERE removed_at IS NULL ORDER BY name COLLATE NOCASE",
        )?;
        let rows = found.query_map([], |r| {
            let seats: String = r.get(5)?;
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "name": r.get::<_, String>(1)?,
                "createdAt": r.get::<_, i64>(2)?,
                "lastSeen": r.get::<_, Option<i64>>(3)?,
                "devices": r.get::<_, i64>(4)?,
                "seats": serde_json::from_str::<Value>(&seats).unwrap_or_default(),
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn is_person(&self, id: i64) -> Result<bool> {
        let found = "SELECT EXISTS (SELECT 1 FROM people WHERE id = ?1 AND removed_at IS NULL)";
        Ok(self.conn().query_row(found, [id], |r| r.get(0))?)
    }

    /// None if the name is taken: two people with one name could not be told
    /// apart in what they did.
    pub fn add_person(&self, name: &str) -> Result<Option<i64>> {
        let conn = self.conn();
        let added = conn.execute(
            "INSERT INTO people(name, created_at) SELECT ?1, ?2
             WHERE NOT EXISTS (SELECT 1 FROM people
                               WHERE name = ?1 COLLATE NOCASE AND removed_at IS NULL)",
            params![name, now_ms()],
        )?;
        Ok((added == 1).then(|| conn.last_insert_rowid()))
    }

    /// The person is out at once, with every computer. What the person did
    /// stays; what waits to come in does not come in.
    pub fn remove_person(&self, id: i64) -> Result<bool> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let removed = tx.execute(
            "UPDATE people SET removed_at = ?2 WHERE id = ?1 AND removed_at IS NULL",
            [id, now_ms()],
        )?;
        for sql in [
            "DELETE FROM devices WHERE person_id = ?1",
            "DELETE FROM links WHERE person_id = ?1",
            "DELETE FROM seats WHERE person_id = ?1",
            "UPDATE works SET state = 'open', person_id = NULL, who = ''
             WHERE person_id = ?1 AND state = 'doing'",
            "UPDATE changes SET state = 'withdrawn', why = 'person_removed'
             WHERE person_id = ?1 AND state IN ('queued', 'waiting', 'running')",
        ] {
            tx.execute(sql, [id])?;
        }
        tx.commit()?;
        Ok(removed == 1)
    }

    /// Give a person a place in a project, change it, or take it away.
    pub fn set_seat(&self, project: i64, person: i64, role: Option<&str>) -> Result<()> {
        let conn = self.conn();
        match role {
            Some(role) => conn.execute(
                "INSERT INTO seats(project_id, person_id, role) VALUES (?1, ?2, ?3)
                 ON CONFLICT DO UPDATE SET role = ?3",
                params![project, person, role],
            )?,
            None => {
                for sql in [
                    "UPDATE works SET state = 'open', person_id = NULL, who = ''
                     WHERE project_id = ?1 AND person_id = ?2 AND state = 'doing'",
                    "UPDATE changes SET state = 'withdrawn', why = 'person_removed'
                     WHERE project_id = ?1 AND person_id = ?2
                           AND state IN ('queued', 'waiting', 'running')",
                ] {
                    conn.execute(sql, [project, person])?;
                }
                conn.execute(
                    "DELETE FROM seats WHERE project_id = ?1 AND person_id = ?2",
                    [project, person],
                )?
            }
        };
        Ok(())
    }
}

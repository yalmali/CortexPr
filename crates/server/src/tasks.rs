//! Tasks that an agent on another computer gives to the agent of this server.
//!
//! A task is a chat of the agent that remembers which device gave it. So the
//! owner sees it, can go on with it, stop it and undo what it did, as in any
//! other chat. The device that gave a task cannot allow its actions: a misled
//! agent could otherwise approve what it asked for itself.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use crate::acts::{Action, new_id};
use crate::chat::{By, Chats, Refused, Sender};
use crate::files::encode;
use crate::store::ServerStore;

/// Orders of one device in an hour. More is most likely a loop.
const PER_HOUR: usize = 40;
const HOUR: Duration = Duration::from_secs(3600);
const MAX_LISTED: i64 = 30;

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    /// The number of its chat.
    pub id: i64,
    pub title: String,
    /// Name of the device that gave it.
    pub by: String,
    pub updated_at: i64,
    /// Of the newest answer: `running`, `done`, `cut`, `stopped` or `failed`.
    pub state: String,
    pub waits: bool,
}

/// A file or folder that the agent gives.
#[derive(Debug, Serialize, PartialEq)]
pub struct Given {
    /// Encoded, as everywhere in the requests for files.
    pub path: String,
    /// None for a folder, or if it is gone.
    pub size: Option<u64>,
}

/// A task with what came of its newest order.
#[derive(Debug, Serialize)]
pub struct Report {
    #[serde(flatten)]
    pub task: Task,
    /// What the agent said last, without what it said between its steps.
    pub text: String,
    pub error: String,
    pub files: Vec<Given>,
    /// Number of the answer, which is another one after a further order.
    pub answer: i64,
    /// What waits for the owner.
    pub asks: Vec<Action>,
    /// Actions until now, to show that it goes on.
    pub steps: usize,
}

/// When each device gave its last orders.
#[derive(Default)]
pub struct Orders(Mutex<HashMap<i64, Vec<Instant>>>);

impl Orders {
    fn is_too_many(&self, device: i64) -> bool {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let times = all.entry(device).or_default();
        times.retain(|t| t.elapsed() < HOUR);
        times.push(Instant::now());
        times.len() > PER_HOUR
    }
}

impl ServerStore {
    /// Newest first; with `id` only this one.
    pub fn tasks(&self, id: Option<i64>) -> Result<Vec<Task>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, title, task_by, updated_at,
                    COALESCE((SELECT state FROM messages WHERE chat_id = chats.id
                              ORDER BY id DESC LIMIT 1), 'stopped'),
                    EXISTS (SELECT 1 FROM actions
                            WHERE chat_id = chats.id AND state = 'waiting')
             FROM chats WHERE task_of IS NOT NULL AND (?1 IS NULL OR id = ?1)
             ORDER BY updated_at DESC, id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![id, MAX_LISTED], |r| {
            Ok(Task {
                id: r.get(0)?,
                title: r.get(1)?,
                by: r.get(2)?,
                updated_at: r.get(3)?,
                state: r.get(4)?,
                waits: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The running task with exactly this order from this device.
    fn same_task(&self, device: i64, text: &str) -> Result<Option<i64>> {
        let sql = "SELECT c.id FROM chats c
                   JOIN messages a ON a.id = (SELECT MAX(id) FROM messages WHERE chat_id = c.id)
                   JOIN messages q ON q.id = (SELECT MAX(id) FROM messages
                                              WHERE chat_id = c.id AND role = 'user')
                   WHERE c.task_of = ?1 AND a.state = 'running' AND q.text = ?2";
        let conn = self.conn();
        Ok(conn
            .query_row(sql, params![device, text], |r| r.get(0))
            .optional()?)
    }

    /// Whether this device gave the task that the action belongs to.
    pub fn is_own_task(&self, action: i64, device: i64) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM actions a JOIN chats c ON c.id = a.chat_id
                                  WHERE a.id = ?1 AND c.task_of = ?2)";
        Ok(self.conn().query_row(sql, [action, device], |r| r.get(0))?)
    }
}

impl Chats {
    /// Take a new task, or a further order for an old one. The same order
    /// again, while it is worked on, is the first one: its sender may have
    /// lost the answer.
    pub fn give_task(
        &self,
        id: Option<i64>,
        device: i64,
        text: &str,
    ) -> Result<Result<i64, Refused>> {
        if let Some(same) = self.store.same_task(device, text)?
            && id.is_none_or(|id| id == same)
        {
            return Ok(Ok(same));
        }
        if let Some(id) = id
            && self.store.tasks(Some(id))?.is_empty()
        {
            return Ok(Err(Refused::NotFound));
        }
        if self.orders.is_too_many(device) {
            return Ok(Err(Refused::TooMany));
        }
        let name = self.store.name_of(device)?;
        let sender = Sender { device, name };
        self.send_from(id, "", true, text, By::Agent(&sender))
    }

    pub fn task(&self, id: i64) -> Result<Option<Report>> {
        let Some(task) = self.store.tasks(Some(id))?.pop() else {
            return Ok(None);
        };
        let Some(answer) = self
            .chat(id)?
            .and_then(|c| c.messages.into_iter().next_back())
        else {
            return Ok(None);
        };
        let given = |a: &&Action| a.tool == "give_file" && a.state == "done";
        let files = answer.actions.iter().filter(given);
        let mut files: Vec<Given> = files
            .filter_map(|a| a.input["path"].as_str())
            .map(|path| {
                let meta = std::fs::metadata(path).ok();
                Given {
                    path: encode(Path::new(path)),
                    size: meta.filter(|m| m.is_file()).map(|m| m.len()),
                }
            })
            .collect();
        files.dedup();
        let from = answer.actions.last().map_or(0, |a| a.place);
        let text = answer.text.get(from..).unwrap_or(&answer.text).trim();
        Ok(Some(Report {
            files,
            answer: answer.id,
            text: text.to_string(),
            steps: answer.actions.len(),
            // Read later than the list: the answer can have ended meanwhile.
            task: Task {
                state: answer.state,
                ..task
            },
            error: answer.error,
            asks: answer
                .actions
                .into_iter()
                .filter(|a| a.state == "waiting")
                .collect(),
        }))
    }

    pub fn stop_task(&self, id: i64) -> Result<bool> {
        let Some(chat) = self.chat(id)? else {
            return Ok(false);
        };
        Ok(chat.messages.last().is_some_and(|m| self.stop(m.id)))
    }

    /// A new folder for the files that come with a task.
    pub fn folder_for_task(&self) -> Result<PathBuf> {
        let name = &new_id()?[..12];
        let folder = self.acts.home.join("Cortex").join("inbox").join(name);
        std::fs::create_dir_all(&folder)?;
        Ok(folder)
    }
}

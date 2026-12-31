//! How a change becomes a part of a shared project.
//!
//! One after the other: the change is joined with the newest state, the joined
//! result is tried with the check of the owner, somebody accepts it if the
//! project wants that, and only then the project moves forward, in one step. As
//! long as anything is missing, the project stays as it is.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use cortex_privd::run::{self, Order, Shelter};
use rusqlite::{OptionalExtension, Row, params};
use serde_json::{Value, json};

use crate::acts::{Acts, follow, new_id, shorten, stop_units};
use crate::people::Caller;
use crate::projects::{Project, Role, clean_lines, may_accept};
use crate::repo::{Joined, Repo, Touched};
use crate::store::{ServerStore, now_ms};

/// A change that ended the server twice is not tried a third time by itself.
const MAX_TRIES: i64 = 2;
const SHOWN: i64 = 60;
/// Of one person that wait at the same time.
const MAX_WAITING: i64 = 20;
const MAX_FILES_SHOWN: usize = 200;

#[derive(Debug, Clone)]
struct Change {
    id: i64,
    project: i64,
    work: Option<i64>,
    who: String,
    title: String,
    head: String,
    undoes: Option<i64>,
    checked_tree: String,
    accepted_by: Option<String>,
    landed: String,
    tries: i64,
}

pub struct New<'a> {
    pub project: i64,
    pub caller: &'a Caller,
    pub title: &'a str,
    pub work: Option<i64>,
    pub head: &'a str,
    pub undoes: Option<i64>,
    pub accepted_by: Option<&'a str>,
}

const CHANGE: &str = "SELECT id, project_id, work_id, who, title, head, undoes, checked_tree,
                             accepted_by, landed, tries FROM changes";

fn change(r: &Row) -> rusqlite::Result<Change> {
    Ok(Change {
        id: r.get(0)?,
        project: r.get(1)?,
        work: r.get(2)?,
        who: r.get(3)?,
        title: r.get(4)?,
        head: r.get(5)?,
        undoes: r.get(6)?,
        checked_tree: r.get(7)?,
        accepted_by: r.get(8)?,
        landed: r.get(9)?,
        tries: r.get(10)?,
    })
}

impl ServerStore {
    fn next_change(&self) -> Result<Option<Change>> {
        let sql = format!("{CHANGE} WHERE state = 'queued' ORDER BY id LIMIT 1");
        Ok(self.conn().query_row(&sql, [], change).optional()?)
    }

    fn change(&self, id: i64) -> Result<Option<Change>> {
        let sql = format!("{CHANGE} WHERE id = ?1");
        Ok(self.conn().query_row(&sql, [id], change).optional()?)
    }

    pub fn has_queued_changes(&self) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM changes WHERE state = 'queued')";
        Ok(self.conn().query_row(sql, [], |r| r.get(0))?)
    }

    /// From one state to the next; false if it is not in the first any more,
    /// because somebody took it back meanwhile.
    fn move_change(&self, id: i64, from: &str, to: &str, why: &str) -> Result<bool> {
        let sql = "UPDATE changes SET state = ?3, why = ?4, ended_at = ?5
                   WHERE id = ?1 AND state = ?2";
        let ended = (!matches!(to, "queued" | "running" | "waiting")).then(now_ms);
        Ok(self
            .conn()
            .execute(sql, params![id, from, to, why, ended])?
            == 1)
    }

    /// Changes of a project, those that are not over first.
    pub fn changes(
        &self,
        project: &Project,
        role: Role,
        caller: &Caller,
        only: Option<i64>,
    ) -> Result<Vec<Value>> {
        self.rows(
            "SELECT id, work_id, person_id, device, who, title, undoes, state, why, files,
                    CASE WHEN ?3 IS NULL THEN substr(output, -600) ELSE output END,
                    accepted_by, landed, at, ended_at, checked_tree != '',
                    (SELECT id FROM changes u WHERE u.undoes = changes.id
                                                AND u.state NOT IN ('refused', 'withdrawn',
                                                                    'conflict', 'failed')),
                    NOT EXISTS (SELECT 1 FROM changes e WHERE e.project_id = ?1
                                                AND e.landed != '' AND e.id < changes.id)
             FROM changes WHERE project_id = ?1 AND (?3 IS NULL OR id = ?3)
             ORDER BY state NOT IN ('queued', 'running', 'waiting'), id DESC LIMIT ?2",
            params![project.id, SHOWN, only],
            |r| {
                let (person, device): (Option<i64>, i64) = (r.get(2)?, r.get(3)?);
                let state: String = r.get(7)?;
                let files: String = r.get(9)?;
                let mine = match caller.person {
                    None => person.is_none(),
                    person_here => person == person_here,
                };
                let open = matches!(state.as_str(), "queued" | "running" | "waiting");
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "work": r.get::<_, Option<i64>>(1)?,
                    "who": r.get::<_, String>(4)?,
                    "title": r.get::<_, String>(5)?,
                    "undoes": r.get::<_, Option<i64>>(6)?,
                    "why": r.get::<_, String>(8)?,
                    "files": serde_json::from_str::<Value>(&files).unwrap_or_default(),
                    "output": r.get::<_, String>(10)?,
                    "acceptedBy": r.get::<_, Option<String>>(11)?,
                    "landed": r.get::<_, String>(12)?,
                    "at": r.get::<_, i64>(13)?,
                    "endedAt": r.get::<_, Option<i64>>(14)?,
                    "checked": r.get::<_, bool>(15)?,
                    "undoneBy": r.get::<_, Option<i64>>(16)?,
                    "isFirst": r.get::<_, bool>(17)?,
                    "mayAccept": state == "waiting"
                        && may_accept(&project.rule, role, caller, person, device),
                    "mayWithdraw": open && (mine || role == Role::Owner),
                    "state": state,
                }))
            },
        )
    }

    /// The error is a code.
    pub fn add_change(&self, new: &New) -> Result<std::result::Result<i64, &'static str>> {
        let conn = self.conn();
        let same: Option<i64> = conn
            .query_row(
                "SELECT id FROM changes WHERE project_id = ?1 AND head = ?2 AND undoes IS ?3
                        AND state IN ('queued', 'running', 'waiting')",
                params![new.project, new.head, new.undoes],
                |r| r.get(0),
            )
            .optional()?;
        // Its sender may have lost the answer.
        if let Some(same) = same {
            return Ok(Ok(same));
        }
        let added = conn.execute(
            "INSERT INTO changes(project_id, work_id, person_id, device, who, title, head, undoes,
                                 accepted_by, state, at)
             SELECT ?1, (SELECT id FROM works WHERE id = ?2 AND project_id = ?1),
                    ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'queued', ?10
             WHERE (SELECT COUNT(*) FROM changes
                    WHERE person_id IS ?3 AND state IN ('queued', 'running', 'waiting')) < ?11",
            params![
                new.project,
                new.work,
                new.caller.person,
                new.caller.device,
                new.caller.name,
                new.title,
                new.head,
                new.undoes,
                new.accepted_by,
                now_ms(),
                MAX_WAITING
            ],
        )?;
        Ok(if added == 1 {
            Ok(conn.last_insert_rowid())
        } else {
            Err("too_many")
        })
    }
}

/// The projects on the disk, and the one who moves them forward.
pub struct Landing {
    pub(crate) store: Arc<ServerStore>,
    pub(crate) acts: Arc<Acts>,
    pub(crate) dir: PathBuf,
    /// Held while something in a repository changes.
    one: Mutex<()>,
    /// The change that is tried now, and its unit.
    now: Mutex<Option<(i64, String)>>,
    ends: AtomicBool,
    /// Whether code of others can be shut in here, and whether it then has
    /// processes of its own.
    shelter: OnceLock<std::result::Result<bool, String>>,
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

/// Also what a check left without the right to delete it.
pub(crate) fn remove_folder(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fn open_up(path: &Path) {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            // Not through links.
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                open_up(&entry.path());
            }
        }
    }
    if fs::remove_dir_all(path).is_err() && path.exists() {
        open_up(path);
        let _ = fs::remove_dir_all(path);
    }
}

impl Landing {
    /// `dir` is the folder of the server.
    pub fn new(store: Arc<ServerStore>, acts: Arc<Acts>, dir: &Path) -> Arc<Self> {
        let made = Arc::new(Self {
            store,
            acts,
            dir: dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()),
            one: Mutex::default(),
            now: Mutex::default(),
            ends: AtomicBool::new(false),
            shelter: OnceLock::new(),
        });
        made.acts.set_landing(&made);
        made
    }

    /// All of a project that `caller` may see.
    pub fn tell(&self, project: &Project, role: Role, caller: &Caller) -> Result<Value> {
        let store = &self.store;
        let mut shown = json!(project);
        if role != Role::Owner {
            // Folders of the owner's server.
            shown["check"]["reads"] = json!([]);
        }
        Ok(json!({
            "project": shown,
            "role": role.name(),
            "me": caller.person,
            "tip": self.repo(project.id)?.tip(),
            "seats": store.seats(project.id)?,
            "works": store.works(project.id)?,
            "changes": store.changes(project, role, caller, None)?,
            "decisions": store.decisions(project, role, caller)?,
            "talk": store.talk(project.id)?,
        }))
    }

    /// Where bundles come in and go out.
    pub fn exchange(&self) -> Result<PathBuf> {
        let path = self.dir.join("exchange");
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    /// Bundles that nobody fetched or sent to the end.
    pub fn tidy_exchange(&self) -> Result<()> {
        for entry in fs::read_dir(self.exchange()?)?.flatten() {
            let time = entry.metadata().and_then(|m| m.modified());
            let age = time.ok().and_then(|t| t.elapsed().ok());
            if age.is_some_and(|a| a.as_secs() > 24 * 60 * 60) {
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(())
    }

    /// A repository that is gone, as after a move to a new disk, comes back
    /// from the backup, or empty.
    pub fn repo(&self, project: i64) -> Result<Repo> {
        let dir = self.dir.join("projects").join(format!("{project}.git"));
        if dir.join("HEAD").exists() {
            return Ok(Repo::at(dir));
        }
        let repo = Repo::create(dir)?;
        let kept = self.store.backup_of_project(project);
        if kept.exists()
            && let Ok(tip) = repo.take(&kept, false)?
        {
            repo.move_main(&tip, None)?;
        }
        Ok(repo)
    }

    pub fn remove_project(&self, project: i64) -> Result<()> {
        let _one = held(&self.one);
        self.store.remove_project(project)?;
        remove_folder(&self.dir.join("projects").join(format!("{project}.git")));
        remove_folder(&self.home_of_checks(project));
        let _ = fs::remove_file(self.store.backup_of_project(project));
        Ok(())
    }

    /// The newest state of each project beside the backups of the lists.
    pub fn backup(&self) -> Result<()> {
        for project in self.store.projects()? {
            let repo = self.repo(project.id)?;
            let Some(tip) = repo.tip() else { continue };
            let to = self.store.backup_of_project(project.id);
            let part = to.with_extension("part");
            repo.bundle(&tip, &[], &part)?;
            fs::File::open(&part)?.sync_all()?;
            fs::rename(&part, &to)?;
        }
        Ok(())
    }

    fn home_of_checks(&self, project: i64) -> PathBuf {
        self.store
            .work_dir()
            .join("checks")
            .join(format!("home-{project}"))
    }

    /// After a start: what was on its way when the server ended.
    pub fn recover(&self) -> Result<()> {
        for entry in fs::read_dir(self.store.work_dir().join("checks"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if entry.file_name().as_encoded_bytes().starts_with(b"work-") {
                remove_folder(&entry.path());
            }
        }
        let cut: Vec<(Change, String)> = {
            let conn = self.store.conn();
            let sql = CHANGE.replace(" FROM", ", unit FROM") + " WHERE state = 'running'";
            let mut found = conn.prepare(&sql)?;
            let rows = found.query_map([], |r| Ok((change(r)?, r.get(11)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (change, unit) in cut {
            if !unit.is_empty() {
                stop_units(&run::unit(&unit));
            }
            // The project moves in one step; it did or it did not.
            let is_in = !change.landed.is_empty()
                && self.repo(change.project)?.is_part_of_main(&change.landed);
            if is_in {
                self.arrived(&change)?;
            } else if change.tries < MAX_TRIES {
                self.store.move_change(change.id, "running", "queued", "")?;
            } else {
                self.store
                    .move_change(change.id, "running", "failed", "interrupted")?;
            }
        }
        Ok(())
    }

    /// Work through what waits, beside the caller.
    pub fn go_on(self: &Arc<Self>) {
        let this = self.clone();
        std::thread::spawn(move || {
            if let Err(e) = this.work() {
                eprintln!("cortex-server: shared projects: {e:#}");
            }
        });
    }

    /// Until nothing waits. Only one at a time does this.
    pub fn work(&self) -> Result<()> {
        let _one = held(&self.one);
        while !self.ends.load(Ordering::Relaxed) && !self.store.is_halted()? {
            let Some(change) = self.store.next_change()? else {
                break;
            };
            {
                let conn = self.store.conn();
                let begun = "UPDATE changes SET state = 'running', tries = tries + 1, landed = ''
                             WHERE id = ?1 AND state = 'queued'";
                if conn.execute(begun, [change.id])? == 0 {
                    continue;
                }
            }
            if let Err(e) = self.bring_in(&change) {
                eprintln!("cortex-server: change {}: {e:#}", change.id);
                self.store
                    .move_change(change.id, "running", "failed", "server_failed")?;
            }
            *held(&self.now) = None;
        }
        Ok(())
    }

    fn bring_in(&self, change: &Change) -> Result<()> {
        let project = self.store.project(change.project)?.context("no project")?;
        let repo = self.repo(project.id)?;
        let end = |state: &str, why: &str| -> Result<()> {
            let moved = self.store.move_change(change.id, "running", state, why)?;
            if state != "waiting" {
                repo.forget(change.id)?;
            }
            // Its sender took it back: no news for anybody.
            if !moved {
                return Ok(());
            }
            if state == "failed" || state == "conflict" {
                self.store
                    .notice("change_failed", &change.title, Some(project.id))?;
            }
            Ok(())
        };
        let tip = repo.tip();
        let joined = match (&tip, change.undoes) {
            (None, _) => Joined::Tree(repo.tree(&change.head)?),
            (Some(tip), None) => repo.join(tip, &change.head)?,
            (Some(tip), Some(undone)) => {
                let undone = self.store.change(undone)?.context("nothing to undo")?;
                repo.without(tip, &undone.landed)?
            }
        };
        let tree = match joined {
            Joined::Tree(tree) => tree,
            Joined::Conflict(files) => {
                let files: Vec<Touched> = files
                    .into_iter()
                    .map(|path| Touched {
                        path,
                        added: None,
                        removed: None,
                    })
                    .collect();
                self.set_files(change.id, &files)?;
                return end("conflict", "");
            }
        };
        if let Some(tip) = &tip
            && repo.tree(tip)? == tree
        {
            return end("failed", "nothing_new");
        }
        let files = repo.touched(
            tip.as_deref(),
            &tree_as_commit(&repo, &tree, tip.as_deref())?,
        )?;
        self.set_files(change.id, &files)?;
        let script = project.check.script.trim();
        if !script.is_empty() && change.checked_tree != tree {
            let tried = self.check(change, &project, &repo, &tree)?;
            if self.ends.load(Ordering::Relaxed) || self.store.is_halted()? {
                // That says nothing about the change; it begins again later.
                let sql = "UPDATE changes SET state = 'queued', tries = tries - 1
                           WHERE id = ?1 AND state = 'running'";
                self.store.conn().execute(sql, [change.id])?;
                return Ok(());
            }
            if let Err(why) = tried {
                return end("failed", why);
            }
            let sql = "UPDATE changes SET checked_tree = ?2 WHERE id = ?1";
            self.store.conn().execute(sql, params![change.id, tree])?;
        }
        if project.rule != "check" && change.accepted_by.is_none() {
            end("waiting", "")?;
            return self
                .store
                .notice("change_waits", &change.title, Some(project.id));
        }
        let message = match change.undoes {
            Some(undone) => format!(
                "{}\n\nCortex-Change: {}\nCortex-Undoes: {undone}\n",
                change.title, change.id
            ),
            None => format!("{}\n\nCortex-Change: {}\n", change.title, change.id),
        };
        let landed = match &tip {
            // The history that the owner brings along stays as it is.
            None => change.head.clone(),
            Some(tip) if change.undoes.is_some() => {
                repo.commit(&tree, &[tip], &change.who, &message)?
            }
            Some(tip) => repo.commit(&tree, &[tip, &change.head], &change.who, &message)?,
        };
        // Written down first: after a power cut this tells whether it is in.
        let sql = "UPDATE changes SET landed = ?2 WHERE id = ?1 AND state = 'running'";
        if self.store.conn().execute(sql, params![change.id, landed])? == 0 {
            return Ok(());
        }
        if !repo.move_main(&landed, tip.as_deref())? {
            bail!("the project moved meanwhile");
        }
        self.arrived(change)?;
        repo.forget(change.id)?;
        repo.tidy_up();
        Ok(())
    }

    fn arrived(&self, change: &Change) -> Result<()> {
        self.store.move_change(change.id, "running", "landed", "")?;
        if let Some(work) = change.work {
            self.store.finish_work(work, &change.who)?;
        }
        Ok(())
    }

    fn set_files(&self, id: i64, files: &[Touched]) -> Result<()> {
        let files = &files[..files.len().min(MAX_FILES_SHOWN)];
        let sql = "UPDATE changes SET files = ?2 WHERE id = ?1";
        let files = json!(files).to_string();
        self.store.conn().execute(sql, params![id, files])?;
        Ok(())
    }

    /// Try the joined result. The inner error is a code for what went wrong.
    fn check(
        &self,
        change: &Change,
        project: &Project,
        repo: &Repo,
        tree: &str,
    ) -> Result<std::result::Result<(), &'static str>> {
        let own_processes = match self.shelter() {
            Ok(own) => own,
            Err(why) => {
                self.set_output(change.id, &why)?;
                return Ok(Err("no_shelter"));
            }
        };
        let checks = self.store.work_dir().join("checks");
        let home = self.home_of_checks(project.id);
        fs::create_dir_all(&home)?;
        let work = tempfile::Builder::new()
            .prefix("work-")
            .tempdir_in(&checks)?;
        let work = work.keep();
        let folder = work.join(project.name.replace(['"', '\\', ':'], "_"));
        fs::create_dir(&folder)?;
        repo.lay_out(tree, &folder)?;
        let unit = new_id()?;
        *held(&self.now) = Some((change.id, unit.clone()));
        let sql = "UPDATE changes SET unit = ?2 WHERE id = ?1";
        self.store.conn().execute(sql, params![change.id, unit])?;
        let seconds = project.check.minutes.max(1) * 60;
        let began = Instant::now();
        let ran = self.shut_in(
            &Order {
                id: &unit,
                script: &format!("export CI=true\n{}", project.check.script),
                seconds,
                folder: &folder,
                hidden: &self.hidden(),
            },
            &Shelter {
                writes: &[&folder, &home],
                reads: &project.check.reads,
                home: &home,
                network: project.check.network,
                own_processes,
            },
            &|_| self.goes_on(change.id),
        );
        remove_folder(&work);
        let (output, code) = ran?;
        self.set_output(change.id, &output)?;
        Ok(if code == 0 && self.goes_on(change.id) {
            Ok(())
        } else if began.elapsed().as_secs() >= seconds {
            Err("too_slow")
        } else {
            Err("check_failed")
        })
    }

    /// Whether the change is still wanted.
    fn goes_on(&self, id: i64) -> bool {
        let sql = "SELECT state = 'running' FROM changes WHERE id = ?1";
        let wanted = self.store.conn().query_row(sql, [id], |r| r.get(0));
        wanted.unwrap_or(false)
            && !self.ends.load(Ordering::Relaxed)
            && !self.store.is_halted().unwrap_or(true)
    }

    fn set_output(&self, id: i64, output: &str) -> Result<()> {
        let output = shorten(&self.acts.without_secrets(output));
        let output = clean_lines(&output);
        let sql = "UPDATE changes SET output = ?2 WHERE id = ?1";
        self.store.conn().execute(sql, params![id, output])?;
        Ok(())
    }

    pub(crate) fn hidden(&self) -> Vec<String> {
        let mut hidden = self.acts.hidden.clone();
        hidden.push(self.dir.display().to_string());
        if self.store.work_dir() != self.dir {
            hidden.push(self.store.work_dir().display().to_string());
        }
        hidden
    }

    /// The home folder of a connected program.
    pub(crate) fn folder_of_tools(&self, id: i64) -> PathBuf {
        self.store.work_dir().join("tools").join(id.to_string())
    }

    /// Run something of others where it can reach nothing of the owner.
    pub fn shut_in(
        &self,
        order: &Order,
        shelter: &Shelter,
        news: &dyn Fn(&str) -> bool,
    ) -> Result<(String, i64)> {
        follow(run::sheltered(order, shelter), order.id, news)
    }

    /// Tried once with a file and a process of the owner. If the shelter does
    /// not hold on this system, nothing of others is run at all.
    pub fn shelter(&self) -> std::result::Result<bool, String> {
        let holds = |own_processes: bool| -> Result<()> {
            let home = self.store.work_dir().join("checks").join("trial");
            fs::create_dir_all(&home)?;
            let secret = tempfile::NamedTempFile::new_in(&self.acts.home)?;
            fs::write(secret.path(), "seen")?;
            let own = self.store.work_dir().join("checks").join("seen");
            fs::write(&own, "seen")?;
            let mut other = cortex_privd::account::as_owner("sleep").arg("60").spawn()?;
            let order = Order {
                id: &new_id()?,
                script: &format!(
                    "cat '{}' '{}' 2>/dev/null; kill -0 {} 2>/dev/null && echo signals; \
                     touch here || echo closed; rm -f here; echo end",
                    secret.path().display(),
                    own.display(),
                    other.id(),
                ),
                seconds: 20,
                folder: &home,
                hidden: &self.hidden(),
            };
            let shelter = Shelter {
                writes: &[&home],
                reads: &[],
                home: &home,
                network: false,
                own_processes,
            };
            let tried = run::sheltered(&order, &shelter).output();
            let _ = other.kill();
            let _ = other.wait();
            let _ = fs::remove_file(&own);
            remove_folder(&home);
            let tried = tried?;
            let said = String::from_utf8_lossy(&tried.stdout).into_owned();
            if said.trim() != "end" {
                let why = String::from_utf8_lossy(&tried.stderr).trim().to_string();
                bail!("{}", if why.is_empty() { said } else { why });
            }
            Ok(())
        };
        let found = self.shelter.get_or_init(|| match holds(true) {
            Ok(()) => Ok(true),
            Err(_) => holds(false).map(|()| false).map_err(|e| format!("{e:#}")),
        });
        found.clone()
    }

    /// Take back a change that is not in yet.
    pub fn withdraw(&self, id: i64) -> Result<bool> {
        let sql = "UPDATE changes SET state = 'withdrawn', why = '', ended_at = ?2
                   WHERE id = ?1 AND state IN ('queued', 'waiting')
                         OR id = ?1 AND state = 'running' AND landed = ''";
        // One that is tried now notices it by itself.
        Ok(self.store.conn().execute(sql, [id, now_ms()])? == 1)
    }

    /// Somebody's answer to a change that waits.
    pub fn answer(self: &Arc<Self>, id: i64, accept: bool, who: &str, why: &str) -> Result<bool> {
        let done = if accept {
            let sql = "UPDATE changes SET state = 'queued', accepted_by = ?2, tries = 0
                       WHERE id = ?1 AND state = 'waiting'";
            self.store.conn().execute(sql, params![id, who])? == 1
        } else {
            let sql = "UPDATE changes SET state = 'refused', accepted_by = ?2, why = ?3,
                              ended_at = ?4 WHERE id = ?1 AND state = 'waiting'";
            let refused = params![id, who, why, now_ms()];
            self.store.conn().execute(sql, refused)? == 1
        };
        if done && accept {
            self.go_on();
        }
        Ok(done)
    }

    /// The server ends: what is tried now begins again at the next start.
    pub fn end(&self) {
        self.ends.store(true, Ordering::Relaxed);
        self.stop_now();
        drop(held(&self.one));
    }

    /// Also at an emergency stop.
    pub fn stop_now(&self) {
        let now = held(&self.now).clone();
        if let Some((_, unit)) = now {
            stop_units(&run::unit(&unit));
        }
    }

    pub fn change_text(&self, project: i64, id: i64) -> Result<Option<(String, bool)>> {
        let Some(change) = self.store.change(id)?.filter(|c| c.project == project) else {
            return Ok(None);
        };
        let repo = self.repo(project)?;
        if !change.landed.is_empty() && repo.has(&change.landed) {
            let before = format!("{}^1", change.landed);
            let before = repo.has_parent(&change.landed).then_some(before);
            return repo.diff(before.as_deref(), &change.landed).map(Some);
        }
        if change.undoes.is_some() || !repo.has(&change.head) {
            return Ok(Some((String::new(), true)));
        }
        repo.diff(repo.tip().as_deref(), &change.head).map(Some)
    }
}

/// So that a joined tree can be compared like any commit.
fn tree_as_commit(repo: &Repo, tree: &str, tip: Option<&str>) -> Result<String> {
    let parents: Vec<&str> = tip.into_iter().collect();
    repo.commit(tree, &parents, "", "-")
}

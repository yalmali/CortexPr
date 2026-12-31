//! What the agent does on this computer: the record of it, the approval of the
//! owner before a change, and the way back.
//!
//! An approval is a row in the database that only a signed-in device can set,
//! and it counts for one action with its exact text. Nothing that a model
//! writes, and nothing that a command prints, can become one.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak, mpsc};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use cortex_link::keys::Keys;
use cortex_privd::account::as_owner;
use cortex_privd::ask::ask;
use cortex_privd::kept::{Kept, No};
use cortex_privd::run::{self, Order, Reach};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};

use crate::bench;
use crate::files::Files;
use crate::health::{self, Health};
use crate::landing::Landing;
use crate::machine;
use crate::mail;
use crate::skills;
use crate::store::{ServerStore, now_ms, secret};
use crate::tools::{self, Use};

/// How soon a stop is noticed.
const TICK: Duration = Duration::from_millis(200);
/// Of a long output the beginning and the end are kept.
const OUTPUT_START: usize = 4_000;
const OUTPUT_END: usize = 12_000;
/// Most that is held of a running command.
const MAX_HELD: usize = 4 * 1024 * 1024;
const MAX_LISTED: i64 = 200;
const HALTED: &str = "agent.halted";
const ASK: &str = "agent.ask";

/// When the owner is asked before a change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AskWhen {
    /// Also before a file of the owner is written.
    Always,
    /// Before commands, and files that belong to the system or start something.
    Usual,
    Never,
}

impl AskWhen {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "always" => Some(Self::Always),
            "usual" | "" => Some(Self::Usual),
            "never" => Some(Self::Never),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::Usual => "usual",
            Self::Never => "never",
        }
    }
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Action {
    pub id: i64,
    pub chat: Option<i64>,
    /// Where in the text of the answer it stands, in bytes.
    pub place: usize,
    /// `look`, `run`, `write_file`, `give_file`, or one of `desk::NAMES`.
    pub tool: String,
    pub input: Value,
    pub admin: bool,
    /// `waiting`, `allowed`, `running`, `done`, `failed`, `denied`, `stopped`.
    pub state: String,
    /// The device whose owner decided; empty if nobody was asked.
    pub who: String,
    pub at: i64,
    /// `yes`, `done`, or empty if there is nothing to undo.
    pub undo: String,
    /// When it is taken back by itself, unless the owner confirms it.
    pub returns_at: Option<i64>,
    /// Each change in this chat is asked for: it has text of strangers.
    pub outside: bool,
    /// Commands of this chat had the network. Until the owner allows everything
    /// again, "never ask" and an earlier "allow everything" do not count here.
    pub fetched: bool,
    /// The end of what it printed; all that was kept is asked for separately.
    pub output: String,
}

/// What came of an action.
#[derive(Debug, Default)]
pub struct Done {
    pub ok: bool,
    pub output: String,
    /// The server ends before the owner decided. The action goes on waiting.
    pub left: bool,
    undo: bool,
    returns_in: Option<i64>,
}

impl Done {
    pub fn good(output: impl Into<String>) -> Self {
        Self {
            ok: true,
            output: output.into(),
            ..Self::default()
        }
    }

    pub fn failed(why: impl Into<String>) -> Self {
        Self {
            output: why.into(),
            ..Self::default()
        }
    }
}

pub struct New<'a> {
    pub chat: i64,
    pub message: i64,
    pub place: usize,
    pub tool: &'a str,
    pub input: &'a Value,
    pub admin: bool,
}

const COLUMNS: &str = "id, chat_id, place, tool, input, admin, state, who, at, undo, returns_at, \
                       COALESCE((SELECT outside = 1 FROM chats WHERE chats.id = chat_id), 0), \
                       COALESCE((SELECT outside = 2 AND trusted <> 2 FROM chats \
                                 WHERE chats.id = chat_id), 0)";

/// What the owner decided about a whole chat, and what came into it.
#[derive(Default)]
struct Trust {
    /// Everything in it may pass.
    all: bool,
    /// It has text of strangers, whatever the owner decided.
    outside: bool,
    /// It can have text from the network that the owner does not know of yet.
    fetched: bool,
}

impl ServerStore {
    fn actions(&self, filter: &str, value: i64, output: &str) -> Result<Vec<Action>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS}, {output} FROM actions WHERE {filter}"
        ))?;
        let rows = stmt.query_map([value], |r| {
            Ok(Action {
                id: r.get(0)?,
                chat: r.get(1)?,
                place: r.get::<_, i64>(2)? as usize,
                tool: r.get(3)?,
                input: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
                admin: r.get(5)?,
                state: r.get(6)?,
                who: r.get(7)?,
                at: r.get(8)?,
                undo: r.get(9)?,
                returns_at: r.get(10)?,
                outside: r.get(11)?,
                fetched: r.get(12)?,
                output: r.get(13)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn actions_of(&self, message: i64) -> Result<Vec<Action>> {
        self.actions(
            "message_id = ?1 ORDER BY id",
            message,
            "substr(output, -400)",
        )
    }

    /// Newest first, without what they printed.
    pub fn last_actions(&self) -> Result<Vec<Action>> {
        self.actions("1 ORDER BY id DESC LIMIT ?1", MAX_LISTED, "''")
    }

    pub fn action(&self, id: i64) -> Result<Option<Action>> {
        Ok(self.actions("id = ?1", id, "output")?.pop())
    }

    fn unit_of(&self, id: i64) -> Result<Option<String>> {
        let sql = "SELECT unit FROM actions WHERE id = ?1";
        Ok(self.conn().query_row(sql, [id], |r| r.get(0)).optional()?)
    }

    fn state_of(&self, id: i64) -> Result<String> {
        let sql = "SELECT state FROM actions WHERE id = ?1";
        Ok(self.conn().query_row(sql, [id], |r| r.get(0))?)
    }

    /// From one state to the next; false if it was not in the first any more.
    fn step(&self, id: i64, from: &str, to: &str, who: &str) -> Result<bool> {
        let sql = "UPDATE actions SET state = ?3, who = CASE ?4 WHEN '' THEN who ELSE ?4 END
                   WHERE id = ?1 AND state = ?2";
        Ok(self.conn().execute(sql, params![id, from, to, who])? == 1)
    }

    /// The owner's answer. `all` also lets everything else in this chat pass.
    pub fn decide(&self, id: i64, allow: bool, all: bool, who: &str) -> Result<bool> {
        let to = if allow { "allowed" } else { "denied" };
        let decided = self.step(id, "waiting", to, who)?;
        if decided && allow && all {
            self.conn().execute(
                "UPDATE chats SET trusted = CASE outside WHEN 2 THEN 2 ELSE 1 END
                 WHERE id = (SELECT chat_id FROM actions WHERE id = ?1)",
                [id],
            )?;
        }
        Ok(decided)
    }

    /// `trusted` is 2 when the owner knew that commands had the network, and
    /// `outside` is 2 when only commands could bring something.
    fn trust(&self, chat: i64) -> Result<Trust> {
        let sql = "SELECT trusted, outside FROM chats WHERE id = ?1";
        let trusted = self
            .conn()
            .query_row(sql, [chat], |r| {
                let (trusted, outside): (i64, i64) = (r.get(0)?, r.get(1)?);
                Ok(Trust {
                    all: trusted != 0,
                    outside: outside == 1,
                    fetched: outside == 2 && trusted != 2,
                })
            })
            .optional()?;
        Ok(trusted.unwrap_or_default())
    }

    pub fn ask_when(&self) -> Result<AskWhen> {
        Ok(AskWhen::parse(&self.setting(ASK)?).unwrap_or(AskWhen::Always))
    }

    pub fn set_ask_when(&self, when: AskWhen) -> Result<()> {
        self.set_setting(ASK, when.name())
    }

    pub fn is_halted(&self) -> Result<bool> {
        Ok(!self.setting(HALTED)?.is_empty())
    }
}

/// The means to act.
pub struct Acts {
    pub(crate) store: Arc<ServerStore>,
    pub(crate) files: Arc<Files>,
    kept: Kept,
    pub home: PathBuf,
    /// Socket of the helper for administrator rights.
    helper: PathBuf,
    /// What no command of the agent sees.
    pub(crate) hidden: Vec<String>,
    /// Whether commands can be shut in on this system.
    shut_in: OnceLock<std::result::Result<(), String>>,
    /// The shared projects; they use the actions, too.
    pub(crate) landing: OnceLock<Weak<Landing>>,
    /// The connected programs.
    pub(crate) running: tools::Running,
    pub health: Health,
    /// The server ends: what waits for the owner is left as it is.
    ending: AtomicBool,
}

impl Acts {
    /// `dir` is the folder of the server.
    pub fn new(
        store: Arc<ServerStore>,
        files: Arc<Files>,
        dir: &Path,
        home: PathBuf,
        helper: PathBuf,
    ) -> Self {
        let user = rustix::process::geteuid().as_raw();
        let mut hidden: Vec<String> = files
            .secret()
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        // Through the bus of the user a command could start another one that
        // is not shut in.
        hidden.push(format!("/run/user/{user}"));
        hidden.push(helper.display().to_string());
        Self {
            store,
            files,
            kept: Kept::new(&dir.join("kept")),
            home,
            helper,
            hidden,
            shut_in: OnceLock::new(),
            landing: OnceLock::new(),
            running: tools::Running::default(),
            health: Health::new(dir),
            ending: AtomicBool::new(false),
        }
    }

    pub(crate) fn set_landing(&self, landing: &Arc<Landing>) {
        let _ = self.landing.set(Arc::downgrade(landing));
    }

    pub(crate) fn end(&self) {
        self.ending.store(true, Ordering::Relaxed);
    }

    /// Whether the helper answers, and what waits there for a confirmation.
    pub fn admin(&self) -> Option<Value> {
        ask(&self.helper, &json!({ "do": "hello" }), |_| {}).ok()
    }

    /// Try once whether a command really is shut in. On some systems the user
    /// may not do that; then nothing is run rather than run in the open.
    pub fn shut_in(&self) -> std::result::Result<(), String> {
        let try_it = || -> Result<()> {
            let probe = tempfile::NamedTempFile::new_in(&self.home)?;
            std::fs::write(probe.path(), "seen")?;
            let path = probe.path().display().to_string();
            let hidden = [path.clone()];
            let order = Order {
                id: &new_id()?,
                script: &format!(
                    "for way in '' /proc/{0}/root; do \
                     [ \"$(cat \"$way{path}\" 2>/dev/null)\" = seen ] && echo open; \
                     (echo x > \"$way{path}.new\") 2>/dev/null && echo open; done; \
                     ls '{1}' >/dev/null || echo blind; echo end",
                    std::process::id(),
                    self.home.display(),
                ),
                seconds: 20,
                folder: &self.home,
                hidden: &hidden,
            };
            let out = run::as_user(&order, Reach::Look).output()?;
            let _ = std::fs::remove_file(format!("{path}.new"));
            let said = String::from_utf8_lossy(&out.stdout).into_owned();
            if said.trim() != "end" {
                let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
                bail!("{}", if why.is_empty() { said } else { why });
            }
            Ok(())
        };
        self.shut_in
            .get_or_init(|| try_it().map_err(|e| format!("{e:#}")))
            .clone()
    }

    /// Without keys of providers and private keys, whatever a command printed.
    pub fn without_secrets(&self, text: &str) -> String {
        let text = match Keys::own().map(|keys| keys.cross_out(text)) {
            Some(Ok(text)) => text,
            Some(Err(_)) => return "(not shown: the keys could not be checked)".into(),
            None => text.to_string(),
        };
        let mut clean = String::new();
        let mut inside = false;
        for line in text.split_inclusive('\n') {
            if line.contains("-----BEGIN") && line.contains("PRIVATE KEY") {
                inside = true;
                clean.push_str("(a private key, not shown)\n");
            }
            if !inside {
                clean.push_str(line);
            }
            if line.contains("-----END") {
                inside = false;
            }
        }
        clean
    }

    /// Whether the owner has to be asked.
    fn needs_approval(&self, new: &New) -> Result<bool> {
        // A feed, a job or a mail of the agent is only a proposal.
        if matches!(
            new.tool,
            "look"
                | "give_file"
                | "news"
                | "calendar"
                | "plan_job"
                | "add_feed"
                | "mail"
                | "write_mail"
                | skills::NAME
                | health::NAME
                | machine::NAME
        ) {
            return Ok(false);
        }
        let Trust {
            all,
            outside,
            fetched,
        } = self.store.trust(new.chat)?;
        let passes = all && !fetched;
        if new.tool == tools::NAME {
            // The owner decided about each tool, and that also counts after
            // the text of strangers that every connection brings.
            return Ok(match self.store.use_of(new.input)? {
                None => false,
                Some(Use::Free) => self.store.ask_when()? == AskWhen::Always,
                Some(_) => outside || !passes,
            });
        }
        // A file in its copy of a shared project reaches others only through the
        // check and the acceptance there.
        if outside && new.tool == "write_file" && self.store.ask_when()? != AskWhen::Always {
            let path = new.input["path"].as_str().unwrap_or_default();
            return Ok(new.admin || !bench::is_in_copy(&self.home, Path::new(path)));
        }
        if outside || passes {
            return Ok(outside);
        }
        Ok(match self.store.ask_when()? {
            // The habit of most owners is enough for what a command fetched.
            AskWhen::Never if fetched => self.asks_usually(new)?,
            AskWhen::Never => false,
            AskWhen::Always => true,
            AskWhen::Usual => self.asks_usually(new)?,
        })
    }

    fn asks_usually(&self, new: &New) -> Result<bool> {
        if new.tool == "plan_event" {
            return match new.input["id"].as_i64() {
                Some(id) => Ok(!self.store.is_of_agent(id)?),
                None => Ok(false),
            };
        }
        let path = Path::new(new.input["path"].as_str().unwrap_or_default());
        Ok(new.tool != "write_file" || new.admin || self.starts_something(path))
    }

    /// Files that take effect by themselves: programs, and the hidden files of
    /// the home folder, which shells and the desktop read.
    fn starts_something(&self, path: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        // A new file: what counts is where its folder really is.
        let real = path.ancestors().find_map(|there| {
            let rest = path.strip_prefix(there).ok()?;
            Some(there.canonicalize().ok()?.join(rest))
        });
        let real = real.unwrap_or_default();
        let home = self.home.canonicalize().unwrap_or(self.home.clone());
        let is_dotted = |p: &Path| {
            p.components()
                .any(|c| c.as_os_str().as_encoded_bytes().starts_with(b"."))
        };
        let program = std::fs::metadata(&real).is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
        program || real.strip_prefix(&home).map_or(true, is_dotted)
    }

    /// Enter an action, wait for the owner if needed, and do it. `news` gets
    /// what a command prints and says whether to go on.
    pub fn act(&self, new: &New, news: &dyn Fn(&str, bool) -> bool) -> Result<(i64, Done)> {
        let waits = self.needs_approval(new)?;
        let unit = new_id()?;
        let id = {
            let conn = self.store.conn();
            conn.execute(
                "INSERT INTO actions(chat_id, message_id, place, tool, input, admin, state, at,
                                     unit) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    new.chat,
                    new.message,
                    new.place as i64,
                    new.tool,
                    new.input.to_string(),
                    new.admin,
                    if waits { "waiting" } else { "allowed" },
                    now_ms(),
                    unit
                ],
            )?;
            conn.last_insert_rowid()
        };
        if waits {
            self.store
                .notice("approval", &self.store.title_of(new.chat)?, Some(new.chat))?;
        }
        Ok((id, self.follow_through(id, &unit, new, waits, news)?))
    }

    /// Go on with an action that waited for the owner when the server ended.
    /// Done is what was stored then, not what a model says now.
    pub fn take_up(&self, id: i64, news: &dyn Fn(&str, bool) -> bool) -> Result<Done> {
        let action = self.store.action(id)?.context("the action is gone")?;
        let unit = self.store.unit_of(id)?.context("the action is gone")?;
        let new = New {
            chat: action.chat.context("the chat is gone")?,
            message: 0, // Only for the record, where it is already.
            place: action.place,
            tool: &action.tool,
            input: &action.input,
            admin: action.admin,
        };
        self.follow_through(id, &unit, &new, true, news)
    }

    fn follow_through(
        &self,
        id: i64,
        unit: &str,
        new: &New,
        waits: bool,
        news: &dyn Fn(&str, bool) -> bool,
    ) -> Result<Done> {
        let is_left = || waits && self.ending.load(Ordering::Relaxed);
        while self.store.state_of(id)? == "waiting" {
            if is_left() {
                break;
            }
            if !news("", true) {
                self.store.step(id, "waiting", "stopped", "")?;
                break;
            }
            std::thread::sleep(TICK);
        }
        // Also one that was allowed a moment ago; it is asked for again.
        if is_left() {
            return Ok(Done {
                left: true,
                ..Done::default()
            });
        }
        if waits {
            self.store.see_approvals(new.chat)?;
        }
        // Only an allowed one starts, and only once.
        if !self.store.step(id, "allowed", "running", "")? {
            let why = match self.store.state_of(id)?.as_str() {
                "denied" => "The owner did not allow this. Do not try to reach it another way.",
                _ => "Stopped by the owner.",
            };
            return Ok(Done::failed(why));
        }
        let mut done = if self.store.is_halted()? {
            Done::failed("Stopped by the owner.")
        } else {
            self.carry_out(new, unit, &|part| news(part, false))
                .unwrap_or_else(|e| Done::failed(format!("{e:#}")))
        };
        // Before the model gets it. An administrator's command always has the
        // network; there the word of the model counts, which nothing has misled
        // until then.
        if new.tool == "run" && new.input["network"] != false {
            self.store.mark_fetched(new.chat)?;
        }
        done.output = shorten(&self.without_secrets(&done.output));
        // systemd calls a command that it was told to end a success.
        let stopped = !news("", false) || self.store.is_halted()?;
        let state = match done.ok {
            _ if stopped => "stopped",
            true => "done",
            false => "failed",
        };
        self.store.conn().execute(
            "UPDATE actions SET state = ?2, output = ?3, undo = ?4, returns_at = ?5 WHERE id = ?1",
            params![
                id,
                state,
                done.output,
                if done.undo { "yes" } else { "" },
                done.returns_in.map(|s| now_ms() + s * 1000)
            ],
        )?;
        Ok(done)
    }

    fn carry_out(&self, new: &New, unit: &str, news: &dyn Fn(&str) -> bool) -> Result<Done> {
        let text = |name: &str| new.input[name].as_str().unwrap_or_default();
        match new.tool {
            "look" | "run" => {
                let minutes = new.input["minutes"].as_u64().unwrap_or(5).clamp(1, 360);
                let reach = match new.tool {
                    "look" => Reach::Look,
                    _ if new.input["network"] == false => Reach::Offline,
                    _ => Reach::All,
                };
                self.command(reach, text("command"), minutes * 60, new.admin, unit, news)
            }
            "write_file" => self.write(new, unit),
            "give_file" => {
                let path = self
                    .files
                    .real(Path::new(text("path")))
                    .map_err(|e| anyhow::anyhow!("this file cannot be given: {}", e.code()))?;
                std::fs::File::open(&path)?;
                Ok(Done {
                    ok: true,
                    output: "The owner has a button to download it now.".into(),
                    ..Done::default()
                })
            }
            bench::NAME => {
                let landing = self.landing.get().and_then(Weak::upgrade);
                let landing = landing.context("there are no shared projects")?;
                Ok(Done {
                    ok: true,
                    output: landing.at_bench(new.chat, new.input)?,
                    ..Done::default()
                })
            }
            skills::NAME => Ok(Done::good(self.store.at_skill(new.input)?)),
            health::NAME => Ok(Done::good(self.at_health(new.chat, new.input)?)),
            machine::NAME => {
                let found = machine::for_agent(new.input);
                Ok(Done::good(self.without_secrets(&found)))
            }
            tools::NAME => self.at_connection(new.chat, new.input, news),
            tool if mail::NAMES.contains(&tool) => Ok(Done {
                ok: true,
                output: self.store.at_mail(new.chat, tool, new.input)?,
                ..Done::default()
            }),
            tool => Ok(Done {
                ok: true,
                output: self.store.at_desk(new.chat, tool, new.input)?,
                ..Done::default()
            }),
        }
    }

    fn command(
        &self,
        reach: Reach,
        script: &str,
        seconds: u64,
        admin: bool,
        unit: &str,
        news: &dyn Fn(&str) -> bool,
    ) -> Result<Done> {
        if script.trim().is_empty() {
            bail!("the command is empty");
        }
        let look = reach == Reach::Look;
        // With the helper a look reaches every file of the computer.
        if admin || (look && self.admin().is_some()) {
            let request = json!({
                "do": if look { "look" } else { "run" }, "id": unit, "command": script, "seconds": seconds,
                "folder": self.home, "hidden": self.hidden,
            });
            let stop = json!({ "do": "stop", "id": unit });
            let (helper, other) = (self.helper.clone(), self.helper.clone());
            let (output, answer) = heard(
                move |tell| {
                    ask(&helper, &request, |out| {
                        let _ = tell.send(out.to_string());
                    })
                },
                || drop(ask(&other, &stop, |_| {})),
                news,
            )?;
            let answer = answer?;
            return Ok(done_by_helper(output, &answer));
        }
        if let Err(why) = self.shut_in() {
            bail!(
                "this system does not let the server shut a command in ({why}). With \
                 administrator rights it can: the owner sets them up under \"Server\"."
            );
        }
        let order = Order {
            id: unit,
            script,
            seconds,
            folder: &self.home,
            hidden: &self.hidden,
        };
        let (output, code) = follow(run::as_user(&order, reach), unit, news)?;
        Ok(ended(output, code))
    }

    fn write(&self, new: &New, unit: &str) -> Result<Done> {
        let text = |name: &str| new.input[name].as_str();
        let path = Path::new(text("path").unwrap_or_default());
        // Checked again here: the way there may have changed since the owner
        // was asked.
        if !new.admin && !self.may_write(path) {
            bail!("the user of the server may not write there");
        }
        let content = match (text("content"), text("old"), text("new")) {
            (Some(content), None, None) => content.to_string(),
            (None, Some(old), Some(with)) => {
                let now = self.read(path, new.admin)?;
                match now.matches(old).count() {
                    1 if !old.is_empty() => now.replacen(old, with, 1),
                    0 => bail!("`old` is not in the file; look at it again"),
                    n => bail!("`old` is {n} times in the file; give more of the text around it"),
                }
            }
            _ => bail!("give either `content`, or `old` and `new`"),
        };
        if new.admin {
            let request = json!({ "do": "write", "id": unit, "path": path, "content": content });
            let answer = ask(&self.helper, &request, |_| {})?;
            return Ok(done_by_helper("Written.".into(), &answer));
        }
        let path = self.kept.write_file(unit, path, &content)?;
        Ok(Done {
            ok: true,
            output: format!("Written: {}", path.display()),
            undo: true,
            ..Done::default()
        })
    }

    fn read(&self, path: &Path, admin: bool) -> Result<String> {
        if !admin {
            return Ok(std::fs::read_to_string(path)?);
        }
        let shown = path.to_str().context("the path is no text")?;
        let request = json!({
            "do": "look", "id": new_id()?, "seconds": 20, "hidden": self.hidden,
            "command": format!("exec 2>/dev/null; cat -- '{}'", shown.replace('\'', "'\\''")),
        });
        let mut content = String::new();
        let answer = ask(&self.helper, &request, |out| content.push_str(out))?;
        if answer["end"] != 0 {
            bail!("the file cannot be read");
        }
        Ok(content)
    }

    /// Whether the server itself can write this file, or a new one there.
    pub fn may_write(&self, path: &Path) -> bool {
        use rustix::fs::{Access, access};
        let there = path.ancestors().find(|p| p.exists());
        let Some(real) = there.and_then(|p| p.canonicalize().ok()) else {
            return false;
        };
        let up = path
            .components()
            .any(|c| c == std::path::Component::ParentDir);
        path.is_absolute()
            && !up
            && self.files.real(&real).is_ok()
            // Replacing a file needs its folder.
            && access(&real, Access::WRITE_OK).is_ok()
            && (real.is_dir()
                || real
                    .parent()
                    .is_some_and(|p| access(p, Access::WRITE_OK).is_ok()))
    }

    /// Whether this place holds secrets of the server or is no place for files.
    pub fn is_closed(&self, path: &Path) -> bool {
        let there = path.ancestors().find_map(|p| p.canonicalize().ok());
        !there.is_some_and(|p| self.files.real(&p).is_ok())
    }

    /// The inner error says why it is not undone, with the files it is about.
    pub fn undo(&self, id: i64) -> Result<std::result::Result<(), Value>> {
        let (Some(action), Some(unit)) = (self.store.action(id)?, self.store.unit_of(id)?) else {
            return Ok(Err(json!({ "error": "not_found" })));
        };
        if action.undo != "yes" {
            return Ok(Err(json!({ "error": "not_found" })));
        }
        let answer = if action.admin {
            ask(&self.helper, &json!({ "do": "undo", "id": unit }), |_| {})?
        } else {
            match self.kept.undo(&unit, false)? {
                Ok(_) => json!({ "end": 0 }),
                Err(No::Unknown) => json!({ "why": "unknown" }),
                Err(No::Already) => json!({ "why": "already" }),
                Err(No::Changed(paths)) => json!({ "why": "changed", "changed": paths }),
                Err(No::NotKept(paths)) => json!({ "why": "not_kept", "changed": paths }),
            }
        };
        if answer["end"] == 0 || answer["why"] == "already" {
            self.store.conn().execute(
                "UPDATE actions SET undo = 'done', returns_at = NULL WHERE id = ?1",
                [id],
            )?;
            return Ok(Ok(()));
        }
        let why = answer["why"].as_str().or(answer["error"].as_str());
        Ok(Err(json!({
            "error": format!("undo_{}", why.unwrap_or("failed")),
            "files": answer["changed"],
        })))
    }

    /// Keep a change that would go back by itself. False if it already did.
    pub fn keep(&self, id: i64) -> Result<bool> {
        let Some(unit) = self.store.unit_of(id)? else {
            return Ok(false);
        };
        let answer = ask(&self.helper, &json!({ "do": "keep", "id": unit }), |_| {})?;
        let kept = answer["kept"] == true;
        self.store.conn().execute(
            "UPDATE actions SET returns_at = NULL, undo = CASE ?2 WHEN 1 THEN undo ELSE 'done' END
             WHERE id = ?1 AND returns_at IS NOT NULL",
            params![id, kept],
        )?;
        Ok(kept)
    }

    /// Emergency stop: what runs ends, and nothing starts until `resume`.
    pub fn halt(&self) -> Result<()> {
        self.store.set_setting(HALTED, "yes")?;
        // By their names: another server of this user has commands, too.
        let running: Vec<String> = {
            let conn = self.store.conn();
            let mut found = conn.prepare("SELECT unit FROM actions WHERE state = 'running'")?;
            let units = found.query_map([], |row| row.get(0))?;
            units.collect::<rusqlite::Result<_>>()?
        };
        for unit in running {
            stop_units(&run::unit(&unit));
        }
        self.close_connections()?;
        let _ = ask(&self.helper, &json!({ "do": "halt" }), |_| {});
        Ok(())
    }

    pub fn resume(&self) -> Result<()> {
        self.store.set_setting(HALTED, "")
    }
}

/// Names a unit and the folder of what it replaced.
pub(crate) fn new_id() -> Result<String> {
    Ok(secret()?[..20].to_string())
}

pub(crate) fn stop_units(name: &str) {
    let mut command = as_owner("systemctl");
    command
        .args(["--user", "stop", name])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _ = command.status();
}

/// Run a command of `run` to its end, or until `news` says no. Gives what it
/// printed and the code it ended with.
pub(crate) fn follow(
    mut command: Command,
    unit: &str,
    news: &dyn Fn(&str) -> bool,
) -> Result<(String, i64)> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("this system has no systemd-run")?;
    let mut out = child.stdout.take().context("no output")?;
    let name = run::unit(unit);
    let (output, code) = heard(
        move |tell| {
            let (mut data, mut rest) = (vec![0; 16 * 1024], Vec::new());
            while let Ok(n @ 1..) = out.read(&mut data) {
                rest.extend_from_slice(&data[..n]);
                // A letter can be cut between two pieces.
                let end = match std::str::from_utf8(&rest) {
                    Err(e) if e.error_len().is_none() => e.valid_up_to(),
                    _ => rest.len(),
                };
                let piece: Vec<u8> = rest.drain(..end).collect();
                let _ = tell.send(String::from_utf8_lossy(&piece).into_owned());
            }
            child.wait().map(|s| s.code().unwrap_or(-1))
        },
        || stop_units(&name),
        news,
    )?;
    Ok((output, code?.into()))
}

/// Do `work` beside this thread and pass on what it tells. When `news` says no,
/// `stop` is called once, and the end is awaited.
fn heard<T: Send + 'static>(
    work: impl FnOnce(mpsc::Sender<String>) -> T + Send + 'static,
    stop: impl Fn(),
    news: &dyn Fn(&str) -> bool,
) -> Result<(String, T)> {
    let (tell, told) = mpsc::channel();
    let worker = std::thread::spawn(move || work(tell));
    let (mut output, mut stopped) = (String::new(), false);
    loop {
        let part = match told.recv_timeout(TICK) {
            Ok(part) => part,
            Err(mpsc::RecvTimeoutError::Timeout) => String::new(),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        output.push_str(&part);
        if output.len() > MAX_HELD {
            output = shorten(&output);
        }
        if !news(&output) && !stopped {
            stopped = true;
            stop();
        }
    }
    let end = worker
        .join()
        .map_err(|_| anyhow::anyhow!("the command could not be followed"))?;
    Ok((output, end))
}

fn ended(mut output: String, code: i64) -> Done {
    if code != 0 {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&format!("(ended with code {code})"));
    }
    Done {
        ok: code == 0,
        output,
        ..Done::default()
    }
}

fn done_by_helper(output: String, answer: &Value) -> Done {
    if let Some(why) = answer["error"].as_str() {
        return Done::failed(why);
    }
    let mut done = ended(output, answer["end"].as_i64().unwrap_or(-1));
    done.undo = answer["undo"] == true;
    done.returns_in = answer["returnsIn"].as_i64();
    let changed = answer["changed"].as_array().map_or(0, Vec::len);
    if changed > 0 {
        done.output
            .push_str(&format!("\n(changed in /etc: {changed}; can be undone)"));
    }
    if done.returns_in.is_some() {
        done.output.push_str(
            "\n(This touches how the server is reached. It is taken back by itself in five \
             minutes unless the owner confirms it on the page.)",
        );
    }
    done
}

/// Beginning and end of a long text.
pub(crate) fn shorten(text: &str) -> String {
    if text.len() <= OUTPUT_START + OUTPUT_END {
        return text.to_string();
    }
    let start = text.floor_char_boundary(OUTPUT_START);
    let end = text.ceil_char_boundary(text.len() - OUTPUT_END);
    format!(
        "{}\n(… {} bytes left out …)\n{}",
        &text[..start],
        end - start,
        &text[end..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_output_keeps_both_ends() {
        let text = format!("start{}end", "ğ".repeat(20_000));
        let short = shorten(&text);
        assert!(short.starts_with("start") && short.ends_with("end"));
        assert!(short.len() < 17_000);
        assert_eq!(shorten("short"), "short");
    }
}

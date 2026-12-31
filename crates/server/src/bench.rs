//! The agent of the server at the shared projects.
//!
//! It has a copy of each project in the home folder of the owner and changes
//! files there with its usual tools. Git in that folder is only run shut in:
//! settings in a copy can name programs that git starts, and both the agent
//! and code of other people write there.

use std::fs;
use std::io::Cursor;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use cortex_link::shared::{secrets_in, tell_change, tell_state, told_overlaps};
use cortex_privd::run::{Order, Shelter};
use rusqlite::OptionalExtension;
use serde_json::{Value, json};

use crate::acts::new_id;
use crate::landing::{Landing, New};
use crate::people::{AGENT, Caller};
use crate::projects::{Project, Role, title_of};

pub const NAME: &str = "project";
/// In the home folder of the owner.
const COPIES: &str = "Cortex/projects";
const SECONDS: u64 = 120;
/// As long as the agent waits for what comes of its change.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
const THERE: &str = "refs/remotes/cortex/main";

pub fn tool() -> (&'static str, &'static str, Value, Value) {
    let steps = [
        "state", "update", "send", "add", "take", "done", "open", "drop", "propose", "say",
    ];
    (
        NAME,
        "A project that the owner develops here with other people. Begin with `state`; `take` a \
         work; `update` gives the folder of your copy with the newest files; change files there; \
         `send` gives all changes in it to the project, where they are checked. A person accepts \
         changes and decisions, not you.",
        json!({
            "name": { "type": "string" },
            "do": { "type": "string", "enum": steps },
            "id": { "type": "integer", "description":
                "Number of the work; with `send` the one that this finishes" },
            "text": { "type": "string", "description":
                "`send`: what the change does, in one line. `add`: title. `propose`: the decision, \
                 and its reason from the second line on. `say`: what others should know" },
            "paths": { "type": "array", "items": { "type": "string" }, "description":
                "`add`, `take`: files or folders that the work is about" },
        }),
        json!(["name", "do"]),
    )
}

/// A folder and nothing that leads to another place.
fn is_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// Whether a file is one of a copy, and not of the settings of git there. A
/// project can contain links, which may lead to another place.
pub(crate) fn is_in_copy(home: &Path, path: &Path) -> bool {
    let Ok(copies) = home.join(COPIES).canonicalize() else {
        return false;
    };
    let there = path.ancestors().find(|p| fs::symlink_metadata(p).is_ok());
    let real = there.and_then(|p| p.canonicalize().ok());
    let plain = path.components().all(|c| match c {
        Component::Normal(name) => !name.eq_ignore_ascii_case(".git"),
        Component::RootDir => true,
        _ => false,
    });
    // Below the folder of one project.
    plain
        && real.is_some_and(|r| {
            r.strip_prefix(copies)
                .is_ok_and(|r| r.iter().next().is_some())
        })
}

impl Landing {
    /// The device that ordered this chat counts as the sender, so it cannot
    /// accept what it ordered.
    fn agent_as_caller(&self, chat: i64) -> Result<Caller> {
        let sql = "SELECT task_of FROM chats WHERE id = ?1";
        let device: Option<Option<i64>> = self
            .store
            .conn()
            .query_row(sql, [chat], |r| r.get(0))
            .optional()?;
        Ok(Caller {
            device: device.flatten().unwrap_or(0),
            person: None,
            name: AGENT.into(),
        })
    }

    pub fn at_bench(self: &Arc<Self>, chat: i64, input: &Value) -> Result<String> {
        let name = input["name"].as_str().unwrap_or_default().trim();
        let all = self.store.projects()?;
        let Some(project) = all.iter().find(|p| p.name == name) else {
            let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
            bail!(
                "no shared project has this name; there is: {}",
                names.join(", ")
            );
        };
        // From now on the chat has texts and code of other people.
        self.store.mark_outside(chat)?;
        let caller = self.agent_as_caller(chat)?;
        let id = input["id"].as_i64();
        let text = input["text"].as_str().unwrap_or_default().trim();
        let work = || id.context("give the number of the work as `id`");
        let mut input = input.clone();
        match input["do"].as_str().unwrap_or_default() {
            "state" => Ok(tell_state(&self.tell(project, Role::Owner, &caller)?)),
            "update" => self.update_copy(project),
            "send" => self.send_copy(project, &caller, text, id),
            "add" => {
                input["title"] = json!(text);
                match self.store.add_work(project.id, &input)? {
                    Some(id) => Ok(format!("work {id}: added")),
                    None => bail!("give its title as `text`"),
                }
            }
            step @ ("take" | "done" | "open" | "drop") => {
                let state = match step {
                    "take" => "doing",
                    "drop" => "dropped",
                    step => step,
                };
                let mut wanted = json!({ "state": state });
                if input["paths"].is_array() {
                    wanted["paths"] = input["paths"].clone();
                }
                if !text.is_empty() {
                    wanted["note"] = json!(text);
                }
                match self
                    .store
                    .change_work(project.id, work()?, &caller, &wanted)?
                {
                    Ok(others) if step == "take" => {
                        Ok(told_overlaps(&json!({ "overlaps": others })))
                    }
                    Ok(_) => Ok("written down".into()),
                    Err("taken") => bail!("somebody else is at this; choose another work"),
                    Err(code) => bail!("not possible: {code}"),
                }
            }
            "propose" => {
                let (title, reason) = text.split_once('\n').unwrap_or((text, ""));
                let input = json!({ "title": title, "text": reason });
                if self.store.propose(project.id, &caller, &input)?.is_none() {
                    bail!("give the decision as `text`");
                }
                let title = title_of(title).unwrap_or_default();
                self.store
                    .notice("decision_proposed", &title, Some(project.id))?;
                Ok("proposed; it holds once a person accepts it".into())
            }
            "say" => match self.store.say(project.id, AGENT, "", text)? {
                true => Ok("said".into()),
                false => bail!("give what to say as `text`"),
            },
            _ => bail!("there is no such step"),
        }
    }

    /// The folder of the agent's copy, and an empty one for what goes in and out.
    fn places(&self, project: &Project) -> Result<(PathBuf, tempfile::TempDir)> {
        let home = self.acts.home.canonicalize()?;
        let name = project.name.replace(['"', '\\', ':'], "_");
        let mut folder = home;
        for part in COPIES.split('/').chain([name.as_str()]) {
            folder.push(part);
            if !folder.exists() && !folder.is_symlink() {
                fs::create_dir(&folder)?;
            }
            // It is opened for the shelter: not another folder of the owner.
            if !is_folder(&folder) {
                bail!("{} is not a folder", folder.display());
            }
        }
        let checks = self.store.work_dir().join("checks");
        fs::create_dir_all(&checks)?;
        let aside = tempfile::Builder::new()
            .prefix("work-")
            .tempdir_in(checks)?;
        Ok((folder, aside))
    }

    /// Git in the copy of the agent.
    fn git_shut_in(&self, folder: &Path, aside: &Path, script: &str) -> Result<(String, i64)> {
        let own_processes = match self.shelter() {
            Ok(own) => own,
            Err(why) => bail!("this system cannot shut git in: {why}"),
        };
        let script = format!(
            "export GIT_CONFIG_NOSYSTEM=1 GIT_EDITOR=true LC_ALL=C\n\
             export GIT_AUTHOR_NAME='{AGENT}' GIT_AUTHOR_EMAIL=agent@cortex.invalid\n\
             export GIT_COMMITTER_NAME='{AGENT}' GIT_COMMITTER_EMAIL=agent@cortex.invalid\n\
             {script}"
        );
        let order = Order {
            id: &new_id()?,
            script: &script,
            seconds: SECONDS,
            folder,
            hidden: &self.hidden(),
        };
        let shelter = Shelter {
            writes: &[folder, aside],
            reads: &[],
            home: aside,
            network: false,
            own_processes,
        };
        self.shut_in(&order, &shelter, &|_| true)
    }

    fn update_copy(&self, project: &Project) -> Result<String> {
        let repo = self.repo(project.id)?;
        let tip = repo.tip().context("the project is still empty")?;
        let (folder, aside) = self.places(project)?;
        repo.bundle(&tip, &[], &aside.path().join("news.bundle"))?;
        // A folder with something else in it is left as it is.
        let script = format!(
            "if [ ! -e .git ]; then\n\
               if [ -n \"$(ls -A)\" ]; then echo 'this folder holds something else'; exit 3; fi\n\
               git init -q && git symbolic-ref HEAD refs/heads/main\n\
             fi\n\
             name=$(git bundle list-heads \"$HOME/news.bundle\" | cut -d' ' -f2) || exit 3\n\
             git fetch -q --no-tags \"$HOME/news.bundle\" \"+$name:{THERE}\" 2>&1 || exit 3\n\
             if ! git rev-parse -q --verify HEAD >/dev/null; then\n\
               git reset -q --hard {THERE} 2>&1 || exit 3\n\
             elif ! git merge -q --no-edit {THERE} 2>&1; then\n\
               git diff --name-only --diff-filter=U; exit 4\n\
             fi"
        );
        let (said, code) = self.git_shut_in(&folder, aside.path(), &script)?;
        let folder = folder.display();
        match code {
            0 => Ok(format!("Your copy is up to date: {folder}")),
            4 => Ok(format!(
                "Your copy {folder} has changes that do not fit to the newest state yet. If files \
                 hold two versions between <<<<<<< and >>>>>>>, make one of them, then `send`:\n\
                 {said}"
            )),
            _ => bail!("the copy {folder} could not be updated: {said}"),
        }
    }

    fn send_copy(
        self: &Arc<Self>,
        project: &Project,
        caller: &Caller,
        title: &str,
        work: Option<i64>,
    ) -> Result<String> {
        let title = title_of(title).context("say as `text` what the change does")?;
        let repo = self.repo(project.id)?;
        let tip = repo.tip().context("the project is still empty")?;
        let (folder, aside) = self.places(project)?;
        fs::write(aside.path().join("title"), &title)?;
        let script = format!(
            "git rev-parse -q --verify {THERE} >/dev/null || {{ echo 'use `update` first'; exit 3; }}\n\
             git add --all 2>&1 || exit 3\n\
             left=$(git diff --cached --name-only -G '^(<<<<<<<|>>>>>>>) ')\n\
             if [ -n \"$left\" ]; then echo \"these files still hold two versions: $left\"; exit 3; fi\n\
             if ! git diff --cached --quiet || [ -e .git/MERGE_HEAD ]; then\n\
               git commit -q -F \"$HOME/title\" 2>&1 || exit 3\n\
             fi\n\
             if [ -z \"$(git rev-list -n 1 {THERE}..HEAD)\" ]; then echo 'nothing is changed'; exit 3; fi\n\
             git bundle create -q \"$HOME/change.bundle\" HEAD ^{THERE} 2>&1 || exit 3"
        );
        let (said, code) = self.git_shut_in(&folder, aside.path(), &script)?;
        if code != 0 {
            bail!("not sent: {said}");
        }
        let bundle = aside.path().join("change.bundle");
        if !fs::symlink_metadata(&bundle)?.is_file() {
            bail!("not sent: there is no bundle");
        }
        let head = match repo.take(&bundle, true)? {
            Ok(head) => head,
            Err(bad) => bail!("not sent: {}", bad.code()),
        };
        let found = secrets_in(Cursor::new(repo.log_of_new(&tip, &head)?))?;
        if !found.is_empty() {
            bail!(
                "not sent: this looks like a password or a key: {}. It has to leave the commits, \
                 too",
                found.join(", ")
            );
        }
        let new = New {
            project: project.id,
            caller,
            title: &title,
            work,
            head: &head,
            undoes: None,
            accepted_by: None,
        };
        let id = match self.store.add_change(&new)? {
            Ok(id) => id,
            Err(_) => bail!("too many changes wait already"),
        };
        repo.keep(id, &head)?;
        self.go_on();
        let since = Instant::now();
        loop {
            let all = self.store.changes(project, Role::Owner, caller, Some(id))?;
            let change = all.first().context("the change is gone")?;
            let runs = matches!(change["state"].as_str(), Some("queued" | "running"));
            if !runs || since.elapsed() > PATIENCE || self.store.is_halted()? {
                return Ok(tell_change(change));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_of_a_copy_are_written_without_asking() {
        let home = tempfile::tempdir().unwrap();
        let shop = home.path().join("Cortex/projects/Shop");
        fs::create_dir_all(shop.join("src")).unwrap();
        fs::create_dir(shop.join(".git")).unwrap();
        fs::write(home.path().join("own"), "").unwrap();
        let link = |to: &str, name: &str| std::os::unix::fs::symlink(to, shop.join(name)).unwrap();
        link("../../..", "up");
        link("../../../own", "file");
        link("../../../gone", "gone");
        let is = |name: &str| is_in_copy(home.path(), &shop.join(name));
        for good in ["a.txt", "src/a.txt", "new/deep/a.txt"] {
            assert!(is(good), "{good}");
        }
        for bad in [
            "up/own",
            "up/new",
            "file",
            "gone",
            ".git/config",
            ".GIT/hooks/x",
            "../../../own",
        ] {
            assert!(!is(bad), "{bad}");
        }
        assert!(!is_in_copy(
            home.path(),
            &home.path().join("Cortex/projects/a.txt")
        ));
        assert!(!is_in_copy(
            home.path(),
            Path::new("Cortex/projects/Shop/a.txt")
        ));
    }
}

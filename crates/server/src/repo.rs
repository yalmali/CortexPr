//! A bare git repository of a shared project.
//!
//! What arrives comes from the computers of other people. It is unpacked beside
//! the repository, checked, and only then becomes a part of it. Nothing in it is
//! ever run by git here: hooks, filters and settings of the user are off, and a
//! change is joined without a checkout.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use anyhow::{Context, Result, bail};
use cortex_privd::account::as_owner;
use serde::Serialize;

/// Of one change as it arrives.
pub const MAX_BUNDLE: u64 = 512 * 1024 * 1024;
/// Of a whole project when it is laid out.
const MAX_LAID_OUT: u64 = 4 * 1024 * 1024 * 1024;
const MAX_FILES: usize = 300_000;
const MAX_DIFF: usize = 400_000;
const MAIN: &str = "refs/heads/main";
/// The first one that joins without a checkout.
const OLDEST: (u32, u32) = (2, 38);

/// Why something that arrived was not taken.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bad {
    NotAChange,
    /// It builds on something that is not here, like a cut-off copy.
    Incomplete,
    TooLarge,
}

impl Bad {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotAChange => "not_a_change",
            Self::Incomplete => "incomplete",
            Self::TooLarge => "too_large",
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Joined {
    Tree(String),
    /// The files that both sides changed.
    Conflict(Vec<String>),
}

#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq)]
pub struct Touched {
    pub path: String,
    /// None for a file that is no text.
    pub added: Option<u64>,
    pub removed: Option<u64>,
}

pub struct Repo {
    dir: PathBuf,
}

/// Whether text names an object, and nothing that git would read otherwise.
pub fn is_object(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// None if git is there and new enough; else a code for the reason.
pub fn problem() -> Option<&'static str> {
    let Ok(out) = as_owner("git").arg("--version").output() else {
        return Some("no_git");
    };
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut numbers = text
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse::<u32>().ok());
    let version = (numbers.next()?, numbers.next()?);
    (version < OLDEST).then_some("old_git")
}

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

impl Repo {
    pub fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn create(dir: PathBuf) -> Result<Self> {
        let repo = Self { dir };
        fs::create_dir_all(&repo.dir)?;
        repo.run(&["init", "--quiet", "--bare", "--template=", "."])?;
        repo.run(&["symbolic-ref", "HEAD", MAIN])?;
        Ok(repo)
    }

    fn git(&self) -> Command {
        let mut git = as_owner("git");
        for (name, _) in std::env::vars_os() {
            if name.as_encoded_bytes().starts_with(b"GIT_") {
                git.env_remove(name);
            }
        }
        git.current_dir(&self.dir)
            .env("GIT_DIR", &self.dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("LC_ALL", "C")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "protocol.allow=never",
            ])
            .args(["-c", "core.fsync=committed", "-c", "gc.autoDetach=false"])
            .stdin(Stdio::null());
        git
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        let out = self.git().args(args).output().context("git")?;
        if !out.status.success() {
            let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
            bail!("git {}: {why}", args.first().unwrap_or(&""));
        }
        Ok(text(&out))
    }

    fn found(&self, name: &str) -> Option<String> {
        let name = format!("{name}^{{commit}}");
        self.run(&[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &name,
        ])
        .ok()
    }

    /// The newest commit of the project; None as long as it is empty.
    pub fn tip(&self) -> Option<String> {
        self.found(MAIN)
    }

    pub fn has(&self, commit: &str) -> bool {
        is_object(commit) && self.found(commit).is_some()
    }

    pub fn has_parent(&self, commit: &str) -> bool {
        self.found(&format!("{commit}^1")).is_some()
    }

    pub fn tree(&self, commit: &str) -> Result<String> {
        self.run(&["rev-parse", "--verify", &format!("{commit}^{{tree}}")])
    }

    pub fn is_part_of_main(&self, commit: &str) -> bool {
        self.run(&["merge-base", "--is-ancestor", commit, MAIN])
            .is_ok()
    }

    /// Take a bundle and give its newest commit. `strict` is for one that did
    /// not come from the owner.
    pub fn take(&self, bundle: &Path, strict: bool) -> Result<std::result::Result<String, Bad>> {
        if fs::metadata(bundle)?.len() > MAX_BUNDLE {
            return Ok(Err(Bad::TooLarge));
        }
        let mut file = BufReader::new(fs::File::open(bundle)?);
        let Some(head) = read_head(&mut file)? else {
            return Ok(Err(Bad::NotAChange));
        };
        let aside = tempfile::Builder::new()
            .prefix("arriving-")
            .tempdir_in(&self.dir)?;
        let apart = |mut git: Command| {
            git.env("GIT_OBJECT_DIRECTORY", aside.path())
                .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", self.dir.join("objects"));
            git
        };
        let mut unpack = apart(self.git());
        unpack.args(["index-pack", "--stdin", "--fix-thin"]);
        if strict {
            unpack.arg("--strict");
        }
        let mut child = unpack
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        if let Some(mut to) = child.stdin.take() {
            // It stops reading what it does not like; its end says so.
            let _ = std::io::copy(&mut file, &mut to);
        }
        if !child.wait()?.success() {
            return Ok(Err(if self.wants_more(bundle)? {
                Bad::Incomplete
            } else {
                Bad::NotAChange
            }));
        }
        let whole = apart(self.git())
            .args(["rev-list", "--objects", "--quiet", &head, "--not", "--all"])
            .stderr(Stdio::null())
            .status()?;
        if !whole.success() {
            return Ok(Err(Bad::Incomplete));
        }
        let sizes = apart(self.git())
            .args(["ls-tree", "-r", "-l", "--full-tree", &head])
            .output()?;
        if !sizes.status.success() {
            return Ok(Err(Bad::NotAChange));
        }
        if !fits(&String::from_utf8_lossy(&sizes.stdout)) {
            return Ok(Err(Bad::TooLarge));
        }
        self.keep_packs(aside.path())?;
        Ok(Ok(head))
    }

    /// Whether a bundle builds on commits that are not here.
    fn wants_more(&self, bundle: &Path) -> Result<bool> {
        let mut file = BufReader::new(fs::File::open(bundle)?);
        let mut line = Vec::new();
        while file.by_ref().take(4096).read_until(b'\n', &mut line)? > 1 {
            let needed = line.strip_prefix(b"-").and_then(|l| l.get(..40));
            if let Some(needed) = needed.and_then(|n| std::str::from_utf8(n).ok())
                && !self.has(needed)
            {
                return Ok(true);
            }
            line.clear();
        }
        Ok(false)
    }

    /// The index last: with it git begins to use a pack.
    fn keep_packs(&self, aside: &Path) -> Result<()> {
        let to = self.dir.join("objects/pack");
        fs::create_dir_all(&to)?;
        let Ok(entries) = fs::read_dir(aside.join("pack")) else {
            return Ok(());
        };
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        files.sort_by_key(|p| p.extension().is_some_and(|e| e == "idx"));
        for file in files {
            fs::File::open(&file)?.sync_all()?;
            fs::rename(&file, to.join(file.file_name().context("a pack")?))?;
        }
        fs::File::open(&to)?.sync_all()?;
        Ok(())
    }

    /// Write what `tip` has and none of `have` has. False if that is nothing.
    pub fn bundle(&self, tip: &str, have: &[String], to: &Path) -> Result<bool> {
        let have: Vec<&String> = have.iter().filter(|h| self.has(h)).collect();
        if have.iter().any(|h| *h == tip) {
            return Ok(false);
        }
        // A bundle needs a name for what is in it.
        let name = format!("refs/cx/out/{}", crate::acts::new_id()?);
        self.run(&["update-ref", &name, tip])?;
        let without: Vec<String> = have.iter().map(|h| format!("^{h}")).collect();
        let to = to.to_str().context("folder name")?;
        let mut args = vec!["bundle", "create", "--quiet", to, &name];
        args.extend(without.iter().map(String::as_str));
        let made = self.run(&args);
        self.run(&["update-ref", "-d", &name])?;
        made.map(|_| true)
    }

    /// Each commit of `head` that `tip` does not have, with its changes. Of a
    /// merge only what was done by hand.
    pub fn log_of_new(&self, tip: &str, head: &str) -> Result<String> {
        self.run(&[
            "log",
            "-p",
            "-U0",
            "--format=commit %h",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--diff-merges=remerge",
            &format!("{tip}..{head}"),
        ])
    }

    pub fn join(&self, ours: &str, theirs: &str) -> Result<Joined> {
        let out = self
            .git()
            .args(["merge-tree", "--write-tree", "--name-only", "-z"])
            .args(["--no-messages", "--allow-unrelated-histories", ours, theirs])
            .output()?;
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        let mut parts = said.split('\0').filter(|p| !p.is_empty());
        let tree = parts.next().unwrap_or_default().trim().to_string();
        match out.status.code() {
            Some(0) if is_object(&tree) => Ok(Joined::Tree(tree)),
            Some(1) => Ok(Joined::Conflict(parts.map(str::to_string).collect())),
            _ => bail!("git merge-tree: {}", String::from_utf8_lossy(&out.stderr)),
        }
    }

    /// The newest state without what `landed` brought.
    pub fn without(&self, tip: &str, landed: &str) -> Result<Joined> {
        let before = self.tree(&format!("{landed}^1"))?;
        // Joined over a common past that ends with `landed`.
        let past = self.commit(&self.tree(landed)?, &[], "", "-")?;
        let ours = self.commit(&self.tree(tip)?, &[&past], "", "-")?;
        let theirs = self.commit(&before, &[&past], "", "-")?;
        self.join(&ours, &theirs)
    }

    /// `who` is the name of a person; empty for the owner.
    pub fn commit(&self, tree: &str, parents: &[&str], who: &str, message: &str) -> Result<String> {
        let clean: String = who.chars().filter(|c| !"<>\n\r\0".contains(*c)).collect();
        let who = match clean.trim() {
            "" => "Owner",
            who => who,
        };
        let mut git = self.git();
        git.env("GIT_AUTHOR_NAME", who)
            .env("GIT_AUTHOR_EMAIL", "person@cortex.invalid")
            .env("GIT_COMMITTER_NAME", "Cortex server")
            .env("GIT_COMMITTER_EMAIL", "server@cortex.invalid")
            .args(["commit-tree", tree, "-F", "-"]);
        for parent in parents {
            git.args(["-p", parent]);
        }
        let mut child = git.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        if let Some(mut to) = child.stdin.take() {
            to.write_all(message.as_bytes())?;
        }
        let made = text(&child.wait_with_output()?);
        if !is_object(&made) {
            bail!("git made no commit");
        }
        Ok(made)
    }

    /// Move the project from `old` to `new`; false if it is not at `old`.
    pub fn move_main(&self, new: &str, old: Option<&str>) -> Result<bool> {
        let none = "0".repeat(40);
        let old = old.unwrap_or(&none);
        let moved = self.run(&["update-ref", MAIN, new, old]).is_ok();
        if !moved && self.tip().unwrap_or(none.clone()) == old {
            bail!("the project could not be moved forward");
        }
        Ok(moved)
    }

    /// Git keeps for good only what has a name.
    pub fn keep(&self, change: i64, commit: &str) -> Result<()> {
        self.run(&["update-ref", &format!("refs/cx/changes/{change}"), commit])
            .map(drop)
    }

    pub fn forget(&self, change: i64) -> Result<()> {
        self.run(&["update-ref", "-d", &format!("refs/cx/changes/{change}")])
            .map(drop)
    }

    pub fn tidy_up(&self) {
        let _ = self.run(&["gc", "--auto", "--quiet"]);
    }

    /// Write the files of a tree into an empty folder.
    pub fn lay_out(&self, tree: &str, folder: &Path) -> Result<()> {
        let index = tempfile::Builder::new()
            .prefix("index-")
            .tempdir_in(&self.dir)?;
        for args in [
            &["read-tree", tree] as &[&str],
            &["checkout-index", "--all", "--force"],
        ] {
            let out = self
                .git()
                .current_dir(folder)
                .env("GIT_WORK_TREE", folder)
                .env("GIT_INDEX_FILE", index.path().join("index"))
                .args(args)
                .output()?;
            if !out.status.success() {
                bail!("git {}: {}", args[0], String::from_utf8_lossy(&out.stderr));
            }
        }
        Ok(())
    }

    /// An empty project has the empty tree.
    fn or_empty(&self, commit: Option<&str>) -> Result<String> {
        match commit {
            Some(commit) => Ok(commit.to_string()),
            None => self.run(&["hash-object", "-t", "tree", "-w", "/dev/null"]),
        }
    }

    /// What `to` changes since it left `from`.
    pub fn touched(&self, from: Option<&str>, to: &str) -> Result<Vec<Touched>> {
        let from = self.or_empty(self.since(from, to).as_deref())?;
        let out = self.run(&[
            "diff",
            "--numstat",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            &from,
            to,
        ])?;
        let files = out.split('\0').filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let (added, removed) = (parts.next()?, parts.next()?);
            Some(Touched {
                added: added.parse().ok(),
                removed: removed.parse().ok(),
                path: parts.next()?.to_string(),
            })
        });
        Ok(files.collect())
    }

    /// Where `to` left `from`.
    fn since(&self, from: Option<&str>, to: &str) -> Option<String> {
        self.run(&["merge-base", from?, to]).ok()
    }

    /// The same as text; the second value says whether it is whole.
    pub fn diff(&self, from: Option<&str>, to: &str) -> Result<(String, bool)> {
        let from = self.or_empty(self.since(from, to).as_deref())?;
        let mut child = self
            .git()
            .args([
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                &from,
                to,
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut data = Vec::new();
        if let Some(out) = child.stdout.take() {
            out.take(MAX_DIFF as u64 + 1).read_to_end(&mut data)?;
        }
        // It ends when nobody reads any more.
        child.wait()?;
        let whole = data.len() <= MAX_DIFF;
        data.truncate(MAX_DIFF);
        Ok((String::from_utf8_lossy(&data).into_owned(), whole))
    }
}

/// The commit that a bundle brings; the file then stands at its pack.
fn read_head(file: &mut impl BufRead) -> Result<Option<String>> {
    let mut head = None;
    for number in 0..10_000 {
        let mut line = Vec::new();
        file.by_ref().take(4096).read_until(b'\n', &mut line)?;
        let line = String::from_utf8_lossy(&line).into_owned();
        let line = line.trim_end_matches('\n');
        match (number, line) {
            (0, "# v2 git bundle" | "# v3 git bundle") => continue,
            (0, _) => return Ok(None),
            (_, "") => return Ok(head),
            (_, "@object-format=sha1") => continue,
            _ if line.starts_with('-') => continue,
            _ => {}
        }
        let commit = line.split(' ').next().unwrap_or_default();
        if !is_object(commit) || head.is_some() {
            return Ok(None);
        }
        head = Some(commit.to_string());
    }
    Ok(None)
}

/// A small pack can hold files that would fill the disk.
fn fits(list: &str) -> bool {
    let (mut files, mut bytes) = (0usize, 0u64);
    for line in list.lines() {
        files += 1;
        let size = line
            .split('\t')
            .next()
            .and_then(|l| l.split(' ').next_back());
        let size: u64 = size.and_then(|s| s.parse().ok()).unwrap_or(0);
        bytes = bytes.saturating_add(size);
    }
    files <= MAX_FILES && bytes <= MAX_LAID_OUT
}

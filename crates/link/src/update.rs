//! New versions of Cortex itself: whether there is one, and putting it in place.
//!
//! The newest release of the repository on GitHub is asked for, and a person is
//! told when it is newer. Each package is compared with the checksum that
//! GitHub made of it. The question is the same for everybody and says nothing
//! about the user; nobody needs an account. Nothing is installed until a person wants it.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use cortex_core::{CortexError, Result};
use data_encoding::HEXLOWER;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::fetch;
use crate::keys::read_private;

const REPOSITORY: &str = "yalmali/CortexPr";
/// A new version of the server gets this many starts to show that it works.
const STARTS: u32 = 2;
const WEEK: u64 = 7 * 24 * 60 * 60;
const DAY: u64 = 24 * 60 * 60;
/// After a question without an answer.
const LATER: u64 = 6 * 60 * 60;
/// GitHub answers so many questions of one network in an hour to people without
/// an account. Cortex never asks for one, so it just asks again later.
const TOO_MANY: &str = "GitHub answers no more questions of this network now; try it in an hour";
const MAX_LIST: u64 = 1024 * 1024;
const MAX_PACKAGE: u64 = 512 * 1024 * 1024;
const STATE: &str = "update.json";
/// Beside the programs, in the same file system, so that they can be renamed.
const NEW: &str = ".cortex-new";
const BEFORE: &str = ".cortex-before";
/// Turns the weekly question off for everything started with it.
const NEVER: &str = "CORTEX_NO_UPDATE_CHECK";

/// Where releases are: the newest one of the repository on GitHub. Its checksums
/// come from there too, over an encrypted connection, so nobody on the way can
/// change a file. Who may make releases in the repository is trusted.
#[derive(Clone)]
pub struct Source {
    /// Describes the newest release.
    list: String,
    /// Its files lie below this address.
    files: String,
}

impl Source {
    fn github(repository: &str) -> Self {
        Self {
            list: format!("https://api.github.com/repos/{repository}/releases/latest"),
            files: format!("https://github.com/{repository}/releases/download/"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Release {
    pub version: String,
    /// Day on which it came out.
    pub date: String,
    /// What is new, for people.
    pub notes: String,
    files: Vec<Package>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Package {
    name: String,
    size: u64,
    sha256: String,
    address: String,
}

/// A new version is on trial until it has answered for a while.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Trial {
    version: String,
    /// The data as it was before.
    backup: PathBuf,
    /// How often it was started.
    starts: u32,
}

/// What a server that starts has to do about its version.
#[derive(Debug, PartialEq)]
pub enum Start {
    Usual,
    /// It is new: `proven` when it works.
    OnTrial,
    /// It did not work: put this backup back, then `fall_back`.
    Failed(PathBuf),
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    off: bool,
    /// Last question, also one without an answer.
    asked_at: u64,
    answered_at: u64,
    /// Why the last question had no good answer.
    problem: String,
    newest: Option<Release>,
    /// The user went back from this one.
    left: String,
    told_at: u64,
    trial: Option<Trial>,
    /// The version that did not work, until the owner was told.
    failed: String,
}

/// How this copy of Cortex came here, and so how a new one gets here.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// Programs in a folder that the user can write to.
    Folder(PathBuf),
    /// The same, but only an administrator can write there. A server with
    /// administrator rights can have it done.
    Apart(PathBuf),
    /// Installed with a package of Debian or Ubuntu.
    Deb,
    /// Belongs to the system in another way; its package manager updates it.
    System,
    /// Built here from the source.
    Built,
}

pub enum Installed {
    Done,
    /// The user has to finish it, as an administrator.
    Command(String),
}

/// Runs a few lines for the shell as an administrator.
pub type AsRoot = fn(&str) -> std::result::Result<(), String>;

pub struct Updates {
    as_root: Option<AsRoot>,
    source: Source,
    /// Folder of Cortex's data.
    folder: PathBuf,
    package: &'static str,
    program: PathBuf,
    current: String,
}

fn now() -> u64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.map(|t| t.as_secs()).unwrap_or_default()
}

fn numbers(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.split('.').map(|p| p.parse().ok());
    let three = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(three)
}

/// Whether the first is newer. What is not a version is never newer.
fn is_newer(one: &str, other: &str) -> bool {
    match (numbers(one), numbers(other)) {
        (Some(one), Some(other)) => one > other,
        (one, _) => one.is_some() && other.is_empty(),
    }
}

fn unavailable(text: impl Into<String>) -> CortexError {
    CortexError::Unavailable(text.into())
}

/// What GitHub says about a release. Files that it has no checksum for, or that
/// lie somewhere else, are left out.
fn read_release(data: &[u8], source: &Source) -> Result<Release> {
    #[derive(Deserialize)]
    struct Told {
        tag_name: String,
        published_at: Option<String>,
        body: Option<String>,
        assets: Vec<Asset>,
    }
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        size: u64,
        digest: Option<String>,
        browser_download_url: String,
    }
    let told: Told = serde_json::from_slice(data)
        .map_err(|_| unavailable("the newest release cannot be understood"))?;
    let version = told.tag_name.trim_start_matches('v').to_string();
    if numbers(&version).is_none() {
        return Err(unavailable(format!(
            "the newest release is called {} and not by a version such as v1.2.3",
            crate::client::plain(&told.tag_name)
        )));
    }
    let files = told.assets.into_iter().filter_map(|a| {
        let sha256 = a.digest?.strip_prefix("sha256:")?.to_lowercase();
        let near = a.browser_download_url.starts_with(&source.files);
        near.then_some(Package {
            name: a.name,
            size: a.size,
            sha256,
            address: a.browser_download_url,
        })
    });
    Ok(Release {
        version,
        date: told
            .published_at
            .unwrap_or_default()
            .chars()
            .take(10)
            .collect(),
        notes: told.body.unwrap_or_default().trim().replace('\r', ""),
        files: files.collect(),
    })
}

fn quoted(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}

fn succeeds(command: &mut Command) -> Result<String> {
    let out = command.stdin(Stdio::null()).output()?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(unavailable(why));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Swap programs: `from` goes to `to`, and what was there to `aside`.
fn swap(names: &[String], from: &Path, to: &Path, aside: &Path) -> Result<()> {
    fs::create_dir_all(aside)?;
    for (at, name) in names.iter().enumerate() {
        let was = to.join(name);
        // A running program keeps its file; only the name leads elsewhere.
        let moved = match fs::rename(&was, aside.join(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => fs::rename(from.join(name), &was),
        };
        if let Err(e) = moved {
            for name in &names[..=at] {
                let _ = fs::rename(aside.join(name), to.join(name));
            }
            return Err(e.into());
        }
    }
    File::open(to)?.sync_all()?;
    Ok(())
}

fn programs_in(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("cortex"))
        .collect();
    names.sort();
    names
}

impl Updates {
    /// `package` is the one that this program belongs to, `folder` where its
    /// data lies.
    pub fn new(package: &'static str, folder: &Path) -> Result<Self> {
        let mut program = std::env::current_exe()?;
        // It can have been replaced since it was started.
        if let Some(name) = program.to_str().and_then(|p| p.strip_suffix(" (deleted)")) {
            program = name.into();
        }
        program = program.canonicalize().unwrap_or(program);
        if let (Some(folder), Some(name)) = (program.parent(), program.file_name())
            && folder.ends_with(BEFORE)
            && let Some(above) = folder.parent()
        {
            program = above.join(name);
        }
        Ok(Self {
            as_root: None,
            source: Source::github(REPOSITORY),
            folder: folder.to_path_buf(),
            package,
            program,
            current: env!("CARGO_PKG_VERSION").into(),
        })
    }

    /// For a server that can use administrator rights.
    pub fn with_root(mut self, as_root: AsRoot) -> Self {
        self.as_root = Some(as_root);
        self
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    fn as_root(&self, script: &str) -> Result<()> {
        let run = self
            .as_root
            .ok_or_else(|| unavailable("this needs administrator rights"))?;
        run(script).map_err(unavailable)
    }

    fn state(&self) -> Result<State> {
        read_private(&self.folder.join(STATE))
    }

    fn keep(&self, state: &State) -> Result<()> {
        fs::create_dir_all(&self.folder)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.folder)?;
        file.write_all(&serde_json::to_vec(state)?)?;
        file.persist(self.folder.join(STATE)).map_err(|e| e.error)?;
        Ok(())
    }

    fn change(&self, change: impl FnOnce(&mut State)) -> Result<State> {
        // A broken file only holds what can be asked again.
        let mut state = self.state().unwrap_or_default();
        change(&mut state);
        self.keep(&state)?;
        Ok(state)
    }

    pub fn place(&self) -> Place {
        let folder = self.program.parent().unwrap_or(Path::new("/"));
        if folder.join(".cargo-lock").exists() {
            return Place::Built;
        }
        let writable = tempfile::NamedTempFile::new_in(folder).is_ok();
        if writable && !folder.starts_with("/usr/bin") {
            return Place::Folder(folder.to_path_buf());
        }
        let mut asked = Command::new("dpkg-query");
        if succeeds(asked.arg("-S").arg(&self.program)).is_ok() {
            return Place::Deb;
        }
        if self.as_root.is_some() && folder.starts_with("/usr/local") {
            return Place::Apart(folder.to_path_buf());
        }
        Place::System
    }

    /// A newer version, if one is known. Asks nobody.
    pub fn known(&self) -> Option<Release> {
        let state = self.state().ok()?;
        let newest = state.newest?;
        let wanted = is_newer(&newest.version, &self.current) && newest.version != state.left;
        wanted.then_some(newest)
    }

    pub fn set_off(&self, off: bool) -> Result<()> {
        self.change(|state| state.off = off).map(|_| ())
    }

    /// Whether the weekly question is due. Never in automatic builds, for a copy
    /// in the folder where it was built, or when the user turned it off.
    pub fn is_due(&self) -> bool {
        let quiet = [NEVER, "CI"].iter().any(|v| std::env::var_os(v).is_some());
        let mut above = self.program.ancestors();
        if quiet || above.any(|p| p.join(".rustc_info.json").exists()) {
            return false;
        }
        let state = self.state().unwrap_or_default();
        // A clock that was wrong must not end the questions for ever.
        !state.off && now().abs_diff(state.asked_at) >= WEEK
    }

    /// Ask in a program of its own, so that nobody waits for it.
    pub fn ask_beside(&self) {
        use std::os::unix::process::CommandExt;
        if !self.is_due() {
            return;
        }
        let _ = Command::new(&self.program)
            .args(["upgrade", "quietly"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .current_dir("/")
            .process_group(0)
            .spawn();
    }

    /// The user wants to know now, so also about a version that was left.
    pub fn look(&self) -> Result<Option<Release>> {
        self.change(|state| state.left = String::new())?;
        self.ask()
    }

    /// Ask whether there is a newer version. The question is the same for
    /// everybody: one GET of one file.
    pub fn ask(&self) -> Result<Option<Release>> {
        self.change(|state| state.asked_at = now())?;
        let asked = self.newest();
        self.change(|state| match &asked {
            Ok(release) => {
                state.answered_at = now();
                state.problem = String::new();
                state.newest = release.clone();
            }
            Err(why) => {
                let is_limit = matches!(why, CortexError::Unavailable(w) if w == TOO_MANY);
                state.problem = if is_limit {
                    String::new()
                } else {
                    why.to_string()
                };
                state.asked_at = now() - WEEK + LATER;
            }
        })?;
        asked?;
        Ok(self.known())
    }

    /// None while there is no release.
    fn newest(&self) -> Result<Option<Release>> {
        let mut data = Vec::new();
        match fetch::try_download(&self.source.list, MAX_LIST, &mut data)? {
            200 => read_release(&data, &self.source).map(Some),
            404 => Ok(None),
            403 | 429 => Err(unavailable(TOO_MANY)),
            status => Err(unavailable(format!("GitHub answers {status}"))),
        }
    }

    /// Fetch the package of `kind` and compare it with its checksum. The names
    /// are those that `scripts/package.sh` gives.
    fn package(&self, release: &Release, kind: &str) -> Result<PathBuf> {
        let (package, version) = (self.package, &release.version);
        let name = match (kind, std::env::consts::ARCH) {
            ("deb", "x86_64") => format!("{package}_{version}_amd64.deb"),
            ("deb", "aarch64") => format!("{package}_{version}_arm64.deb"),
            (_, arch) => format!("{package}-{version}-linux-{arch}.{kind}"),
        };
        let found = release.files.iter().find(|f| f.name == name);
        let package = found
            .filter(|f| f.size <= MAX_PACKAGE)
            .ok_or_else(|| unavailable(format!("version {version} has no file {name}")))?;
        let folder = self.folder.join("update");
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder)?;
        let path = folder.join(name);
        let mut file = Hashed {
            file: File::create(&path)?,
            hash: Sha256::new(),
            size: 0,
        };
        let fetched = fetch::download(&package.address, package.size, &mut file);
        let same =
            file.size == package.size && HEXLOWER.encode(&file.hash.finalize()) == package.sha256;
        if fetched.is_err() || !same {
            let _ = fs::remove_dir_all(&folder);
            fetched?;
            return Err(CortexError::security(
                "the package does not have the checksum that GitHub names",
            ));
        }
        file.file.sync_all()?;
        Ok(path)
    }

    /// Fetch, check and unpack the programs into `to`; each has to run here.
    /// Gives their names.
    fn programs(&self, release: &Release, to: &Path) -> Result<Vec<String>> {
        let archive = self.package(release, "tar.gz")?;
        let _ = fs::remove_dir_all(to);
        fs::create_dir_all(to)?;
        let unpacked = succeeds(
            Command::new("tar")
                .args(["--no-same-owner", "--strip-components=1", "-xzf"])
                .arg(&archive)
                .arg("-C")
                .arg(to),
        );
        let _ = fs::remove_dir_all(self.folder.join("update"));
        unpacked?;
        let names = programs_in(to);
        for name in &names {
            let said = succeeds(Command::new(to.join(name)).arg("--version"));
            let said = said.map_err(|e| {
                unavailable(format!("the new version does not run on this system: {e}"))
            })?;
            if !said.trim().ends_with(&release.version) {
                return Err(unavailable(format!(
                    "{name} is not version {}",
                    release.version
                )));
            }
        }
        if names.is_empty() {
            return Err(unavailable("there are no programs in the package"));
        }
        Ok(names)
    }

    fn wanted(&self) -> Result<Release> {
        self.known()
            .ok_or_else(|| unavailable("no newer version is known"))
    }

    /// Put the new version in place. What runs goes on with the old one. With a
    /// `backup` of its data, a server goes back by itself if the new version
    /// does not work; a package of the system has no version before.
    pub fn install(&self, backup: Option<&Path>) -> Result<Installed> {
        let folder = match self.place() {
            Place::Folder(folder) => folder,
            Place::Deb => {
                let path = self.package(&self.wanted()?, "deb")?;
                let path = quoted(&path);
                if self.as_root.is_none() {
                    return Ok(Installed::Command(format!("sudo apt install {path}")));
                }
                self.as_root(&format!(
                    "DEBIAN_FRONTEND=noninteractive apt-get install -y {path}"
                ))?;
                return Ok(Installed::Done);
            }
            Place::Apart(folder) => {
                self.install_apart(&folder, backup)?;
                return Ok(Installed::Done);
            }
            Place::System => {
                return Err(unavailable(
                    "the package manager of this system updates Cortex",
                ));
            }
            Place::Built => {
                return Err(unavailable(
                    "this copy was built here; get the new source and build it",
                ));
            }
        };
        let release = self.wanted()?;
        let new = folder.join(NEW);
        let names = self.programs(&release, &new);
        let done = names.and_then(|mut names| {
            // A folder of its own gets all; elsewhere only what is there.
            if !folder.join("README.txt").exists() {
                names.retain(|n| folder.join(n).exists());
            }
            let before = folder.join(BEFORE);
            let _ = fs::remove_dir_all(&before);
            // The programs before it: a crash in between must not leave a new
            // version without its trial.
            fs::create_dir_all(&before)?;
            fs::write(before.join("version"), &self.current)?;
            self.put_on_trial(&release, backup)?;
            swap(&names, &new, &folder, &before).inspect_err(|_| {
                let _ = fs::remove_file(before.join("version"));
            })
        });
        let _ = fs::remove_dir_all(&new);
        if done.is_err() {
            self.proven()?;
        }
        done?;
        Ok(Installed::Done)
    }

    /// The server ends with the last line and starts again as the new one.
    fn install_apart(&self, folder: &Path, backup: Option<&Path>) -> Result<()> {
        let release = self.wanted()?;
        let new = self.folder.join("update-programs");
        let done = self.programs(&release, &new).and_then(|_| {
            self.put_on_trial(&release, backup)?;
            self.as_root(&format!(
                "set -e; cd {}; rm -rf {BEFORE}; mkdir -m 755 {BEFORE}\n\
                 for p in cortex*; do\n\
                 [ -f \"$p\" ] && [ -f {new}/\"$p\" ] || continue\n\
                 install -m 755 {new}/\"$p\" \".$p.new\"; cp -p \"$p\" {BEFORE}/; mv \".$p.new\" \"$p\"\n\
                 done\n\
                 echo -n {} > {BEFORE}/version\n\
                 systemctl --no-block restart cortex-server.service",
                quoted(folder),
                self.current,
                new = quoted(&new),
            ))
        });
        let _ = fs::remove_dir_all(&new);
        if done.is_err() {
            self.proven()?;
        }
        done
    }

    fn put_on_trial(&self, release: &Release, backup: Option<&Path>) -> Result<()> {
        let trial = backup.map(|backup| Trial {
            version: release.version.clone(),
            backup: backup.to_path_buf(),
            starts: 0,
        });
        self.change(|state| state.trial = trial).map(|_| ())
    }

    /// Whether a new version still has to show that it works.
    pub fn is_on_trial(&self) -> bool {
        self.state().is_ok_and(|state| state.trial.is_some())
    }

    /// For a server, before it touches its data.
    pub fn start(&self) -> Result<Start> {
        let Some(trial) = self.state().unwrap_or_default().trial else {
            return Ok(Start::Usual);
        };
        if trial.version != self.current || self.before().is_none() {
            self.proven()?;
            return Ok(Start::Usual);
        }
        if trial.starts >= STARTS {
            return Ok(Start::Failed(trial.backup));
        }
        self.change(|state| {
            state.trial = Some(Trial {
                starts: trial.starts + 1,
                ..trial
            });
        })?;
        Ok(Start::OnTrial)
    }

    /// The version works, another one runs now, or it did not get in place.
    pub fn proven(&self) -> Result<()> {
        self.change(|state| state.trial = None).map(|_| ())
    }

    /// The version that runs did not work: put the one before in place, and
    /// remember it for the owner.
    pub fn fall_back(&self) -> Result<String> {
        // First: with administrator rights the last step ends this program.
        self.change(|state| {
            state.trial = None;
            state.failed = self.current.clone();
        })?;
        self.back()
    }

    /// A version that did not work, once, for a notice to the owner.
    pub fn take_failed(&self) -> Result<Option<String>> {
        let failed = self.state().unwrap_or_default().failed;
        if failed.is_empty() || failed == self.current {
            return Ok(None);
        }
        self.change(|state| state.failed = String::new())?;
        Ok(Some(failed))
    }

    /// Version that is kept beside this one.
    pub fn before(&self) -> Option<String> {
        let (Place::Folder(folder) | Place::Apart(folder)) = self.place() else {
            return None;
        };
        fs::read_to_string(folder.join(BEFORE).join("version")).ok()
    }

    /// Put the earlier version back, and do not offer this one again.
    pub fn back(&self) -> Result<String> {
        let version = self
            .before()
            .ok_or_else(|| unavailable("no earlier version is kept"))?;
        let folder = match self.place() {
            Place::Folder(folder) => folder,
            Place::Apart(folder) => {
                // Before the server ends.
                self.leave()?;
                self.as_root(&format!(
                    "set -e; cd {}; for p in {BEFORE}/cortex*; do mv \"$p\" .; done\n\
                     rm -rf {BEFORE}\nsystemctl --no-block restart cortex-server.service",
                    quoted(&folder)
                ))?;
                return Ok(version);
            }
            _ => return Err(unavailable("no earlier version is kept")),
        };
        let (before, aside) = (folder.join(BEFORE), folder.join(NEW));
        swap(&programs_in(&before), &before, &folder, &aside)?;
        fs::remove_dir_all(&before)?;
        fs::remove_dir_all(&aside)?;
        self.leave()?;
        Ok(version)
    }

    /// Do not offer the version that runs now again.
    fn leave(&self) -> Result<()> {
        self.change(|state| state.left = self.current.clone())
            .map(|_| ())
    }

    /// One line about a newer version, at most once a day (`people`) or week.
    pub fn told(&self, people: bool) -> Option<String> {
        let state = self.state().ok()?;
        if state.off || std::env::var_os(NEVER).is_some() {
            return None;
        }
        let pause = if people { DAY } else { WEEK };
        let found = self.known()?;
        if now().abs_diff(state.told_at) < pause {
            return None;
        }
        self.change(|state| state.told_at = now()).ok()?;
        Some(found.version)
    }

    /// For the window and the page.
    pub fn view(&self) -> Value {
        let state = self.state().unwrap_or_default();
        json!({
            "version": self.current,
            "off": state.off,
            "answeredAt": state.answered_at * 1000,
            "problem": state.problem,
            "newer": self.known().map(|r| json!({
                "version": r.version, "date": r.date, "notes": r.notes,
            })),
            "place": match self.place() {
                Place::Folder(_) | Place::Apart(_) => "folder",
                Place::Deb => "deb",
                Place::System => "system",
                Place::Built => "built",
            },
            "before": self.before(),
        })
    }
}

struct Hashed {
    file: File,
    hash: Sha256,
    size: u64,
}

impl Write for Hashed {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let n = self.file.write(data)?;
        self.hash.update(&data[..n]);
        self.size += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// `upgrade` in the terminal, the same in both programs.
#[cfg(feature = "terminal")]
#[derive(clap::Args, Debug)]
#[group(skip)]
pub struct Upgrade {
    /// Without a word: look, show what is new and install it if you say yes. `check` only looks; `back` returns to the version before; `off` ends the weekly look and `on` starts it again
    #[arg(value_parser = ["check", "back", "off", "on", "quietly"], hide_possible_values = true)]
    what: Option<String>,
}

#[cfg(feature = "terminal")]
impl Upgrade {
    /// `before` is called right before something is put in place, and gives the
    /// backup of the data that it made, if any. Gives whether
    /// other programs are in place now.
    pub fn run(
        &self,
        updates: &Updates,
        before: impl FnOnce() -> Result<Option<PathBuf>>,
    ) -> Result<bool> {
        match self.what.as_deref() {
            Some("quietly") => {
                if updates.is_due() {
                    let _ = updates.ask();
                }
                return Ok(false);
            }
            Some(word @ ("on" | "off")) => {
                updates.set_off(word == "off")?;
                println!("looks for new versions once a week: {word}");
                return Ok(false);
            }
            Some("back") => {
                let version = updates
                    .before()
                    .ok_or_else(|| unavailable("no earlier version is kept"))?;
                if !crate::shared_words::person_says_yes(&format!("Go back to {version}?"))? {
                    return Ok(false);
                }
                before()?;
                println!("version {} is in place", updates.back()?);
                return Ok(true);
            }
            _ => {}
        }
        let Some(found) = updates.look()? else {
            println!("version {} is the newest", updates.current);
            return Ok(false);
        };
        println!("version {} of {} is there", found.version, found.date);
        for line in found.notes.lines() {
            println!("  {}", crate::client::plain(line));
        }
        if self.what.is_some() {
            return Ok(false);
        }
        if !crate::shared_words::person_says_yes("Install it?")? {
            return Ok(false);
        }
        match updates.install(before()?.as_deref())? {
            Installed::Done => {
                println!("version {} is in place", found.version);
                println!("`upgrade back` returns to {}", updates.current);
                Ok(true)
            }
            Installed::Command(command) => {
                println!("It is fetched and checked. This installs it:\n  {command}");
                Ok(false)
            }
        }
    }
}

/// After a command of a person: say once a day that there is a new version.
#[cfg(feature = "terminal")]
pub fn tell_person(updates: &Updates, program: &str) {
    use std::io::IsTerminal;
    // What another program reads stays as it is.
    if !std::io::stdout().is_terminal() || !std::io::stderr().is_terminal() {
        return;
    }
    if let Some(version) = updates.told(true) {
        eprintln!("\nCortex {version} is there; `{program} upgrade` shows what is new.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A site with these files, until the test ends.
    fn site(make: impl FnOnce(&str) -> Vec<(&'static str, u16, Vec<u8>)>) -> String {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        let files = make(&address);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                let mut reader = BufReader::new(&stream);
                reader.read_line(&mut line).unwrap();
                let mut head = String::new();
                while reader.read_line(&mut head).unwrap() > 2 {}
                let head = head.to_lowercase();
                assert!(!head.contains("cookie") && !head.contains("authorization"));
                let name = line.split(' ').nth(1).unwrap().trim_start_matches('/');
                let found = files.iter().find(|(n, ..)| *n == name);
                let (status, body) = found.map_or((404, &[][..]), |(_, s, b)| (*s, b));
                let _ = write!(
                    &stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = (&stream).write_all(body);
            }
        });
        address
    }

    struct Computer {
        dir: tempfile::TempDir,
    }

    impl Computer {
        /// An installed version 0.1.0 of the two programs.
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            fs::create_dir(dir.path().join("bin")).unwrap();
            for name in ["cortex", "cortex-app"] {
                program(&dir.path().join("bin").join(name), "0.1.0");
            }
            Self { dir }
        }

        fn archive(&self, version: &str) -> Vec<u8> {
            let top = self.dir.path().join(format!("cortex-{version}"));
            fs::create_dir_all(&top).unwrap();
            program(&top.join("cortex"), version);
            program(&top.join("cortex-app"), version);
            let out = Command::new("tar")
                .args(["-czf", "-", "-C"])
                .arg(self.dir.path())
                .arg(format!("cortex-{version}"))
                .output()
                .unwrap();
            out.stdout
        }

        fn updates(&self, address: String) -> Updates {
            Updates {
                as_root: None,
                source: Source {
                    list: format!("{address}latest"),
                    files: address,
                },
                folder: self.dir.path().join("data"),
                package: "cortex",
                program: self.dir.path().join("bin/cortex"),
                current: "0.1.0".into(),
            }
        }

        fn says(&self, name: &str) -> String {
            let said = Command::new(self.dir.path().join("bin").join(name))
                .output()
                .unwrap();
            String::from_utf8(said.stdout).unwrap().trim().to_string()
        }
    }

    fn program(path: &Path, version: &str) {
        fs::write(path, format!("#!/bin/sh\necho cortex {version}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// What GitHub answers, with the parts that are read.
    fn release(site: &str, version: &str, archive: &[u8]) -> Value {
        let name = format!("cortex-{version}-linux-{}.tar.gz", std::env::consts::ARCH);
        json!({
            "tag_name": format!("v{version}"), "published_at": "2027-01-02T10:00:00Z",
            "body": "Better.\r\nDaha iyi.", "prerelease": false,
            "assets": [{
                "name": name, "size": archive.len(), "state": "uploaded",
                "digest": format!("sha256:{}", HEXLOWER.encode(&Sha256::digest(archive))),
                "browser_download_url": format!("{site}it.tar.gz"),
            }],
        })
    }

    /// GitHub with this version; `sent` is the file that really comes.
    fn github(version: &str, named: &[u8], sent: Vec<u8>) -> String {
        site(|address| {
            let list = release(address, version, named).to_string().into_bytes();
            vec![("latest", 200, list), ("it.tar.gz", 200, sent)]
        })
    }

    #[test]
    fn a_new_version_gets_in_place_and_goes_back() {
        let computer = Computer::new();
        let archive = computer.archive("0.2.0");
        let mut updates = computer.updates(github("0.2.0", &archive, archive.clone()));
        assert!(updates.known().is_none());
        let found = updates.ask().unwrap().unwrap();
        assert_eq!(
            (&*found.version, &*found.date, &*found.notes),
            ("0.2.0", "2027-01-02", "Better.\nDaha iyi.")
        );
        assert!(!updates.is_due(), "asked again within the week");
        assert_eq!(updates.told(true).as_deref(), Some("0.2.0"));
        assert_eq!(updates.told(true), None, "told twice on one day");
        assert!(matches!(updates.install(None).unwrap(), Installed::Done));
        assert!(!updates.is_on_trial(), "without data there is no trial");
        assert_eq!(computer.says("cortex"), "cortex 0.2.0");
        assert_eq!(computer.says("cortex-app"), "cortex 0.2.0");
        assert_eq!(updates.before().as_deref(), Some("0.1.0"));
        updates.current = "0.2.0".into();
        assert!(updates.known().is_none());
        assert_eq!(updates.back().unwrap(), "0.1.0");
        updates.current = "0.1.0".into();
        assert_eq!(computer.says("cortex"), "cortex 0.1.0");
        assert!(updates.ask().unwrap().is_none(), "offered again by itself");
        assert_eq!(updates.look().unwrap().unwrap().version, "0.2.0");
        let left = fs::read_dir(computer.dir.path().join("bin")).unwrap();
        assert_eq!(left.count(), 2, "something is left beside the programs");
    }

    #[test]
    fn a_new_version_that_does_not_work_goes_back_and_is_not_offered_again() {
        let computer = Computer::new();
        let archive = computer.archive("0.2.0");
        let mut updates = computer.updates(github("0.2.0", &archive, archive.clone()));
        updates.ask().unwrap();
        let backup = Path::new("/data/before.db");
        updates.install(Some(backup)).unwrap();
        updates.current = "0.2.0".into();
        for _ in 0..STARTS {
            assert_eq!(updates.start().unwrap(), Start::OnTrial);
        }
        let end = updates.start().unwrap();
        assert_eq!(end, Start::Failed(backup.to_path_buf()));
        assert_eq!(updates.fall_back().unwrap(), "0.1.0");
        assert_eq!(updates.take_failed().unwrap(), None, "said by itself");
        updates.current = "0.1.0".into();
        assert_eq!(computer.says("cortex"), "cortex 0.1.0");
        assert_eq!(updates.start().unwrap(), Start::Usual);
        assert_eq!(updates.take_failed().unwrap().as_deref(), Some("0.2.0"));
        assert_eq!(updates.take_failed().unwrap(), None, "told twice");
        assert!(updates.ask().unwrap().is_none(), "offered again by itself");

        // One that works stays, however often it starts.
        updates.look().unwrap();
        updates.install(Some(backup)).unwrap();
        updates.current = "0.2.0".into();
        assert_eq!(updates.start().unwrap(), Start::OnTrial);
        updates.proven().unwrap();
        for _ in 0..=STARTS {
            assert_eq!(updates.start().unwrap(), Start::Usual);
        }
        assert_eq!(updates.before().as_deref(), Some("0.1.0"));
    }

    #[test]
    fn a_file_with_another_checksum_or_from_elsewhere_is_not_installed() {
        let computer = Computer::new();
        let archive = computer.archive("0.2.0");
        let mut wrong = archive.clone();
        *wrong.last_mut().unwrap() ^= 1;
        let updates = computer.updates(github("0.2.0", &archive, wrong));
        updates.ask().unwrap();
        let why = updates.install(None).err().unwrap().to_string();
        assert!(why.contains("checksum"), "{why}");

        let source = Source::github("a/b");
        let mut told = release("https://github.com/a/b/releases/download/", "0.2.0", b"x");
        let read = |told: &Value| read_release(told.to_string().as_bytes(), &source);
        assert_eq!(read(&told).unwrap().files.len(), 1);
        for (name, value) in [
            (
                "browser_download_url",
                json!("https://github.com/a/c/releases/download/x"),
            ),
            ("digest", Value::Null),
            ("digest", json!("md5:00")),
        ] {
            let mut other = told.clone();
            other["assets"][0][name] = value;
            assert!(read(&other).unwrap().files.is_empty(), "{name}");
        }
        told["tag_name"] = json!("latest");
        assert!(read(&told).is_err());
        assert_eq!(computer.says("cortex"), "cortex 0.1.0");
    }

    #[test]
    fn no_release_an_older_one_or_a_busy_github_are_no_reason_to_worry() {
        let computer = Computer::new();
        let updates = computer.updates(github("0.0.9", b"", Vec::new()));
        assert!(updates.ask().unwrap().is_none());
        let updates = computer.updates(site(|_| Vec::new()));
        assert!(updates.ask().unwrap().is_none());
        assert_eq!(updates.view()["problem"], "");
        for status in [403, 429] {
            let updates = computer.updates(site(|_| vec![("latest", status, Vec::new())]));
            assert!(updates.ask().is_err());
            assert_eq!(
                updates.view()["problem"],
                "",
                "nobody can do anything about it"
            );
            let next = updates.state().unwrap().asked_at + WEEK;
            assert!(next > now() && next <= now() + LATER, "asked again soon");
        }
        let updates = computer.updates(site(|_| vec![("latest", 500, Vec::new())]));
        assert!(updates.ask().is_err());
        assert!(updates.view()["problem"].as_str().unwrap().contains("500"));
    }

    #[test]
    fn a_version_that_does_not_run_here_changes_nothing() {
        let computer = Computer::new();
        // It says another version than the release.
        let archive = computer.archive("0.3.0");
        let updates = computer.updates(github("0.2.0", &archive, archive.clone()));
        updates.ask().unwrap();
        assert!(updates.install(Some(Path::new("/x"))).is_err());
        assert!(!updates.is_on_trial());
        assert_eq!(computer.says("cortex-app"), "cortex 0.1.0");
    }

    #[test]
    fn the_weekly_question_can_be_turned_off() {
        let computer = Computer::new();
        let updates = computer.updates(String::new());
        if std::env::var_os("CI").is_none() && std::env::var_os(NEVER).is_none() {
            assert!(updates.is_due());
            fs::write(computer.dir.path().join(".rustc_info.json"), "{}").unwrap();
            assert!(!updates.is_due(), "asked where it was built");
        }
        updates.set_off(true).unwrap();
        assert!(!updates.is_due());
    }

    /// The script that packs and this program have to use the same names.
    #[test]
    fn packages_have_the_names_that_are_asked_for() {
        let script = include_str!("../../../scripts/package.sh");
        assert!(script.contains("deb=${package}_${version}_$arch.deb"));
        assert!(
            script.contains("name=$package-$version-linux-$(uname -m)"),
            "see `package`"
        );
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(!is_newer("0.9.0", "0.9.0"));
        assert!(!is_newer("later", "0.1.0"));
        assert!(!is_newer("1.2", "0.1.0"));
    }
}

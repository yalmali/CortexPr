//! New versions of Cortex itself: whether there is one, and putting it in place.
//!
//! One small file on the internet names the newest version and the hashes of
//! its packages, and the whole of it is signed. So neither the site nor the
//! network can offer something else, and not an old version as a new one
//! either (compare CVE-2026-95625, where the version was outside the
//! signature). The request for it is the same for everybody and says nothing
//! about the user. Nothing is installed until a person wants it.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use cortex_core::{CortexError, Result};
use data_encoding::{BASE64, HEXLOWER};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::fetch;
use crate::keys::read_private;

/// Signed together with the text, so that a signature made for something else
/// can never be used here.
const PURPOSE: &str = "cortex release 1\n";
const WEEK: u64 = 7 * 24 * 60 * 60;
const DAY: u64 = 24 * 60 * 60;
const MAX_LIST: u64 = 256 * 1024;
const MAX_PACKAGE: u64 = 512 * 1024 * 1024;
const STATE: &str = "update.json";
/// Beside the programs, in the same file system, so that they can be renamed.
const NEW: &str = ".cortex-new";
const BEFORE: &str = ".cortex-before";
/// Turns the weekly question off for everything started with it.
const NEVER: &str = "CORTEX_NO_UPDATE_CHECK";

/// Whom releases are taken from.
#[derive(Clone, Default)]
pub struct Source {
    pub address: String,
    /// More than one while the key is being replaced by another.
    pub keys: Vec<String>,
}

impl Source {
    fn built_in() -> Self {
        Self::read(include_str!("../release-from.txt"))
    }

    fn read(text: &str) -> Self {
        let named = |name: &'static str| {
            text.lines()
                .filter_map(move |l| l.strip_prefix(name)?.strip_prefix(' '))
                .map(|v| v.trim().to_string())
        };
        Self {
            address: named("address").next().unwrap_or_default(),
            keys: named("key").collect(),
        }
    }

    fn is_set(&self) -> bool {
        !self.address.is_empty() && !self.keys.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Release {
    pub version: String,
    /// Day on which it came out.
    pub date: String,
    /// What is new, for people: `en` and `tr`.
    pub notes: std::collections::BTreeMap<String, String>,
    pub files: Vec<Package>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Package {
    /// `cortex`, `cortex-server` or `cortex-server-desktop`
    pub package: String,
    /// As `uname -m` calls it.
    pub arch: String,
    /// `tar.gz` or `deb`
    pub kind: String,
    /// Beside the list.
    pub name: String,
    pub size: u64,
    pub sha256: String,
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
    /// Newest version that was ever offered. A list with an older one is not
    /// believed: somebody could keep a correction away in this way.
    highest: String,
    newest: Option<Release>,
    /// The user went back from this one.
    left: String,
    told_at: u64,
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

/// The list, if one of `keys` signed it.
fn open_list(data: &[u8], keys: &[String]) -> Result<Release> {
    #[derive(Deserialize)]
    struct Signed {
        signed: String,
        signature: String,
    }
    let bad = |what: &str| CortexError::security(format!("the list of versions {what}"));
    let list: Signed = serde_json::from_slice(data).map_err(|_| bad("cannot be read"))?;
    let signature = BASE64.decode(list.signature.as_bytes());
    let signature = signature.map_err(|_| bad("has no signature"))?;
    let text = format!("{PURPOSE}{}", list.signed);
    let good = keys.iter().any(|key| {
        BASE64.decode(key.as_bytes()).is_ok_and(|key| {
            let key = UnparsedPublicKey::new(&ED25519, key);
            key.verify(text.as_bytes(), &signature).is_ok()
        })
    });
    if !good {
        return Err(bad("is not signed by the makers of Cortex"));
    }
    let release: Release = serde_json::from_str(&list.signed).map_err(|_| bad("is not clear"))?;
    if numbers(&release.version).is_none() {
        return Err(bad("names no version"));
    }
    Ok(release)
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
            source: Source::built_in(),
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

    /// Whether the weekly question is due. Never where nobody set up releases,
    /// in automatic builds, or when the user turned it off.
    pub fn is_due(&self) -> bool {
        let quiet = [NEVER, "CI"].iter().any(|v| std::env::var_os(v).is_some());
        if quiet || !self.source.is_set() {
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
        if !self.source.is_set() {
            return Err(unavailable(
                "this copy of Cortex does not know where new versions come from",
            ));
        }
        self.change(|state| state.asked_at = now())?;
        let asked = self.newest();
        let state = self.change(|state| match &asked {
            Ok(release) => {
                state.answered_at = now();
                state.problem = String::new();
                state.highest = release.version.clone();
                state.newest = Some(release.clone());
            }
            Err(why) => state.problem = why.to_string(),
        })?;
        asked?;
        drop(state);
        Ok(self.known())
    }

    fn newest(&self) -> Result<Release> {
        let mut data = Vec::new();
        fetch::download(&self.source.address, MAX_LIST, &mut data)?;
        let release = open_list(&data, &self.source.keys)?;
        let highest = self.state().unwrap_or_default().highest;
        if is_newer(&highest, &release.version) {
            return Err(CortexError::security(format!(
                "the list names version {}, but {highest} was there before",
                release.version
            )));
        }
        Ok(release)
    }

    /// Fetch the package of `kind` and compare it with what was signed.
    fn package(&self, release: &Release, kind: &str) -> Result<PathBuf> {
        let arch = std::env::consts::ARCH;
        let mine = |p: &&Package| p.package == self.package && p.arch == arch && p.kind == kind;
        let package = release.files.iter().find(mine).ok_or_else(|| {
            unavailable(format!(
                "version {} has no {kind} for this computer",
                release.version
            ))
        })?;
        let name = Path::new(&package.name);
        if name.file_name() != Some(name.as_os_str()) || package.size > MAX_PACKAGE {
            return Err(CortexError::security("the list names a strange file"));
        }
        let address = url::Url::parse(&self.source.address)
            .and_then(|list| list.join(&package.name))
            .map_err(|_| unavailable("the address of the package is not one"))?;
        let folder = self.folder.join("update");
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder)?;
        let path = folder.join(name);
        let mut file = Hashed {
            file: File::create(&path)?,
            hash: Sha256::new(),
            size: 0,
        };
        let fetched = fetch::download(address.as_str(), package.size, &mut file);
        let same = file.size == package.size
            && HEXLOWER.encode(&file.hash.finalize()) == package.sha256.to_lowercase();
        if fetched.is_err() || !same {
            let _ = fs::remove_dir_all(&folder);
            fetched?;
            return Err(CortexError::security(
                "the package is not the one that was signed",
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

    /// Put the new version in place. What runs goes on with the old one.
    pub fn install(&self) -> Result<Installed> {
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
                self.install_apart(&folder)?;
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
            swap(&names, &new, &folder, &before)?;
            fs::write(before.join("version"), &self.current)?;
            Ok(())
        });
        let _ = fs::remove_dir_all(&new);
        done?;
        Ok(Installed::Done)
    }

    /// The server ends with the last line and starts again as the new one.
    fn install_apart(&self, folder: &Path) -> Result<()> {
        let release = self.wanted()?;
        let new = self.folder.join("update-programs");
        let done = self.programs(&release, &new).and_then(|_| {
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
        done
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
            "set": self.source.is_set(),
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
    /// `before` is called right before something is put in place. Gives whether
    /// other programs are in place now.
    pub fn run(&self, updates: &Updates, before: impl FnOnce() -> Result<()>) -> Result<bool> {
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
        let turkish = std::env::var("LANG").is_ok_and(|l| l.starts_with("tr"));
        let notes = found.notes.get(if turkish { "tr" } else { "en" });
        for line in notes.map(String::as_str).unwrap_or_default().lines() {
            println!("  {}", crate::client::plain(line));
        }
        if self.what.is_some() {
            return Ok(false);
        }
        if !crate::shared_words::person_says_yes("Install it?")? {
            return Ok(false);
        }
        before()?;
        match updates.install()? {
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
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
    use std::os::unix::fs::PermissionsExt;

    fn signed(pair: &Ed25519KeyPair, purpose: &str, release: &Value) -> Vec<u8> {
        let text = release.to_string();
        let signature = pair.sign(format!("{purpose}{text}").as_bytes());
        let signature = BASE64.encode(signature.as_ref());
        serde_json::to_vec(&json!({ "signed": text, "signature": signature })).unwrap()
    }

    /// A site with these files, until the test ends.
    fn site(files: Vec<(&'static str, Vec<u8>)>) -> String {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/release.json", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                let mut reader = BufReader::new(&stream);
                reader.read_line(&mut line).unwrap();
                let mut head = String::new();
                while reader.read_line(&mut head).unwrap() > 2 {}
                assert!(!head.to_lowercase().contains("cookie"));
                let name = line.split(' ').nth(1).unwrap().trim_start_matches('/');
                let body = files.iter().find(|(n, _)| *n == name).map(|(_, b)| b);
                let (status, body) = body.map_or((404, &[][..]), |b| (200, b));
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

    struct Trial {
        dir: tempfile::TempDir,
        pair: Ed25519KeyPair,
    }

    impl Trial {
        /// An installed version 0.1.0 of the two programs.
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            fs::create_dir(dir.path().join("bin")).unwrap();
            for name in ["cortex", "cortex-app"] {
                program(&dir.path().join("bin").join(name), "0.1.0");
            }
            let pair = Ed25519KeyPair::generate().unwrap();
            Self { dir, pair }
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
                    address,
                    keys: vec![BASE64.encode(self.pair.public_key().as_ref())],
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

    fn release(version: &str, archive: &[u8]) -> Value {
        json!({
            "version": version, "date": "2027-01-02",
            "notes": { "en": "Better.", "tr": "Daha iyi." },
            "files": [{
                "package": "cortex", "arch": std::env::consts::ARCH, "kind": "tar.gz",
                "name": "it.tar.gz", "size": archive.len(),
                "sha256": HEXLOWER.encode(&Sha256::digest(archive)),
            }],
        })
    }

    #[test]
    fn a_new_version_gets_in_place_and_goes_back() {
        let trial = Trial::new();
        let archive = trial.archive("0.2.0");
        let list = signed(&trial.pair, PURPOSE, &release("0.2.0", &archive));
        let mut updates = trial.updates(site(vec![("release.json", list), ("it.tar.gz", archive)]));
        assert!(updates.known().is_none());
        assert_eq!(updates.ask().unwrap().unwrap().version, "0.2.0");
        assert!(!updates.is_due(), "asked again within the week");
        assert_eq!(updates.told(true).as_deref(), Some("0.2.0"));
        assert_eq!(updates.told(true), None, "told twice on one day");
        assert!(matches!(updates.install().unwrap(), Installed::Done));
        assert_eq!(trial.says("cortex"), "cortex 0.2.0");
        assert_eq!(trial.says("cortex-app"), "cortex 0.2.0");
        assert_eq!(updates.before().as_deref(), Some("0.1.0"));
        updates.current = "0.2.0".into();
        assert!(updates.known().is_none());
        assert_eq!(updates.back().unwrap(), "0.1.0");
        updates.current = "0.1.0".into();
        assert_eq!(trial.says("cortex"), "cortex 0.1.0");
        assert!(updates.ask().unwrap().is_none(), "offered again by itself");
        assert_eq!(updates.look().unwrap().unwrap().version, "0.2.0");
        let left = fs::read_dir(trial.dir.path().join("bin")).unwrap().count();
        assert_eq!(left, 2, "something is left beside the programs");
    }

    #[test]
    fn only_what_was_signed_is_believed() {
        let trial = Trial::new();
        let archive = trial.archive("0.2.0");
        let good = release("0.2.0", &archive);
        let list = signed(&trial.pair, PURPOSE, &good);
        let text = String::from_utf8(list.clone()).unwrap();
        let keys = trial.updates(String::new()).source.keys;
        assert!(open_list(&list, &keys).is_ok());
        let changed = text.replace("0.2.0", "0.9.0");
        assert!(open_list(changed.as_bytes(), &keys).is_err());
        let other = Ed25519KeyPair::generate().unwrap();
        assert!(open_list(&signed(&other, PURPOSE, &good), &keys).is_err());
        assert!(open_list(&signed(&trial.pair, "", &good), &keys).is_err());
        assert!(open_list(good.to_string().as_bytes(), &keys).is_err());

        // Another package than the signed one.
        let mut wrong = archive.clone();
        *wrong.last_mut().unwrap() ^= 1;
        let updates = trial.updates(site(vec![("release.json", list), ("it.tar.gz", wrong)]));
        updates.ask().unwrap();
        assert!(updates.install().is_err());
        assert_eq!(trial.says("cortex"), "cortex 0.1.0");
    }

    #[test]
    fn an_older_version_is_never_offered() {
        let trial = Trial::new();
        let old = signed(&trial.pair, PURPOSE, &release("0.0.9", b""));
        let updates = trial.updates(site(vec![("release.json", old)]));
        assert!(updates.ask().unwrap().is_none());
        // A list from before one that was already seen.
        updates.change(|s| s.highest = "0.3.0".into()).unwrap();
        assert!(updates.ask().is_err());
        assert!(!updates.view()["problem"].as_str().unwrap().is_empty());
    }

    #[test]
    fn a_version_that_does_not_run_here_changes_nothing() {
        let trial = Trial::new();
        // It says another version than the list.
        let archive = trial.archive("0.3.0");
        let list = signed(&trial.pair, PURPOSE, &release("0.2.0", &archive));
        let updates = trial.updates(site(vec![("release.json", list), ("it.tar.gz", archive)]));
        updates.ask().unwrap();
        assert!(updates.install().is_err());
        assert_eq!(trial.says("cortex-app"), "cortex 0.1.0");
    }

    #[test]
    fn nobody_is_asked_where_no_releases_are_set_up() {
        let trial = Trial::new();
        let mut updates = trial.updates(String::new());
        assert!(!updates.is_due());
        updates.source.address = "http://127.0.0.1:9/".into();
        if std::env::var_os("CI").is_none() {
            assert!(updates.is_due());
        }
        updates.set_off(true).unwrap();
        assert!(!updates.is_due());
        let text = "# address no\naddress https://a/r.json\nkey A=\nkey B=\n";
        let source = Source::read(text);
        assert_eq!(
            (source.address.as_str(), source.keys.len()),
            ("https://a/r.json", 2)
        );
    }

    /// The script of the makers and this program have to understand each other.
    #[test]
    fn what_the_release_script_signs_is_believed() {
        let there = |name: &str| Command::new(name).arg("version").output().is_ok();
        if !there("openssl") || !there("python3") {
            eprintln!("skipped: openssl or python3 is missing");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for name in ["scripts/release.sh", "crates/link/release-from.txt"] {
            let to = dir.path().join(name);
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::copy(root.join(name), to).unwrap();
        }
        let packages = dir.path().join("packages");
        fs::create_dir(&packages).unwrap();
        fs::write(packages.join("cortex-0.2.0-linux-x86_64.tar.gz"), "one").unwrap();
        fs::write(packages.join("cortex-server_0.2.0_amd64.deb"), "two").unwrap();
        fs::write(dir.path().join("en"), "Better \"search\".\nFaster.\n").unwrap();
        fs::write(dir.path().join("tr"), "Daha iyi arama, ığüşöç.\n").unwrap();
        let script = |args: &[&str]| {
            succeeds(
                Command::new("bash")
                    .arg(dir.path().join("scripts/release.sh"))
                    .args(args)
                    .env("CORTEX_RELEASE_KEY", dir.path().join("key/key.pem"))
                    .env("CORTEX_RELEASE_PASSWORD", "only for this test"),
            )
        };
        let path = |name: &str| dir.path().join(name).display().to_string();
        let (en, tr, folder) = (path("en"), path("tr"), path("packages"));
        let make = ["make", &en, &tr, &folder];
        assert!(script(&make).is_err(), "signed without a key");
        assert!(script(&["setup", "http://example.org/release.json"]).is_err());
        script(&["setup", "https://example.org/release.json"]).unwrap();
        let key = fs::read(path("key/key.pem")).unwrap();
        assert!(String::from_utf8_lossy(&key).contains("ENCRYPTED"));
        script(&["setup", "https://example.org/x/release.json"]).unwrap();
        assert_eq!(
            fs::read(path("key/key.pem")).unwrap(),
            key,
            "the key was replaced"
        );
        script(&make).unwrap();

        let source = fs::read_to_string(path("crates/link/release-from.txt")).unwrap();
        let source = Source::read(&source);
        assert!(source.is_set() && source.address.ends_with("/x/release.json"));
        let list = fs::read(packages.join("release.json")).unwrap();
        let release = open_list(&list, &source.keys).unwrap();
        assert_eq!(release.version, "0.2.0");
        assert_eq!(release.notes["tr"], "Daha iyi arama, ığüşöç.");
        let found: Vec<_> = release
            .files
            .iter()
            .map(|f| (&*f.package, &*f.arch, &*f.kind))
            .collect();
        assert!(found.contains(&("cortex", "x86_64", "tar.gz")), "{found:?}");
        assert!(
            found.contains(&("cortex-server", "x86_64", "deb")),
            "{found:?}"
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

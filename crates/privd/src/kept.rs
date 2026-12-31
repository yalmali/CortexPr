//! What a change replaced, so that it can be undone.
//!
//! For each change there is a folder with a record and the earlier contents.
//! Undoing first checks that everything is still as the change left it: what
//! somebody did since then is not thrown away.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// A larger file is named in the record, but its content is not kept.
const MAX_KEPT: u64 = 32 * 1024 * 1024;
/// Changes that can be undone; older ones are forgotten.
const MAX_CHANGES: usize = 200;
const RECORD: &str = "record.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Nothing,
    File {
        mode: u32,
        user: u32,
        group: u32,
        hash: String,
    },
    Link {
        to: PathBuf,
    },
    Folder {
        mode: u32,
        user: u32,
        group: u32,
    },
    /// A device, a pipe or a socket: not touched.
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Change {
    pub path: PathBuf,
    pub before: State,
    /// Name of the file with the earlier content.
    kept: Option<String>,
    /// None if the change was cut off, by a power cut for example.
    pub after: Option<State>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Record {
    pub changes: Vec<Change>,
    pub undone: bool,
}

/// Why something was not undone.
#[derive(Debug, PartialEq)]
pub enum No {
    Unknown,
    Already,
    /// These were changed since.
    Changed(Vec<PathBuf>),
    /// The earlier content of these was too large to keep.
    NotKept(Vec<PathBuf>),
}

/// Tells a file that was not touched without reading it.
type Stamp = (u64, i64, i64, u64);

struct Seen {
    stamp: Stamp,
    state: State,
    kept: Option<String>,
}

/// The state before a command whose effect is not known in advance.
pub struct Before {
    folder: PathBuf,
    root: PathBuf,
    seen: BTreeMap<PathBuf, Seen>,
}

pub struct Kept {
    dir: PathBuf,
}

fn stamp(meta: &fs::Metadata) -> Stamp {
    (meta.ino(), meta.ctime(), meta.ctime_nsec(), meta.size())
}

fn hash_of(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut data = vec![0; 64 * 1024];
    loop {
        match file.read(&mut data)? {
            0 => break,
            n => hasher.update(&data[..n]),
        }
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

pub fn state(path: &Path) -> io::Result<State> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(State::Nothing),
        Err(e) if e.kind() == io::ErrorKind::NotADirectory => return Ok(State::Nothing),
        Err(e) => return Err(e),
    };
    let (mode, user, group) = (meta.mode() & 0o7777, meta.uid(), meta.gid());
    Ok(if meta.is_file() {
        State::File {
            mode,
            user,
            group,
            hash: hash_of(path)?,
        }
    } else if meta.is_symlink() {
        State::Link {
            to: fs::read_link(path)?,
        }
    } else if meta.is_dir() {
        State::Folder { mode, user, group }
    } else {
        State::Other
    })
}

/// Put `content` at `path` as a whole, with these rights.
fn put(path: &Path, content: &mut dyn Read, mode: u32, owner: Option<(u32, u32)>) -> Result<()> {
    let folder = path.parent().context("this is no file")?;
    let mut file = tempfile::Builder::new()
        .prefix(".cortex-")
        .tempfile_in(folder)?;
    io::copy(content, file.as_file_mut())?;
    if let Some((user, group)) = owner {
        let own = file.as_file().metadata()?;
        if (own.uid(), own.gid()) != (user, group) {
            std::os::unix::fs::fchown(file.as_file(), Some(user), Some(group))?;
        }
    }
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

impl Kept {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
        }
    }

    fn folder(&self, id: &str) -> Result<PathBuf> {
        if !crate::run::is_id(id) {
            bail!("no such change");
        }
        Ok(self.dir.join(id))
    }

    fn new_folder(&self, id: &str) -> Result<PathBuf> {
        let folder = self.folder(id)?;
        let mut private = fs::DirBuilder::new();
        private.mode(0o700);
        private.recursive(true).create(&self.dir)?;
        self.forget_old()?;
        // Each change has its own; an earlier record is never written over.
        private.recursive(false).create(&folder)?;
        Ok(folder)
    }

    fn forget_old(&self) -> io::Result<()> {
        let mut all = Vec::new();
        for item in fs::read_dir(&self.dir)?.flatten() {
            all.push((item.metadata()?.modified()?, item.path()));
        }
        all.sort();
        for (_, path) in all.iter().take(all.len().saturating_sub(MAX_CHANGES - 1)) {
            fs::remove_dir_all(path)?;
        }
        Ok(())
    }

    fn write(folder: &Path, record: &Record) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        file.write_all(&serde_json::to_vec(record)?)?;
        file.as_file().sync_all()?;
        file.persist(folder.join(RECORD)).map_err(|e| e.error)?;
        Ok(())
    }

    pub fn read(&self, id: &str) -> Result<Option<Record>> {
        match fs::read(self.folder(id)?.join(RECORD)) {
            Ok(data) => Ok(Some(serde_json::from_slice(&data)?)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Write a text file and keep what was there. A link is followed. The
    /// folders above are made if they are missing.
    pub fn write_file(&self, id: &str, path: &Path, text: &str) -> Result<PathBuf> {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let before = state(&path)?;
        let (mode, owner) = match &before {
            State::Nothing => (None, None),
            State::File {
                mode, user, group, ..
            } => (Some(*mode), Some((*user, *group))),
            _ => bail!("{} is not a file", path.display()),
        };
        let folder = self.new_folder(id)?;
        let mut kept = None;
        if matches!(before, State::File { .. }) {
            copy(&path, &folder.join("0"))?;
            kept = Some("0".to_string());
        }
        let mut changes = Vec::new();
        let missing = path.ancestors().skip(1).take_while(|p| !p.exists());
        let mut missing: Vec<PathBuf> = missing.map(Path::to_path_buf).collect();
        missing.reverse();
        changes.extend(missing.iter().map(|p| Change {
            path: p.clone(),
            before: State::Nothing,
            kept: None,
            after: None,
        }));
        changes.push(Change {
            path: path.clone(),
            before,
            kept,
            after: None,
        });
        let mut record = Record {
            changes,
            undone: false,
        };
        Self::write(&folder, &record)?;
        for folder in &missing {
            fs::create_dir(folder)?;
        }
        let parent = path.parent().context("this is no file")?;
        let usual = fs::metadata(parent)?.mode() & 0o666;
        put(&path, &mut text.as_bytes(), mode.unwrap_or(usual), owner)?;
        for change in &mut record.changes {
            change.after = Some(state(&change.path)?);
        }
        Self::write(&folder, &record)?;
        Ok(path)
    }

    /// Remember everything below `root` before a command runs.
    pub fn before(&self, id: &str, root: &Path) -> Result<Before> {
        let folder = self.new_folder(id)?;
        let mut seen = BTreeMap::new();
        walk(root, &mut |path, meta| {
            let state = match state(path) {
                Ok(state) => state,
                // Gone in the meantime.
                Err(_) => return Ok(()),
            };
            let mut kept = None;
            if meta.is_file() && meta.len() <= MAX_KEPT {
                let name = seen.len().to_string();
                copy(path, &folder.join(&name))?;
                kept = Some(name);
            }
            let stamp = stamp(meta);
            seen.insert(path.to_path_buf(), Seen { stamp, state, kept });
            Ok(())
        })?;
        // After a power cut all of it can still be put back.
        let changes = seen.iter().map(|(path, seen)| Change {
            path: path.clone(),
            before: seen.state.clone(),
            kept: seen.kept.clone(),
            after: None,
        });
        let record = Record {
            changes: changes.collect(),
            undone: false,
        };
        Self::write(&folder, &record)?;
        Ok(Before {
            folder,
            root: root.to_path_buf(),
            seen,
        })
    }

    /// Compare, and keep only what the command changed.
    pub fn after(&self, mut before: Before) -> Result<Vec<PathBuf>> {
        let mut changes = Vec::new();
        walk(&before.root, &mut |path, meta| {
            let old = before.seen.remove(path);
            if old.as_ref().is_some_and(|o| o.stamp == stamp(meta)) {
                return Ok(());
            }
            let Ok(now) = state(path) else {
                return Ok(());
            };
            let (was, kept) = old.map_or((State::Nothing, None), |o| (o.state, o.kept));
            if was != now {
                changes.push(Change {
                    path: path.to_path_buf(),
                    before: was,
                    kept,
                    after: Some(now),
                });
            }
            Ok(())
        })?;
        for (path, old) in before.seen {
            // What is left was not found again: gone.
            if state(&path).is_ok_and(|s| s == State::Nothing) {
                changes.push(Change {
                    path,
                    before: old.state,
                    kept: old.kept,
                    after: Some(State::Nothing),
                });
            }
        }
        changes.sort_by(|a, b| a.path.cmp(&b.path));
        let record = Record {
            changes,
            undone: false,
        };
        Self::write(&before.folder, &record)?;
        // Contents have numbers as names; the caller may keep more there.
        let used = |name: &str| {
            !name.bytes().all(|b| b.is_ascii_digit())
                || record
                    .changes
                    .iter()
                    .any(|c| c.kept.as_deref() == Some(name))
        };
        for item in fs::read_dir(&before.folder)?.flatten() {
            if !item.file_name().to_str().is_some_and(used) {
                fs::remove_file(item.path())?;
            }
        }
        Ok(record.changes.into_iter().map(|c| c.path).collect())
    }

    /// Put everything back. With `force`, also over what was changed since:
    /// for the return to a state in which the server can be reached.
    pub fn undo(&self, id: &str, force: bool) -> Result<std::result::Result<Vec<PathBuf>, No>> {
        let Some(mut record) = self.read(id).ok().flatten() else {
            return Ok(Err(No::Unknown));
        };
        if record.undone {
            return Ok(Err(No::Already));
        }
        // What a cut-off command did not reach is as before.
        let mut todo = Vec::new();
        for change in &record.changes {
            let now = state(&change.path)?;
            if now != change.before {
                todo.push((change, now));
            }
        }
        let is_folder = |s: &State| matches!(s, State::Folder { .. });
        let changed = todo.iter().filter(|(change, now)| {
            let after = change.after.as_ref();
            after.is_some_and(|a| a != now && !(is_folder(a) && is_folder(now)))
        });
        let changed: Vec<PathBuf> = changed.map(|(c, _)| c.path.clone()).collect();
        if !changed.is_empty() && !force {
            return Ok(Err(No::Changed(changed)));
        }
        let lost = |c: &Change| matches!(c.before, State::File { .. }) && c.kept.is_none();
        let lost = todo.iter().filter(|(c, _)| lost(c));
        let lost: Vec<PathBuf> = lost.map(|(c, _)| c.path.clone()).collect();
        if !lost.is_empty() && !force {
            return Ok(Err(No::NotKept(lost)));
        }
        let folder = self.folder(id)?;
        // New things go first, the innermost before its folder; then the old
        // ones come back, the folder before what is in it.
        for (change, now) in todo.iter().rev() {
            if change.before == State::Nothing {
                remove(&change.path, now)?;
            }
        }
        for (change, now) in &todo {
            if change.before != State::Nothing && !lost.contains(&change.path) {
                put_back(&folder, change, now)
                    .with_context(|| format!("{} is not back", change.path.display()))?;
            }
        }
        let paths = todo.iter().map(|(c, _)| c.path.clone()).collect();
        record.undone = true;
        Self::write(&folder, &record)?;
        Ok(Ok(paths))
    }
}

fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let mut to = File::options().write(true).create_new(true).open(to)?;
    to.set_permissions(fs::Permissions::from_mode(0o600))?;
    io::copy(&mut File::open(from)?, &mut to)?;
    Ok(())
}

fn remove(path: &Path, now: &State) -> io::Result<()> {
    match now {
        State::Nothing => Ok(()),
        State::Folder { .. } => match fs::remove_dir(path) {
            // Somebody else put something into it.
            Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(()),
            done => done,
        },
        _ => fs::remove_file(path),
    }
}

fn put_back(folder: &Path, change: &Change, now: &State) -> Result<()> {
    let path = &change.path;
    match &change.before {
        State::File {
            mode, user, group, ..
        } => {
            if matches!(now, State::Folder { .. }) {
                bail!("there is a folder now");
            }
            let kept = change.kept.as_deref().context("its content was not kept")?;
            let mut content = File::open(folder.join(kept))?;
            put(path, &mut content, *mode, Some((*user, *group)))
        }
        State::Link { to } => {
            remove(path, now)?;
            Ok(symlink(to, path)?)
        }
        State::Folder { mode, user, group } => {
            if !matches!(now, State::Folder { .. }) {
                remove(path, now)?;
                fs::create_dir(path)?;
            }
            let own = fs::metadata(path)?;
            if (own.uid(), own.gid()) != (*user, *group) {
                std::os::unix::fs::chown(path, Some(*user), Some(*group))?;
            }
            Ok(fs::set_permissions(
                path,
                fs::Permissions::from_mode(*mode),
            )?)
        }
        State::Nothing | State::Other => Ok(()),
    }
}

/// Everything below a folder, a folder before what is in it. Links are not
/// followed. A name that is no text is left out: the record is text.
fn walk(
    root: &Path,
    each: &mut dyn FnMut(&Path, &fs::Metadata) -> io::Result<()>,
) -> io::Result<()> {
    let mut waiting = vec![root.to_path_buf()];
    while let Some(path) = waiting.pop() {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if path.to_str().is_none() {
            continue;
        }
        each(&path, &meta)?;
        if meta.is_dir() {
            let Ok(items) = fs::read_dir(&path) else {
                continue;
            };
            waiting.extend(items.flatten().map(|i| i.path()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place() -> (tempfile::TempDir, Kept, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("etc");
        fs::create_dir(&root).unwrap();
        let kept = Kept::new(&dir.path().join("kept"));
        (dir, kept, root)
    }

    fn tree(root: &Path) -> BTreeMap<PathBuf, State> {
        let mut all = BTreeMap::new();
        walk(root, &mut |path, _| {
            all.insert(path.to_path_buf(), state(path)?);
            Ok(())
        })
        .unwrap();
        all
    }

    #[test]
    fn a_command_is_undone_as_a_whole() {
        let (_dir, kept, root) = place();
        fs::write(root.join("a"), "1").unwrap();
        fs::write(root.join("same"), "same").unwrap();
        fs::create_dir_all(root.join("old/in")).unwrap();
        fs::write(root.join("old/in/b"), "2").unwrap();
        fs::set_permissions(root.join("old/in/b"), fs::Permissions::from_mode(0o640)).unwrap();
        symlink("a", root.join("link")).unwrap();
        let before = tree(&root);

        let snapshot = kept.before("x1", &root).unwrap();
        fs::write(root.join("a"), "changed").unwrap();
        fs::remove_dir_all(root.join("old")).unwrap();
        fs::remove_file(root.join("link")).unwrap();
        symlink("same", root.join("link")).unwrap();
        fs::create_dir_all(root.join("new/deep")).unwrap();
        fs::write(root.join("new/deep/c"), "3").unwrap();
        fs::set_permissions(root.join("same"), fs::Permissions::from_mode(0o600)).unwrap();
        let changed = kept.after(snapshot).unwrap();
        assert_eq!(changed.len(), 9, "{changed:?}");

        kept.undo("x1", false).unwrap().unwrap();
        assert_eq!(tree(&root), before);
        assert_eq!(kept.undo("x1", false).unwrap(), Err(No::Already));
        assert_eq!(kept.undo("x2", false).unwrap(), Err(No::Unknown));
        assert!(
            kept.undo("../x1", false)
                .is_ok_and(|r| r == Err(No::Unknown))
        );
    }

    #[test]
    fn only_the_newest_changes_are_kept() {
        let (dir, kept, root) = place();
        for n in 0..MAX_CHANGES + 5 {
            kept.write_file(&format!("x{n}"), &root.join("a"), "1")
                .unwrap();
        }
        let left = fs::read_dir(dir.path().join("kept")).unwrap().count();
        assert_eq!(left, MAX_CHANGES);
        assert!(
            kept.read(&format!("x{}", MAX_CHANGES + 4))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn later_work_is_not_thrown_away() {
        let (_dir, kept, root) = place();
        let file = root.join("a");
        fs::write(&file, "1").unwrap();
        kept.write_file("x1", &file, "2").unwrap();
        fs::write(&file, "by somebody else").unwrap();
        let no = kept.undo("x1", false).unwrap();
        assert_eq!(no, Err(No::Changed(vec![file.clone()])));
        assert_eq!(fs::read(&file).unwrap(), b"by somebody else");
        kept.undo("x1", true).unwrap().unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"1");
    }

    #[test]
    fn a_new_file_goes_with_its_new_folders_and_an_old_one_keeps_its_rights() {
        let (_dir, kept, root) = place();
        let before = tree(&root);
        let file = root.join("x/y/z");
        kept.write_file("x1", &file, "text").unwrap();
        kept.undo("x1", false).unwrap().unwrap();
        assert_eq!(tree(&root), before);

        fs::write(root.join("run"), "#!").unwrap();
        fs::set_permissions(root.join("run"), fs::Permissions::from_mode(0o750)).unwrap();
        symlink("run", root.join("link")).unwrap();
        kept.write_file("x2", &root.join("link"), "new").unwrap();
        assert!(root.join("link").is_symlink());
        let mode = fs::metadata(root.join("run")).unwrap().mode() & 0o7777;
        assert_eq!(mode, 0o750);
        assert!(kept.write_file("x3", &root, "text").is_err());
    }

    #[test]
    fn a_power_cut_in_the_middle_can_be_undone() {
        let (_dir, kept, root) = place();
        fs::write(root.join("a"), "1").unwrap();
        fs::write(root.join("b"), "2").unwrap();
        drop(kept.before("x1", &root).unwrap());
        fs::write(root.join("a"), "half").unwrap();
        fs::remove_file(root.join("b")).unwrap();
        let back = kept.undo("x1", false).unwrap().unwrap();
        assert_eq!(back.len(), 2, "{back:?}");
        assert_eq!(fs::read(root.join("a")).unwrap(), b"1");
        assert_eq!(fs::read(root.join("b")).unwrap(), b"2");
    }
}

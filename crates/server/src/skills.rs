//! Skills: folders with a `SKILL.md` that tells the agent how the owner wants
//! a certain work done. The owner adds them, from a folder or ZIP file of the
//! server or from a git address.
//!
//! They lie where the agent's commands can use their scripts, so a command
//! could also change one. Each is remembered as it was when the owner added
//! it, and one that differs is not given to the model any more.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Weak;

use anyhow::{Context, Result, bail};
use cortex_core::redact::sanitize_untrusted;
use cortex_core::skills::parse_frontmatter;
use cortex_privd::account::{self, is_apart};
use cortex_privd::run::{Order, Shelter};
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::acts::{Acts, new_id};
use crate::landing::remove_folder;
use crate::sources::one_line;
use crate::store::{ServerStore, now_ms};
use crate::unpack;

pub const NAME: &str = "skill";
const FILE: &str = "SKILL.md";
const MAX_SKILLS: i64 = 200;
const MAX_FILES: usize = 300;
const MAX_BYTES: u64 = 20 * 1024 * 1024;
const MAX_TEXT: u64 = 200_000;
const MAX_DEPTH: usize = 5;
/// What the model reads about all skills before it asks for one.
const MAX_ABOUT: usize = 200;
const MAX_LIST: usize = 8_000;
const GIT_SECONDS: u64 = 180;

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    pub id: i64,
    pub name: String,
    pub about: String,
    /// Where it came from: a path or an address.
    pub place: String,
    pub on: bool,
    /// Its files are not those that the owner added.
    pub changed: bool,
    /// Something in it reads like an order to go around the owner.
    pub careful: bool,
    pub at: i64,
}

/// One that was found where the owner pointed to.
#[derive(Debug, Serialize, PartialEq)]
pub struct Found {
    pub name: String,
    pub about: String,
    pub careful: bool,
    #[serde(skip)]
    pub(crate) folder: PathBuf,
}

/// Name for a folder, from what is written in the skill.
fn folder_name(name: &str) -> String {
    let name: String = name
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(60)
        .collect();
    name.trim_matches('-').to_string()
}

pub(crate) fn read_text(path: &Path) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > MAX_TEXT {
        bail!("{} is no text or too long", path.display());
    }
    let mut text = Vec::new();
    fs::File::open(path)?
        .take(MAX_TEXT)
        .read_to_end(&mut text)?;
    Ok(String::from_utf8(text)?)
}

/// Files in a folder with their paths in it, in a fixed order; links are not
/// followed and not listed.
pub(crate) fn files_in(folder: &Path) -> Result<Vec<PathBuf>> {
    let (mut found, mut waiting) = (Vec::new(), vec![PathBuf::new()]);
    while let Some(inside) = waiting.pop() {
        for entry in fs::read_dir(folder.join(&inside))? {
            let entry = entry?;
            let (kind, path) = (entry.file_type()?, inside.join(entry.file_name()));
            if kind.is_dir() && entry.file_name() != ".git" {
                waiting.push(path);
            } else if kind.is_file() {
                found.push(path);
            }
        }
        if found.len() > MAX_FILES || waiting.len() > MAX_FILES {
            bail!("there can be {MAX_FILES} files");
        }
    }
    found.sort();
    Ok(found)
}

/// What the whole folder contains, as one number.
pub(crate) fn mark_of(folder: &Path) -> Result<String> {
    let mut mark = Sha256::new();
    for path in files_in(folder)? {
        let data = fs::read(folder.join(&path))?;
        mark.update(path.as_os_str().as_encoded_bytes());
        mark.update([0]);
        mark.update((data.len() as u64).to_le_bytes());
        mark.update(&data);
    }
    let bytes = mark.finalize();
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// All skills in a folder, or the folder itself if it is one.
pub(crate) fn find_in(folder: &Path) -> Result<Vec<Found>> {
    let (mut found, mut waiting) = (Vec::new(), vec![(folder.to_path_buf(), 0)]);
    while let Some((folder, depth)) = waiting.pop() {
        if folder.join(FILE).is_file() {
            let Ok(text) = read_text(&folder.join(FILE)) else {
                continue;
            };
            let read = parse_frontmatter(&text);
            let named = folder.file_name().unwrap_or_default().to_string_lossy();
            let name = if read.name.trim().is_empty() {
                folder_name(&named)
            } else {
                folder_name(&read.name)
            };
            if !name.is_empty() {
                found.push(Found {
                    name,
                    about: one_line(&read.description),
                    careful: sanitize_untrusted(&text).1,
                    folder,
                });
            }
        } else if depth < MAX_DEPTH {
            for entry in fs::read_dir(&folder)?.flatten() {
                let is_folder = entry.file_type().is_ok_and(|t| t.is_dir());
                if is_folder && !entry.file_name().as_encoded_bytes().starts_with(b".git") {
                    waiting.push((entry.path(), depth + 1));
                }
            }
        }
        if found.len() > MAX_SKILLS as usize || waiting.len() > 10_000 {
            bail!("there are too many folders there");
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found.dedup_by(|a, b| a.name == b.name);
    Ok(found)
}

pub(crate) fn copy_to(from: &Path, to: &Path) -> Result<()> {
    let files = files_in(from)?;
    let mut size = 0;
    for path in &files {
        size += fs::metadata(from.join(path))?.len();
    }
    if size > MAX_BYTES {
        bail!("this can be {} MB", MAX_BYTES / 1024 / 1024);
    }
    fs::create_dir_all(to)?;
    for path in files {
        let there = to.join(&path);
        fs::create_dir_all(there.parent().context("no folder")?)?;
        fs::copy(from.join(&path), there)?;
    }
    Ok(())
}

impl ServerStore {
    pub(crate) fn skill_folder(&self) -> PathBuf {
        // Under a system user the data lies where the owner's commands cannot
        // go; the skills stay where they were.
        if is_apart()
            && self.dir() == Path::new(account::DATA)
            && let Some(home) = std::env::home_dir()
        {
            return home.join(".local/share/cortex-server-skills");
        }
        let mut name = self.dir().file_name().unwrap_or_default().to_os_string();
        name.push("-skills");
        self.dir().with_file_name(name)
    }

    fn skill(&self, r: &Row) -> rusqlite::Result<Skill> {
        let (name, mark): (String, String) = (r.get(1)?, r.get(5)?);
        let now = mark_of(&self.skill_folder().join(&name));
        Ok(Skill {
            id: r.get(0)?,
            changed: now.ok() != Some(mark),
            name,
            about: r.get(2)?,
            place: r.get(3)?,
            on: r.get(4)?,
            careful: r.get(6)?,
            at: r.get(7)?,
        })
    }

    pub fn skills(&self) -> Result<Vec<Skill>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, about, place, is_on, mark, careful, at FROM skills ORDER BY name",
        )?;
        let rows = stmt.query_map([], |r| self.skill(r))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn name_of_skill(&self, id: i64) -> Result<Option<String>> {
        let sql = "SELECT name FROM skills WHERE id = ?1";
        Ok(self.conn().query_row(sql, [id], |r| r.get(0)).optional()?)
    }

    /// The text of a skill and the names of its files.
    pub fn read_skill(&self, id: i64) -> Result<Option<Value>> {
        let Some(name) = self.name_of_skill(id)? else {
            return Ok(None);
        };
        let folder = self.skill_folder().join(name);
        let files = files_in(&folder).unwrap_or_default();
        Ok(Some(json!({
            "text": read_text(&folder.join(FILE)).unwrap_or_default(),
            "files": files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        })))
    }

    /// Switch it, or take it as it is now if it changed.
    pub fn change_skill(&self, id: i64, on: Option<bool>, accept: bool) -> Result<bool> {
        let Some(name) = self.name_of_skill(id)? else {
            return Ok(false);
        };
        if let Some(on) = on {
            let sql = "UPDATE skills SET is_on = ?2 WHERE id = ?1";
            self.conn().execute(sql, params![id, on])?;
        }
        if accept {
            let folder = self.skill_folder().join(&name);
            let text = read_text(&folder.join(FILE))?;
            self.conn().execute(
                "UPDATE skills SET mark = ?2, about = ?3, careful = ?4 WHERE id = ?1",
                params![
                    id,
                    mark_of(&folder)?,
                    one_line(&parse_frontmatter(&text).description),
                    sanitize_untrusted(&text).1
                ],
            )?;
        }
        Ok(true)
    }

    pub fn remove_skill(&self, id: i64) -> Result<bool> {
        let Some(name) = self.name_of_skill(id)? else {
            return Ok(false);
        };
        self.conn()
            .execute("DELETE FROM skills WHERE id = ?1", [id])?;
        remove_folder(&self.skill_folder().join(name));
        Ok(true)
    }

    /// Copy one here; one with the same name is replaced.
    pub(crate) fn enter_skill(&self, found: &Found, place: &str) -> Result<()> {
        let count: i64 = {
            let conn = self.conn();
            conn.query_row("SELECT COUNT(*) FROM skills", [], |r| r.get(0))?
        };
        if count >= MAX_SKILLS {
            bail!("there are {MAX_SKILLS} skills already");
        }
        let to = self.skill_folder().join(&found.name);
        let new = self.skill_folder().join(format!(".new-{}", new_id()?));
        let copied = copy_to(&found.folder, &new).and_then(|()| {
            // One that nobody entered here is not ours to replace.
            let known: bool = self.conn().query_row(
                "SELECT EXISTS (SELECT 1 FROM skills WHERE name = ?1)",
                [&found.name],
                |r| r.get(0),
            )?;
            if to.exists() && !known {
                bail!("{} is there already", to.display());
            }
            remove_folder(&to);
            Ok(fs::rename(&new, &to)?)
        });
        if copied.is_err() {
            remove_folder(&new);
        }
        copied?;
        self.conn().execute(
            "INSERT INTO skills(name, about, place, mark, careful, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(name) DO UPDATE SET about = excluded.about, place = excluded.place,
                 mark = excluded.mark, careful = excluded.careful, at = excluded.at",
            params![
                found.name,
                found.about,
                place,
                mark_of(&to)?,
                found.careful,
                now_ms()
            ],
        )?;
        Ok(())
    }

    /// Those that the model may use.
    fn usable_skills(&self) -> Result<Vec<Skill>> {
        let mut all = self.skills()?;
        all.retain(|s| s.on && !s.changed);
        Ok(all)
    }

    /// The tool of the agent, if there are skills: what it says, properties,
    /// required.
    pub(crate) fn skill_tool(&self) -> Result<Option<(String, Value, Value)>> {
        let all = self.usable_skills()?;
        if all.is_empty() {
            return Ok(None);
        }
        let mut about = String::from(
            "Instructions that the owner added for certain work. If one fits the task, read it \
             before you begin. `file` gives another file of it. There are:\n",
        );
        for skill in &all {
            let short: String = skill.about.chars().take(MAX_ABOUT).collect();
            let line = format!("- {}: {short}\n", skill.name);
            if about.len() + line.len() > MAX_LIST {
                about.push_str(&format!("- {}\n", skill.name));
            } else {
                about.push_str(&line);
            }
        }
        let properties = json!({ "name": { "type": "string" }, "file": { "type": "string" } });
        Ok(Some((about, properties, json!(["name"]))))
    }

    /// The agent reads a skill.
    pub(crate) fn at_skill(&self, input: &Value) -> Result<String> {
        let name = input["name"].as_str().unwrap_or_default();
        let all = self.usable_skills()?;
        let skill = all.iter().find(|s| s.name == name);
        let skill = skill.context("there is no such skill")?;
        let folder = self.skill_folder().join(&skill.name);
        let files = files_in(&folder)?;
        let wanted = input["file"].as_str().filter(|f| !f.is_empty());
        if let Some(wanted) = wanted {
            // Only what is listed: no way out of the folder.
            let file = files.iter().find(|p| p.as_path() == Path::new(wanted));
            return read_text(&folder.join(file.context("there is no such file in it")?));
        }
        let mut told = format!("Folder: {}\n", folder.display());
        let others: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
        if others.len() > 1 {
            told.push_str(&format!("Files: {}\n", others.join(", ")));
        }
        let text = read_text(&folder.join(FILE))?;
        Ok(format!("{told}\n{}", parse_frontmatter(&text).body))
    }
}

impl Acts {
    /// Add the skills at a place: a folder or ZIP file of this server, or a
    /// git address. If there are more than one and `names` is none, nothing
    /// is added and the owner chooses from what is given back.
    pub fn add_skills(&self, place: &str, names: Option<&[String]>) -> Result<(usize, Vec<Found>)> {
        let work = tempfile::TempDir::new_in(self.store.work_dir())?;
        let folder = self.fetch_folder(place, work.path())?;
        let mut found = find_in(&folder)?;
        if found.is_empty() {
            bail!("there is no {FILE} there");
        }
        if found.len() > 1 && names.is_none() {
            return Ok((0, found));
        }
        if let Some(names) = names {
            found.retain(|f| names.contains(&f.name));
        }
        for one in &found {
            self.store.enter_skill(one, place)?;
        }
        Ok((found.len(), found))
    }

    /// The folder at a place; what has to be fetched or unpacked goes to `work`.
    pub(crate) fn fetch_folder(&self, place: &str, work: &Path) -> Result<PathBuf> {
        Ok(if place.starts_with("https://") {
            self.clone_from(place, work)?;
            work.join("it")
        } else {
            let path = self.files.real(Path::new(place));
            let path = path.map_err(|e| anyhow::anyhow!("{place}: {}", e.code()))?;
            if path.is_dir() {
                path
            } else if unpack::is_zip(&path) {
                let to = work.join("it");
                let mut left = MAX_BYTES * 5;
                unpack::each_file(&path, |name, data| {
                    let there = to.join(name);
                    fs::create_dir_all(there.parent().context("no folder")?)?;
                    let mut file = fs::File::create_new(there)?;
                    left -= std::io::copy(&mut data.take(left), &mut file)?;
                    if left == 0 {
                        bail!("this is too large");
                    }
                    Ok(())
                })?;
                to
            } else {
                bail!("this is no folder and no ZIP file");
            }
        })
    }

    /// Git runs shut in: a repository of strangers is read by it.
    fn clone_from(&self, address: &str, to: &Path) -> Result<()> {
        let address = cortex_link::fetch::clean(address)?;
        if cortex_link::fetch::is_local(&address) || address.as_str().contains('\'') {
            bail!("this address cannot be used");
        }
        let landing = self.landing.get().and_then(Weak::upgrade);
        let landing = landing.context("the server is not ready")?;
        let own_processes = match landing.shelter() {
            Ok(own) => own,
            Err(why) => bail!("git cannot be shut in on this system ({why})"),
        };
        let id = new_id()?;
        let order = Order {
            id: &id,
            script: &format!(
                "git -c core.symlinks=false clone --quiet --depth 1 -- '{address}' it"
            ),
            seconds: GIT_SECONDS,
            folder: to,
            hidden: &landing.hidden(),
        };
        let shelter = Shelter {
            writes: &[to],
            reads: &[],
            home: to,
            network: true,
            own_processes,
        };
        let (said, code) = landing.shut_in(&order, &shelter, &|_| true)?;
        if code != 0 {
            bail!("git could not get it: {}", one_line(&said));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_names_of_folders() {
        assert_eq!(folder_name("Çay Demleme/../x"), "çay-demleme----x");
        assert_eq!(folder_name("../.."), "");
    }
}

//! The entry in the application menu, for who unpacked an archive. A package
//! brings its own.

use std::io::{Error, Result};
use std::path::{Path, PathBuf};

const PICTURE: &[u8] = include_bytes!("../../gui/icons/128x128.png");

pub fn entry(program: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Cortex\n\
         Comment=Memory of your projects, and your own server\n\
         Comment[tr]=Projelerinizin hafızası ve kendi sunucunuz\n\
         Exec={program}\n\
         Icon=cortex\n\
         Terminal=false\n\
         Categories=Development;\n"
    )
}

/// The entry and its picture, below the folder of this user's programs.
fn files(data: &Path) -> [PathBuf; 2] {
    [
        data.join("applications/cortex.desktop"),
        data.join("icons/hicolor/128x128/apps/cortex.png"),
    ]
}

fn data() -> Result<PathBuf> {
    let own = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let usual = || Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share"));
    let data = own.filter(|p| p.is_absolute()).or_else(usual);
    data.ok_or_else(|| Error::other("the home folder is not known"))
}

pub fn add() -> Result<String> {
    add_to(&data()?, &std::env::current_exe()?)
}

fn add_to(data: &Path, program: &Path) -> Result<String> {
    let path = program.to_str().unwrap_or_default();
    // An entry reads these in its own way; an unusual path is not guessed.
    if path.is_empty()
        || path.contains(['"', '\\', '%', '$', '`'])
        || path.contains(char::is_control)
    {
        let why = "move the program to a folder without special characters";
        return Err(Error::other(why));
    }
    let [menu, picture] = files(data);
    let entry = entry(&format!("\"{path}\""));
    for (file, content) in [(&picture, PICTURE), (&menu, entry.as_bytes())] {
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(file, content)?;
    }
    Ok(format!("menu entry: {}", menu.display()))
}

pub fn remove() -> Result<String> {
    remove_from(&data()?)
}

fn remove_from(data: &Path) -> Result<String> {
    for file in files(data) {
        match std::fs::remove_file(file) {
            Err(why) if why.kind() != std::io::ErrorKind::NotFound => return Err(why),
            _ => {}
        }
    }
    Ok("the menu entry is removed; the program and its data stay".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_comes_and_goes() {
        let data = tempfile::tempdir().unwrap();
        add_to(data.path(), Path::new("/opt/my cortex/cortex-app")).unwrap();
        let [menu, picture] = files(data.path());
        let text = std::fs::read_to_string(&menu).unwrap();
        assert!(text.contains("Exec=\"/opt/my cortex/cortex-app\"\n"));
        assert!(picture.is_file());
        assert!(add_to(data.path(), Path::new("/opt/50%/cortex-app")).is_err());
        remove_from(data.path()).unwrap();
        assert!(!menu.exists() && !picture.exists());
        remove_from(data.path()).unwrap();
    }
}

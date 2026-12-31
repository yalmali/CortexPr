//! Whether a folder lies on an encrypted disk. Cortex does not encrypt its
//! database itself: a key next to it, readable by the same user, protects
//! nothing that the encryption of the disk does not protect better.

use std::path::Path;

/// `None` when it cannot be told, as on other systems than Linux.
pub fn is_encrypted(folder: &Path) -> Option<bool> {
    let mounts = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
    let folder = crate::config::canonicalize_path(folder).ok()?;
    let source = source_of(&mounts, &folder)?;
    let device = std::fs::canonicalize(source).ok()?;
    below(
        Path::new("/sys/class/block"),
        device.file_name()?.to_str()?,
        0,
    )
}

/// The device of the innermost mount that holds `folder`.
fn source_of(mounts: &str, folder: &Path) -> Option<String> {
    let mut found: Option<(usize, String)> = None;
    for line in mounts.lines() {
        let Some((left, right)) = line.split_once(" - ") else {
            continue;
        };
        let place = left.split(' ').nth(4)?.replace("\\040", " ");
        let source = right.split(' ').nth(1)?;
        let depth = Path::new(&place).components().count();
        // A later mount on the same place covers the earlier one.
        if folder.starts_with(&place) && found.as_ref().is_none_or(|(d, _)| depth >= *d) {
            found = Some((depth, source.to_string()));
        }
    }
    let source = found?.1;
    source.starts_with("/dev/").then_some(source)
}

/// A volume may lie on others: LVM on LUKS, for example.
fn below(blocks: &Path, name: &str, depth: usize) -> Option<bool> {
    let block = blocks.join(name);
    if depth > 8 || !block.exists() {
        return None;
    }
    let kind = std::fs::read_to_string(block.join("dm/uuid")).unwrap_or_default();
    if kind.starts_with("CRYPT-") {
        return Some(true);
    }
    let parts: Vec<_> = std::fs::read_dir(block.join("slaves"))
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    let mut all = !parts.is_empty();
    for part in parts {
        all &= below(blocks, part.file_name().to_str()?, depth + 1)?;
    }
    Some(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_innermost_mount_counts() {
        let mounts = "\
            21 1 0:20 / / rw - ext4 /dev/sda1 rw\n\
            22 21 0:21 /@home /home rw shared:1 - btrfs /dev/mapper/home rw\n\
            23 21 0:22 / /tmp rw - tmpfs tmpfs rw\n";
        let source = |folder: &str| source_of(mounts, Path::new(folder));
        assert_eq!(source("/home/a/data").as_deref(), Some("/dev/mapper/home"));
        assert_eq!(source("/homework").as_deref(), Some("/dev/sda1"));
        assert_eq!(source("/tmp/a"), None);
    }

    #[test]
    fn a_volume_on_an_encrypted_one_is_encrypted() {
        let dir = tempfile::tempdir().unwrap();
        let volume = |name: &str, uuid: &str, on: &[&str]| {
            let block = dir.path().join(name);
            std::fs::create_dir_all(block.join("dm")).unwrap();
            std::fs::write(block.join("dm/uuid"), uuid).unwrap();
            for one in on {
                std::fs::create_dir_all(block.join("slaves").join(one)).unwrap();
            }
        };
        volume("sda1", "", &[]);
        volume("dm-0", "CRYPT-LUKS2-1", &["sda1"]);
        volume("dm-1", "LVM-1", &["dm-0"]);
        volume("dm-2", "LVM-2", &["dm-0", "sda1"]);
        let encrypted = |name| below(dir.path(), name, 0);
        assert_eq!(encrypted("dm-1"), Some(true));
        assert_eq!(encrypted("dm-2"), Some(false), "a part of it is open");
        assert_eq!(encrypted("sda1"), Some(false));
        assert_eq!(encrypted("gone"), None);
    }
}

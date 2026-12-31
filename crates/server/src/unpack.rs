//! Reading ZIP files that came from somewhere else.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{Context, Result, bail};
use flate2::read::DeflateDecoder;
use rawzip::{CompressionMethod, RECOMMENDED_BUFFER_SIZE, ZipArchive};

/// Something small can become endless; nothing that is read here is so large.
const MAX_WHOLE: u64 = 20 * 1024 * 1024 * 1024;
const MAX_FILES: usize = 100_000;

/// Whether the content, not the name, is that of a ZIP file.
pub fn is_zip(path: &Path) -> bool {
    let mut start = [0; 4];
    File::open(path).is_ok_and(|mut f| f.read_exact(&mut start).is_ok()) && &start == b"PK\x03\x04"
}

/// Every file in there with its path, which has no `..` and no `/` in front.
/// Links are left out.
pub fn each_file(
    path: &Path,
    mut work: impl FnMut(&str, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    let file = File::open(path)?;
    let mut buffer = vec![0; RECOMMENDED_BUFFER_SIZE];
    let archive = ZipArchive::from_file(file, &mut buffer).context("this is no whole ZIP file")?;
    let mut found = Vec::new();
    let mut entries = archive.entries(&mut buffer);
    while let Some(entry) = entries.next_entry()? {
        if entry.is_dir() || entry.mode().is_symlink() {
            continue;
        }
        let name = entry.file_path();
        let Ok(name) = name.try_normalize() else {
            continue;
        };
        found.push((
            name.as_ref().to_string(),
            entry.wayfinder(),
            entry.compression_method(),
        ));
        if found.len() > MAX_FILES {
            bail!("there are too many files in it");
        }
    }
    let mut left = MAX_WHOLE;
    for (name, place, method) in found {
        let entry = archive.get_entry(place)?;
        let reader = entry.reader();
        let mut reader: Box<dyn Read + '_> = match method {
            CompressionMethod::STORE => Box::new(reader),
            CompressionMethod::DEFLATE => Box::new(DeflateDecoder::new(reader)),
            _ => bail!("{name} is packed in a way that is not known here"),
        };
        let mut limited = (&mut reader).take(left);
        work(&name, &mut limited)?;
        left = limited.limit();
        if left == 0 {
            bail!("it is too large when it is unpacked");
        }
    }
    Ok(())
}

/// The first bytes of a file, which is at its beginning again afterwards.
pub fn beginning(file: &mut File) -> Result<Vec<u8>> {
    let mut start = Vec::new();
    file.by_ref().take(1024).read_to_end(&mut start)?;
    file.seek(SeekFrom::Start(0))?;
    Ok(start)
}

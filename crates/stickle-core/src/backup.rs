use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use jiff::civil::Date;

use crate::fsutil::{create_private_dir, write_atomic};

/// How many daily copies to keep.
const KEEP: usize = 14;

type Files = BTreeMap<OsString, Vec<u8>>;

/// Copies the notes to a folder named after today, once a day. Does nothing
/// when there are no notes or none changed since the last copy, so an idle or
/// emptied notes folder never pushes out older copies.
pub fn run(notes: &Path, backups: &Path, today: Date) -> io::Result<Option<PathBuf>> {
    let target = backups.join(today.to_string());
    let current = read_notes(notes)?;
    if current.is_empty() || target.exists() {
        return Ok(None);
    }
    let previous = dated_folders(backups)?;
    if let Some(latest) = previous.last()
        && read_notes(latest)? == current
    {
        return Ok(None);
    }

    let tmp = backups.join(format!(".{today}.tmp"));
    if tmp.exists() {
        fs::remove_dir_all(&tmp)?;
    }
    create_private_dir(&tmp)?;
    for (name, contents) in &current {
        write_atomic(&tmp.join(name), contents)?;
    }
    fs::rename(&tmp, &target)?;

    let all = dated_folders(backups)?;
    for old in &all[..all.len().saturating_sub(KEEP)] {
        fs::remove_dir_all(old)?;
    }
    Ok(Some(target))
}

fn read_notes(dir: &Path) -> io::Result<Files> {
    let mut files = Files::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if let Some(name) = path.file_name()
            && !name.to_string_lossy().starts_with('.')
            && path.extension().is_some_and(|ext| ext == "md")
            && path.is_file()
        {
            files.insert(name.to_owned(), fs::read(&path)?);
        }
    }
    Ok(files)
}

/// Folders named like 2026-12-24, oldest first. Anything else is not ours.
fn dated_folders(backups: &Path) -> io::Result<Vec<PathBuf>> {
    let mut folders = Vec::new();
    for entry in fs::read_dir(backups)? {
        let entry = entry?;
        let is_date = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.parse::<Date>().is_ok());
        if is_date && entry.file_type()?.is_dir() {
            folders.push(entry.path());
        }
    }
    folders.sort();
    Ok(folders)
}

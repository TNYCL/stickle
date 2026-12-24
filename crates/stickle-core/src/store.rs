use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use jiff::{SignedDuration, Timestamp, ZonedDateTime};

use crate::fsutil::{create_private_dir, read_optional, remove_if_exists, write_atomic};
use crate::{Color, Note, NoteId, backup};

const TRASH_DAYS: i64 = 30;

/// The notes folder: one Markdown file per note, next to a trash folder and
/// daily backups.
///
/// The rule throughout is that text a person wrote is never dropped silently.
/// Files are replaced atomically, a file that another program changed is set
/// aside before it is overwritten, and files that cannot be read are left alone.
pub struct Store {
    notes_dir: PathBuf,
    trash_dir: PathBuf,
    backups_dir: PathBuf,
    entries: BTreeMap<NoteId, Entry>,
}

struct Entry {
    note: Note,
    /// The file as last read or written; None before the first write.
    on_disk: Option<String>,
    /// The note has changes that are not in the file.
    dirty: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Saved {
    Unchanged,
    Written,
    /// Written, but another program had changed the file. Its version is now
    /// the note given here.
    Conflict(NoteId),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Added(NoteId),
    Updated(NoteId),
    Removed(NoteId),
}

impl Store {
    pub fn open(data_dir: &Path) -> io::Result<Store> {
        let mut store = Store {
            notes_dir: data_dir.join("notes"),
            trash_dir: data_dir.join("trash"),
            backups_dir: data_dir.join("backups"),
            entries: BTreeMap::new(),
        };
        for dir in [&store.notes_dir, &store.trash_dir, &store.backups_dir] {
            create_private_dir(dir)?;
        }
        for (id, raw, time) in read_notes(&store.notes_dir)? {
            store.insert_from_disk(id, raw, time);
        }
        Ok(store)
    }

    pub fn notes_dir(&self) -> &Path {
        &self.notes_dir
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, id: &NoteId) -> Option<&Note> {
        self.entries.get(id).map(|entry| &entry.note)
    }

    /// Notes with text in them, last changed first.
    pub fn recent(&self) -> Vec<&Note> {
        let notes = self.entries.values().map(|entry| &entry.note);
        let mut notes: Vec<_> = notes.filter(|note| !note.is_blank()).collect();
        notes.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.id.cmp(&a.id)));
        notes
    }

    /// Starts a note. Its file appears once it has text.
    pub fn create(&mut self, color: Color) -> NoteId {
        let id = self.free_note_id(&ZonedDateTime::now().strftime("%Y-%m-%d-%H%M%S").to_string());
        let note = Note::new(id.clone(), color, now());
        self.entries.insert(
            id.clone(),
            Entry {
                note,
                on_disk: None,
                dirty: true,
            },
        );
        id
    }

    /// Changes a note and writes it. After an error the change is still in
    /// memory, and the next edit, even an empty one, tries again.
    pub fn edit(&mut self, id: &NoteId, change: impl FnOnce(&mut Note)) -> io::Result<Saved> {
        let entry = self.entries.get_mut(id).ok_or_else(|| missing(id))?;
        let before = entry.note.clone();
        change(&mut entry.note);
        if entry.note != before {
            entry.note.modified = now();
            entry.dirty = true;
        }
        let never_had_text = entry.on_disk.is_none() && entry.note.is_blank();
        if !entry.dirty || never_had_text {
            return Ok(Saved::Unchanged);
        }

        let raw = entry.note.serialize();
        let conflict = self.set_aside_foreign_version(id)?;
        write_atomic(&self.note_path(id), raw.as_bytes())?;
        if let Some(entry) = self.entries.get_mut(id) {
            entry.on_disk = Some(raw);
            entry.dirty = false;
        }
        Ok(conflict.map_or(Saved::Written, Saved::Conflict))
    }

    /// Removes a note that has no text. Returns whether it did.
    pub fn discard_if_blank(&mut self, id: &NoteId) -> io::Result<bool> {
        let Some(entry) = self.entries.get(id) else {
            return Ok(false);
        };
        if !entry.note.is_blank() {
            return Ok(false);
        }
        if let Some(known) = &entry.on_disk {
            let path = self.note_path(id);
            let disk = read_optional(&path)?;
            let unchanged = disk.is_none_or(|bytes| bytes == known.as_bytes());
            if entry.dirty || !unchanged {
                return Ok(false);
            }
            remove_if_exists(&path)?;
        }
        self.entries.remove(id);
        Ok(true)
    }

    pub fn trash(&mut self, id: &NoteId) -> io::Result<()> {
        let mut note = self.get(id).ok_or_else(|| missing(id))?.clone();
        if !note.is_blank() {
            self.set_aside_foreign_version(id)?;
            note.trashed = Some(now());
            let trash_id = free_id(&id.to_string(), |id| self.trash_path(id).exists());
            write_atomic(&self.trash_path(&trash_id), note.serialize().as_bytes())?;
        }
        remove_if_exists(&self.note_path(id))?;
        self.entries.remove(id);
        Ok(())
    }

    /// Notes in the trash, last deleted first.
    pub fn trashed(&self) -> io::Result<Vec<Note>> {
        let files = read_notes(&self.trash_dir)?.into_iter();
        let mut notes: Vec<_> = files
            .map(|(id, raw, time)| Note::parse(id, &raw, time))
            .collect();
        notes.sort_by(|a, b| b.trashed.cmp(&a.trashed).then_with(|| b.id.cmp(&a.id)));
        Ok(notes)
    }

    /// Takes a note out of the trash. Its id changes if the old one is in use.
    pub fn restore(&mut self, trash_id: &NoteId) -> io::Result<NoteId> {
        let path = self.trash_path(trash_id);
        let raw = fs::read_to_string(&path)?;
        let id = self.free_note_id(&trash_id.to_string());
        let mut note = Note::parse(id.clone(), &raw, now());
        note.trashed = None;
        let raw = note.serialize();
        write_atomic(&self.note_path(&id), raw.as_bytes())?;
        self.entries.insert(
            id.clone(),
            Entry {
                note,
                on_disk: Some(raw),
                dirty: false,
            },
        );
        remove_if_exists(&path)?;
        Ok(id)
    }

    pub fn delete_forever(&mut self, trash_id: &NoteId) -> io::Result<()> {
        remove_if_exists(&self.trash_path(trash_id))
    }

    /// Deletes notes that have been in the trash for 30 days. One without a
    /// readable date stays.
    pub fn purge_trash(&mut self, now: Timestamp) -> io::Result<()> {
        for note in self.trashed()? {
            let age = note.trashed.map(|trashed| now.duration_since(trashed));
            if age.is_some_and(|age| age >= SignedDuration::from_hours(24 * TRASH_DAYS)) {
                self.delete_forever(&note.id)?;
            }
        }
        Ok(())
    }

    /// Makes today's backup if there is none yet. Returns where it is.
    pub fn back_up(&self, today: jiff::civil::Date) -> io::Result<Option<PathBuf>> {
        backup::run(&self.notes_dir, &self.backups_dir, today)
    }

    /// Picks up changes that other programs made to the folder. Notes for which
    /// is_busy is true have unsaved text; they are skipped, and their next save
    /// deals with the conflict.
    pub fn rescan(&mut self, is_busy: impl Fn(&NoteId) -> bool) -> io::Result<Vec<Change>> {
        let mut changes = Vec::new();
        for (id, raw, time) in read_notes(&self.notes_dir)? {
            let known = self.entries.get(&id);
            if is_busy(&id) || known.is_some_and(|entry| entry.dirty) {
                continue;
            }
            match known {
                Some(entry) if entry.on_disk.as_ref() == Some(&raw) => continue,
                Some(_) => changes.push(Change::Updated(id.clone())),
                None => changes.push(Change::Added(id.clone())),
            }
            self.insert_from_disk(id, raw, time);
        }

        let mut gone = Vec::new();
        for (id, entry) in &self.entries {
            let was_saved = entry.on_disk.is_some() && !entry.dirty;
            if was_saved && !is_busy(id) && !self.note_path(id).try_exists()? {
                gone.push(id.clone());
            }
        }
        for id in gone {
            self.entries.remove(&id);
            changes.push(Change::Removed(id));
        }
        Ok(changes)
    }

    /// If the file is not what this store last saw, copies it to a new note.
    fn set_aside_foreign_version(&mut self, id: &NoteId) -> io::Result<Option<NoteId>> {
        let Some(disk) = read_optional(&self.note_path(id))? else {
            return Ok(None);
        };
        let known = self
            .entries
            .get(id)
            .and_then(|entry| entry.on_disk.as_ref());
        if known.is_some_and(|known| known.as_bytes() == disk) {
            return Ok(None);
        }
        let copy_id = self.free_note_id(&format!("{id}-conflict"));
        write_atomic(&self.note_path(&copy_id), &disk)?;
        if let Ok(raw) = String::from_utf8(disk) {
            self.insert_from_disk(copy_id.clone(), raw, now());
        }
        Ok(Some(copy_id))
    }

    fn insert_from_disk(&mut self, id: NoteId, raw: String, time: Timestamp) {
        let note = Note::parse(id.clone(), &raw, time);
        self.entries.insert(
            id,
            Entry {
                note,
                on_disk: Some(raw),
                dirty: false,
            },
        );
    }

    fn free_note_id(&self, base: &str) -> NoteId {
        free_id(base, |id| {
            self.entries.contains_key(id) || self.note_path(id).exists()
        })
    }

    fn note_path(&self, id: &NoteId) -> PathBuf {
        self.notes_dir.join(id.file_name())
    }

    fn trash_path(&self, id: &NoteId) -> PathBuf {
        self.trash_dir.join(id.file_name())
    }
}

/// The first of base, base-2, base-3... that is not taken.
fn free_id(base: &str, taken: impl Fn(&NoteId) -> bool) -> NoteId {
    let names = std::iter::once(base.to_owned()).chain((2..).map(|n| format!("{base}-{n}")));
    names
        .filter_map(NoteId::new)
        .find(|id| !taken(id))
        .expect("the names never run out")
}

/// Every readable note in a folder. Files that are not text or cannot be read
/// are skipped, not treated as empty.
fn read_notes(dir: &Path) -> io::Result<Vec<(NoteId, String, Timestamp)>> {
    let mut notes = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "md") {
            continue;
        }
        let Some(id) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(NoteId::new)
        else {
            continue;
        };
        if let Ok(raw) = fs::read_to_string(&path) {
            let time = fs::metadata(&path).and_then(|meta| meta.modified());
            let time = time.unwrap_or_else(|_| SystemTime::now());
            notes.push((
                id,
                raw,
                Timestamp::try_from(time).map_or_else(|_| now(), whole_seconds),
            ));
        }
    }
    Ok(notes)
}

fn now() -> Timestamp {
    whole_seconds(Timestamp::now())
}

fn whole_seconds(time: Timestamp) -> Timestamp {
    Timestamp::from_second(time.as_second()).unwrap_or(time)
}

fn missing(id: &NoteId) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("no note {id}"))
}

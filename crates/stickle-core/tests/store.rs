//! What must hold so that nobody loses a note.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use jiff::civil::date;
use jiff::{SignedDuration, Timestamp};
use stickle_core::{Change, Color, NoteId, Saved, Store};
use tempfile::TempDir;

fn setup() -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    (dir, store)
}

fn add(store: &mut Store, body: &str) -> NoteId {
    let id = store.create(Color::Yellow);
    assert_eq!(write(store, &id, body), Saved::Written);
    id
}

fn write(store: &mut Store, id: &NoteId, body: &str) -> Saved {
    store.edit(id, |note| note.body = body.to_owned()).unwrap()
}

fn path(dir: &TempDir, id: &NoteId) -> PathBuf {
    dir.path().join(format!("notes/{id}.md"))
}

fn files(dir: &Path) -> Vec<String> {
    let entries = fs::read_dir(dir).unwrap();
    let mut names: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn bodies(store: &Store) -> Vec<String> {
    let mut bodies: Vec<_> = store
        .recent()
        .iter()
        .map(|note| note.body.clone())
        .collect();
    bodies.sort();
    bodies
}

#[test]
fn notes_are_there_after_a_restart() {
    let (dir, mut store) = setup();
    let id = add(&mut store, "- [ ] milk\n\nlast line\n");
    store
        .edit(&id, |note| (note.color, note.font_size) = (Color::Blue, 20))
        .unwrap();

    let reopened = Store::open(dir.path()).unwrap();
    assert_eq!(reopened.get(&id), store.get(&id));
    assert_eq!(reopened.get(&id).unwrap().color, Color::Blue);
}

#[test]
fn a_failed_save_keeps_the_old_file_and_can_be_retried() {
    let (dir, mut store) = setup();
    let id = add(&mut store, "old");
    let notes = dir.path().join("notes");

    fs::set_permissions(&notes, fs::Permissions::from_mode(0o500)).unwrap();
    let failed = store.edit(&id, |note| note.body = "new".into());
    fs::set_permissions(&notes, fs::Permissions::from_mode(0o700)).unwrap();

    assert!(failed.is_err());
    assert!(
        fs::read_to_string(path(&dir, &id))
            .unwrap()
            .ends_with("\nold\n")
    );
    assert_eq!(store.edit(&id, |_| ()).unwrap(), Saved::Written);
    assert_eq!(
        Store::open(dir.path()).unwrap().get(&id).unwrap().body,
        "new"
    );
    assert_eq!(files(&notes).len(), 1);
}

#[test]
fn an_interrupted_write_is_ignored() {
    let (dir, mut store) = setup();
    let id = add(&mut store, "whole");
    fs::write(dir.path().join(format!("notes/.{id}.md.tmp")), "ha").unwrap();
    assert_eq!(bodies(&Store::open(dir.path()).unwrap()), ["whole"]);
    write(&mut store, &id, "still whole");
    assert_eq!(files(&dir.path().join("notes")).len(), 1);
}

#[test]
fn saving_over_someone_elses_edit_keeps_both() {
    let (dir, mut store) = setup();
    let id = add(&mut store, "mine");
    fs::write(path(&dir, &id), "theirs").unwrap();

    let Saved::Conflict(copy) = write(&mut store, &id, "mine, edited") else {
        panic!("the conflict went unnoticed");
    };
    assert_eq!(store.get(&copy).unwrap().body, "theirs");
    assert_eq!(
        bodies(&Store::open(dir.path()).unwrap()),
        ["mine, edited", "theirs"]
    );
    assert_eq!(write(&mut store, &id, "again"), Saved::Written);
}

#[test]
fn trashing_over_someone_elses_edit_keeps_theirs() {
    let (dir, mut store) = setup();
    let id = add(&mut store, "mine");
    fs::write(path(&dir, &id), "theirs").unwrap();
    store.trash(&id).unwrap();
    assert_eq!(bodies(&store), ["theirs"]);
    assert_eq!(store.trashed().unwrap()[0].body, "mine");
}

#[test]
fn a_note_deleted_elsewhere_comes_back_when_saved() {
    let (dir, mut store) = setup();
    let id = add(&mut store, "a");
    fs::remove_file(path(&dir, &id)).unwrap();
    assert_eq!(write(&mut store, &id, "b"), Saved::Written);
    assert!(path(&dir, &id).exists());
}

#[test]
fn trash_and_restore() {
    let (dir, mut store) = setup();
    let id = add(&mut store, "keep me");
    store.trash(&id).unwrap();
    assert!(store.is_empty());
    assert!(files(&dir.path().join("notes")).is_empty());

    let trashed = store.trashed().unwrap();
    assert_eq!(trashed[0].body, "keep me");
    let restored = store.restore(&trashed[0].id).unwrap();
    assert_eq!(restored, id);
    assert_eq!(store.get(&id).unwrap().trashed, None);
    assert!(store.trashed().unwrap().is_empty());
    assert_eq!(bodies(&Store::open(dir.path()).unwrap()), ["keep me"]);
}

#[test]
fn restoring_never_overwrites() {
    let (dir, mut store) = setup();
    let id = add(&mut store, "first");
    store.trash(&id).unwrap();
    fs::write(path(&dir, &id), "second").unwrap();
    store.rescan(|_| false).unwrap();
    assert_ne!(store.restore(&id).unwrap(), id);
    assert_eq!(bodies(&store), ["first", "second"]);

    store.trash(&id).unwrap();
    fs::write(path(&dir, &id), "third").unwrap();
    store.rescan(|_| false).unwrap();
    store.trash(&id).unwrap();
    assert_eq!(store.trashed().unwrap().len(), 2);
}

#[test]
fn trash_is_emptied_after_thirty_days() {
    let (dir, mut store) = setup();
    let id = add(&mut store, "bye");
    store.trash(&id).unwrap();
    fs::write(dir.path().join("trash/undated.md"), "no date").unwrap();

    let days = |n: i64| Timestamp::now() + SignedDuration::from_hours(24 * n);
    store.purge_trash(days(29)).unwrap();
    assert_eq!(store.trashed().unwrap().len(), 2);
    store.purge_trash(days(31)).unwrap();
    let left = store.trashed().unwrap();
    assert_eq!((left.len(), left[0].body.as_str()), (1, "no date"));
}

#[test]
fn blank_notes_leave_nothing_behind() {
    let (dir, mut store) = setup();
    let id = store.create(Color::Pink);
    assert_eq!(write(&mut store, &id, "  \n"), Saved::Unchanged);
    assert!(store.discard_if_blank(&id).unwrap());

    let id = add(&mut store, "x");
    assert!(!store.discard_if_blank(&id).unwrap());
    write(&mut store, &id, "");
    fs::write(path(&dir, &id), "typed elsewhere").unwrap();
    assert!(!store.discard_if_blank(&id).unwrap());
    store.rescan(|_| false).unwrap();
    write(&mut store, &id, "");
    assert!(store.discard_if_blank(&id).unwrap());
    assert!(files(&dir.path().join("notes")).is_empty());
}

#[test]
fn notes_made_in_the_same_second_are_separate() {
    let (dir, mut store) = setup();
    for body in ["a", "b", "c"] {
        add(&mut store, body);
    }
    assert_eq!(bodies(&Store::open(dir.path()).unwrap()), ["a", "b", "c"]);
}

#[test]
fn rescan_sees_other_programs() {
    let (dir, mut store) = setup();
    let (kept, busy) = (add(&mut store, "kept"), add(&mut store, "busy"));
    let removed = add(&mut store, "removed");
    let unsaved = store.create(Color::Gray);
    assert!(store.rescan(|_| false).unwrap().is_empty());

    fs::write(path(&dir, &kept), "changed").unwrap();
    fs::write(path(&dir, &busy), "changed too").unwrap();
    fs::remove_file(path(&dir, &removed)).unwrap();
    fs::write(dir.path().join("notes/dropped in.md"), "hello").unwrap();
    let changes = store.rescan(|id| *id == busy).unwrap();
    assert_eq!(changes.len(), 3);
    assert!(changes.contains(&Change::Updated(kept)));
    assert!(changes.contains(&Change::Removed(removed)));
    assert!(changes.contains(&Change::Added(NoteId::new("dropped in").unwrap())));
    assert!(store.get(&unsaved).is_some());
    assert!(matches!(
        write(&mut store, &busy, "busy, edited"),
        Saved::Conflict(_)
    ));
}

#[test]
fn files_that_are_not_text_are_left_alone() {
    let (dir, store) = setup();
    let odd = dir.path().join("notes/odd.md");
    fs::write(&odd, [0xff, 0xfe, 0x00]).unwrap();
    drop(store);
    let mut store = Store::open(dir.path()).unwrap();
    assert!(store.is_empty());
    assert!(store.rescan(|_| false).unwrap().is_empty());
    assert_eq!(fs::read(&odd).unwrap(), [0xff, 0xfe, 0x00]);
}

#[test]
fn backs_up_once_a_day_and_keeps_two_weeks() {
    let (dir, mut store) = setup();
    let backups = dir.path().join("backups");
    let start = date(2026, 1, 1);
    let day = |n: i64| {
        start
            .checked_add(SignedDuration::from_hours(24 * n))
            .unwrap()
    };

    assert_eq!(store.back_up(start).unwrap(), None, "nothing to back up");
    let id = add(&mut store, "day 0");
    let first = store.back_up(start).unwrap().unwrap();
    assert!(
        fs::read_to_string(first.join(format!("{id}.md")))
            .unwrap()
            .contains("day 0")
    );
    write(&mut store, &id, "later that day");
    assert_eq!(store.back_up(start).unwrap(), None, "one a day");

    for n in 1..=20 {
        write(&mut store, &id, &format!("day {n}"));
        assert!(store.back_up(day(n)).unwrap().is_some());
    }
    assert_eq!(files(&backups).len(), 14);
    assert_eq!(files(&backups)[0], "2026-01-08");

    assert_eq!(store.back_up(day(21)).unwrap(), None, "nothing changed");
    store.trash(&id).unwrap();
    assert_eq!(store.back_up(day(22)).unwrap(), None, "no notes left");
    assert_eq!(files(&backups).len(), 14, "old copies stay");
}

#[test]
fn only_the_user_can_read_notes() {
    let (dir, mut store) = setup();
    let id = add(&mut store, "secret");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path(&dir, &id)), 0o600);
    assert_eq!(mode(&dir.path().join("notes")), 0o700);
}

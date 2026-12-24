# Stickle

Sticky notes for the Linux desktop, written in Rust with GTK 4 and libadwaita.

- Checklists, seven colors, light and dark style, adjustable text size
- All notes in one window, with search that ignores case and accents
- Notes that were open come back when Stickle starts
- Trash that keeps deleted notes for 30 days, and daily backups for two weeks

Stickle is in early development. Keeping notes on top of other windows and
remembering their position is not there yet.

## Your notes are plain files

Each note is a Markdown file in `~/.local/share/stickle/notes`, so you can read,
back up or sync them with other programs. Stickle picks up outside changes. If a
note was changed in both places, it keeps both versions.

## Build and run

You need a recent stable Rust, GTK 4.16 or later and libadwaita 1.6 or later.
On Ubuntu and Debian:

```sh
sudo apt install libgtk-4-dev libadwaita-1-dev
cargo run --release
```

`stickle --new` writes a new note and `stickle --list` shows all of them. Both also
work while Stickle is running.

## Keys

| Key | Action |
| --- | --- |
| Ctrl+N | New note |
| Ctrl+Shift+F | All notes |
| Ctrl+L | Turn lines into a checklist, or back |
| Ctrl+Enter | Check or uncheck an item |
| Ctrl++, Ctrl+−, Ctrl+0 | Text size |
| Ctrl+W | Close the note |
| Ctrl+Q | Quit |

## Code

- `crates/stickle-core` stores and searches notes. It has no GTK in it, and its tests
  cover the ways a note could get lost.
- `crates/stickle` is the app.

## License

GPL-3.0-or-later

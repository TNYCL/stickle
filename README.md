<img src="data/io.github.tnycl.Stickle.svg" width="96" alt="">

# Stickle

Sticky notes for the Linux desktop, written in Rust with GTK 4 and libadwaita.

![Three notes on a desktop, with the toolbar open over selected text](docs/screenshot.png)

- Select text for a toolbar: bold, italic, strikethrough, highlight, heading,
  checklist, or move it to a new note
- Checklists, light and dark style, adjustable text size
- Seven colors, and each new note gets a different one
- All notes in one window, with search that ignores case and accents
- Notes that were open come back when Stickle starts
- On GNOME, notes can stay on top of other windows and open where you left them
- Trash that keeps deleted notes for 30 days, and daily backups for two weeks

Stickle is in early development.

## Install

Stickle runs on Ubuntu 26.04 and Debian 13. It needs GTK 4.16 and libadwaita 1.6, so
Ubuntu 24.04 is too old. On amd64, add the apt repository and install it from there:

```sh
sudo curl -fsSLo /usr/share/keyrings/tnycl.gpg https://apt.tnycl.com/tnycl.gpg
echo "deb [arch=amd64 signed-by=/usr/share/keyrings/tnycl.gpg] https://apt.tnycl.com stable main" | sudo tee /etc/apt/sources.list.d/tnycl.list
sudo apt update
sudo apt install stickle
```

New versions then come with `sudo apt upgrade`.

Without the repository, download the `.deb` from
[Releases](https://github.com/TNYCL/stickle/releases), then run this in the folder
with the file:

```sh
sudo apt install ./stickle_0.1.1_amd64.deb
```

Stickle is then in your app menu. To remove it, run `sudo apt remove stickle`. Your
notes stay.

## Your notes are plain files

Each note is a Markdown file in `~/.local/share/stickle/notes`, so you can read,
back up or sync them with other programs. Stickle picks up outside changes. If a
note was changed in both places, it keeps both versions.

Formatting is saved as Markdown marks. Highlighted text is saved as `==text==`,
which some other programs show as it is.

## Build and run

You need a recent stable Rust, GTK 4.16 or later and libadwaita 1.6 or later.
On Ubuntu and Debian:

```sh
sudo apt install libgtk-4-dev libadwaita-1-dev
cargo run --release
```

`packaging/build-deb.sh` builds the `.deb` into `target`.

`stickle --new` writes a new note and `stickle --list` shows all of them. Both also
work while Stickle is running.

## The GNOME extension

On Wayland an app cannot keep its windows on top or choose where they open, so on
GNOME a small extension does it. It has been tested on GNOME 50. Without it Stickle
works the same, minus the pin button.

The `.deb` includes the extension but leaves it off. If you built Stickle yourself,
copy it first:

```sh
cp -r extension ~/.local/share/gnome-shell/extensions/stickle@tnycl.github.io
```

Log out and in, then run:

```sh
gnome-extensions enable stickle@tnycl.github.io
```

## Keys

| Key | Action |
| --- | --- |
| Ctrl+N | New note |
| Ctrl+Shift+F | All notes |
| Ctrl+B, Ctrl+I | Bold, italic |
| Ctrl+Shift+X, Ctrl+Shift+H | Strikethrough, highlight |
| Ctrl+L | Turn lines into a checklist, or back |
| Ctrl+Enter | Check or uncheck an item |
| Ctrl+P | Keep the note on top, or stop |
| Ctrl++, Ctrl+−, Ctrl+0 | Text size |
| Ctrl+W | Close the note |
| Ctrl+Q | Quit |

## Code

- `crates/stickle-core` stores and searches notes and turns Markdown into formatted
  text and back. It has no GTK in it, and its tests cover the ways a note could get
  lost.
- `crates/stickle` is the app.
- `data` has the icon and the app menu entry, and `packaging` builds the `.deb`.
- `extension` is the GNOME Shell extension. The app talks to it over D-Bus.

## License

GPL-3.0-or-later

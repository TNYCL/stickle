use std::fmt;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::checklist;

pub const MIN_FONT_SIZE: u32 = 8;
pub const MAX_FONT_SIZE: u32 = 40;
pub const DEFAULT_FONT_SIZE: u32 = 12;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Color {
    #[default]
    Yellow,
    Orange,
    Pink,
    Purple,
    Blue,
    Green,
    Gray,
}

impl Color {
    pub const ALL: [Color; 7] = [
        Color::Yellow,
        Color::Orange,
        Color::Pink,
        Color::Purple,
        Color::Blue,
        Color::Green,
        Color::Gray,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Color::Yellow => "yellow",
            Color::Orange => "orange",
            Color::Pink => "pink",
            Color::Purple => "purple",
            Color::Blue => "blue",
            Color::Green => "green",
            Color::Gray => "gray",
        }
    }

    pub fn from_name(name: &str) -> Option<Color> {
        Color::ALL.into_iter().find(|color| color.name() == name)
    }

    /// The color of a new note: never the last one again, and one that no open
    /// note has while there is such a color.
    pub fn for_new_note(last: Option<Color>, open: &[Color]) -> Color {
        // Steps of three put colors that look alike, as yellow and orange, apart.
        const STEP: usize = 3;
        let first = last.map_or(0, |last| last as usize + STEP);
        (0..Color::ALL.len())
            .map(|turn| Color::ALL[(first + turn * STEP) % Color::ALL.len()])
            .filter(|color| Some(*color) != last)
            .min_by_key(|color| open.iter().filter(|other| *other == color).count())
            .unwrap_or_default()
    }
}

/// A note's file name without the .md ending.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NoteId(String);

impl NoteId {
    /// None for names that are hidden or could point outside the notes folder.
    pub fn new(name: impl Into<String>) -> Option<NoteId> {
        let name = name.into();
        let valid = !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\0']);
        valid.then_some(NoteId(name))
    }

    pub(crate) fn file_name(&self) -> String {
        format!("{}.md", self.0)
    }
}

impl fmt::Display for NoteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub id: NoteId,
    pub color: Color,
    pub font_size: u32,
    pub created: Timestamp,
    pub modified: Timestamp,
    pub trashed: Option<Timestamp>,
    /// Markdown.
    pub body: String,
    /// Header lines written by other programs, kept as they were.
    extra: Vec<String>,
}

impl Note {
    pub(crate) fn new(id: NoteId, color: Color, now: Timestamp) -> Note {
        Note {
            id,
            color,
            font_size: DEFAULT_FONT_SIZE,
            created: now,
            modified: now,
            trashed: None,
            body: String::new(),
            extra: Vec::new(),
        }
    }

    /// Reads a Markdown file. One without a header is a valid note too, dated
    /// file_time.
    pub(crate) fn parse(id: NoteId, raw: &str, file_time: Timestamp) -> Note {
        let raw = raw.replace("\r\n", "\n");
        let (header, body) = split_header(&raw);
        let mut note = Note::new(id, Color::default(), file_time);
        note.body = body.strip_suffix('\n').unwrap_or(body).to_owned();
        for line in header.lines() {
            let (key, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.trim();
            match key {
                "color" => note.color = Color::from_name(value).unwrap_or_default(),
                "font_size" => {
                    let size = value.parse().unwrap_or(DEFAULT_FONT_SIZE);
                    note.font_size = size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
                }
                "created" => note.created = value.parse().unwrap_or(file_time),
                "modified" => note.modified = value.parse().unwrap_or(file_time),
                "trashed" => note.trashed = value.parse().ok(),
                _ => note.extra.push(line.to_owned()),
            }
        }
        note
    }

    pub(crate) fn serialize(&self) -> String {
        let mut out = format!(
            "---\ncolor: {}\nfont_size: {}\ncreated: {}\nmodified: {}\n",
            self.color.name(),
            self.font_size,
            self.created,
            self.modified
        );
        if let Some(trashed) = self.trashed {
            out.push_str(&format!("trashed: {trashed}\n"));
        }
        for line in &self.extra {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("---\n");
        out.push_str(&self.body);
        out.push('\n');
        out
    }

    pub fn is_blank(&self) -> bool {
        self.body.trim().is_empty()
    }
}

/// The first line with text in it, without list or heading marks, and the
/// lines after it as the editor shows them.
pub fn summary(markdown: &str) -> (String, String) {
    let display = checklist::to_display(markdown);
    let mut lines = display.lines();
    let title = lines
        .by_ref()
        .map(plain_text)
        .find(|text| !text.is_empty())
        .unwrap_or_default()
        .to_owned();
    let rest = lines.collect::<Vec<_>>().join("\n").trim().to_owned();
    (title, rest)
}

fn plain_text(line: &str) -> &str {
    let text = checklist::parse_line(line).map_or(line, |item| item.text);
    text.trim().trim_start_matches('#').trim_start()
}

/// Splits off a leading "---" block, if there is one and it looks like
/// key: value lines rather than text between two horizontal rules.
fn split_header(raw: &str) -> (&str, &str) {
    let none = ("", raw);
    let Some(rest) = raw.strip_prefix("---\n") else {
        return none;
    };
    let (header, body) = if let Some(body) = rest.strip_prefix("---\n") {
        ("", body)
    } else if let Some((header, body)) = rest.split_once("\n---\n") {
        (header, body)
    } else if let Some(header) = rest.strip_suffix("\n---") {
        (header, "")
    } else {
        return none;
    };
    let looks_like_header = header.lines().all(|line| {
        line.trim().is_empty() || line.starts_with([' ', '\t', '-', '#']) || line.contains(':')
    });
    if looks_like_header {
        (header, body)
    } else {
        none
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> NoteId {
        NoteId::new("n").unwrap()
    }

    fn parse(raw: &str) -> Note {
        Note::parse(id(), raw, Timestamp::UNIX_EPOCH)
    }

    #[test]
    fn any_body_survives_a_round_trip() {
        for body in [
            "",
            "\n",
            "a",
            "a\n",
            "\n\na\n\n",
            "---\nx: y\n---\n",
            "---",
            "İğdır 🗒\t",
        ] {
            let mut note = Note::new(id(), Color::Blue, Timestamp::UNIX_EPOCH);
            note.font_size = 20;
            note.trashed = Some(Timestamp::UNIX_EPOCH);
            note.body = body.to_owned();
            assert_eq!(parse(&note.serialize()), note, "body {body:?}");
        }
    }

    #[test]
    fn keeps_header_lines_it_does_not_know() {
        let note = parse("---\ntags:\n  - home\ncolor: pink\n---\nhi\n");
        assert_eq!((note.color, note.body.as_str()), (Color::Pink, "hi"));
        assert!(note.serialize().contains("\ntags:\n  - home\n---\nhi\n"));
    }

    #[test]
    fn plain_files_are_notes() {
        assert_eq!(parse("just text\n").body, "just text");
        assert_eq!(parse("---\nnever closed").body, "---\nnever closed");
        assert_eq!(
            parse("---\nsome prose\n---\nmore").body,
            "---\nsome prose\n---\nmore"
        );
        assert_eq!(parse("a\r\nb\r\n").body, "a\nb");
    }

    #[test]
    fn bad_values_fall_back() {
        let note = parse("---\ncolor: mauve\nfont_size: 900\ncreated: soon\n---\nx");
        assert_eq!((note.color, note.font_size), (Color::Yellow, MAX_FONT_SIZE));
        assert_eq!(note.created, Timestamp::UNIX_EPOCH);
    }

    #[test]
    fn new_notes_differ_in_color() {
        assert_eq!(Color::for_new_note(None, &[]), Color::Yellow);

        // Seven notes in a row get seven colors, and then it starts over.
        let mut colors = Vec::new();
        for _ in 0..14 {
            colors.push(Color::for_new_note(colors.last().copied(), &colors));
        }
        for color in Color::ALL {
            assert_eq!(
                colors[..7].iter().filter(|other| **other == color).count(),
                1
            );
        }
        assert!(colors.windows(2).all(|pair| pair[0] != pair[1]));

        // A color that is not on the desktop yet goes first.
        let open = [Color::Purple, Color::Gray, Color::Pink];
        assert_eq!(
            Color::for_new_note(Some(Color::Yellow), &open),
            Color::Green
        );
        // The last color stays out even when it is the only one not open.
        let open = Color::ALL.map(|color| match color {
            Color::Blue => Color::Gray,
            other => other,
        });
        assert_ne!(Color::for_new_note(Some(Color::Blue), &open), Color::Blue);
    }

    #[test]
    fn summary_strips_marks() {
        let pair = |title: &str, rest: &str| (title.to_owned(), rest.to_owned());
        assert_eq!(summary("\n## Plan\n- [ ] a\nb"), pair("Plan", "☐ a\nb"));
        assert_eq!(summary("- [x] milk"), pair("milk", ""));
        assert_eq!(summary(" \n"), pair("", ""));
    }

    #[test]
    fn ids_cannot_leave_the_folder() {
        for bad in ["", ".hidden", "../up", "a/b", "a\0"] {
            assert!(NoteId::new(bad).is_none(), "{bad:?}");
        }
    }
}

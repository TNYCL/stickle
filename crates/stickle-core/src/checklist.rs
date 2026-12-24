//! Checklists are Markdown task items on disk and checkbox characters in the
//! editor. Keeping them as plain characters lets the editor's undo work.

pub const OPEN: char = '☐';
pub const DONE: char = '☑';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Open,
    Done,
    Bullet,
}

/// A list line as shown in the editor.
#[derive(Debug, PartialEq, Eq)]
pub struct Item<'a> {
    pub indent: &'a str,
    pub kind: Kind,
    pub text: &'a str,
}

impl Item<'_> {
    pub fn is_check(&self) -> bool {
        self.kind != Kind::Bullet
    }

    /// Characters before the text: the indent, the marker and one space.
    pub fn prefix_chars(&self) -> usize {
        self.indent.chars().count() + 2
    }

    /// What a new line after this one starts with.
    pub fn next_prefix(&self) -> String {
        let marker = if self.is_check() { OPEN } else { '-' };
        format!("{}{marker} ", self.indent)
    }
}

pub fn parse_line(line: &str) -> Option<Item<'_>> {
    let rest = line.trim_start_matches([' ', '\t']);
    let indent = &line[..line.len() - rest.len()];
    let (marker, text) = rest.split_once(' ')?;
    let kind = match marker {
        "☐" => Kind::Open,
        "☑" => Kind::Done,
        "-" => Kind::Bullet,
        _ => return None,
    };
    Some(Item { indent, kind, text })
}

/// Markdown to editor text.
pub fn to_display(markdown: &str) -> String {
    map_lines(markdown, |rest| {
        let (marker, text) = if let Some(text) = rest.strip_prefix("- [ ]") {
            (OPEN, text)
        } else {
            let text = rest
                .strip_prefix("- [x]")
                .or_else(|| rest.strip_prefix("- [X]"))?;
            (DONE, text)
        };
        if text.is_empty() {
            return Some(format!("{marker} "));
        }
        text.starts_with(' ').then(|| format!("{marker}{text}"))
    })
}

/// Editor text to Markdown.
pub fn to_markdown(display: &str) -> String {
    map_lines(display, |rest| {
        if let Some(text) = rest.strip_prefix("☐ ") {
            Some(format!("- [ ] {text}"))
        } else {
            rest.strip_prefix("☑ ").map(|text| format!("- [x] {text}"))
        }
    })
}

/// Rewrites each line after its indent; None leaves the line as it is.
fn map_lines(text: &str, rewrite: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let rest = line.trim_start_matches([' ', '\t']);
        match rewrite(rest) {
            Some(new) => {
                out.push_str(&line[..line.len() - rest.len()]);
                out.push_str(&new);
            }
            None => out.push_str(line),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_survives_a_round_trip() {
        let markdown =
            "# Shop\n- [ ] milk\n  - [x] eggs\n- plain\n\n- [ ] \n- [link](x)\ntext - [ ] no";
        let display = to_display(markdown);
        assert_eq!(
            display,
            "# Shop\n☐ milk\n  ☑ eggs\n- plain\n\n☐ \n- [link](x)\ntext - [ ] no"
        );
        assert_eq!(to_markdown(&display), markdown);
    }

    #[test]
    fn accepts_other_editors_spelling() {
        assert_eq!(to_display("- [X] a\n- [ ]"), "☑ a\n☐ ");
        assert_eq!(to_display("- [ ]not an item"), "- [ ]not an item");
    }

    #[test]
    fn parses_list_lines() {
        let item = parse_line("  ☑ done it").unwrap();
        assert_eq!(
            (item.indent, item.kind, item.text),
            ("  ", Kind::Done, "done it")
        );
        assert_eq!(item.prefix_chars(), 4);
        assert_eq!(item.next_prefix(), "  ☐ ");
        assert_eq!(parse_line("- x").unwrap().next_prefix(), "- ");
        assert_eq!(parse_line("☐ ").unwrap().text, "");
        assert_eq!(parse_line("hello there"), None);
        assert_eq!(parse_line("-x"), None);
        assert_eq!(parse_line(""), None);
    }
}

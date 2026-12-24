//! Formatted text. On disk it is Markdown. In the editor the marks are gone and
//! each character knows its styles, so nothing in a note is ever hidden.

use std::ops::Range;

use crate::checklist;

/// Listed from the outermost mark to the innermost, so that the asterisks of
/// bold and italic stay together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Highlight,
    Strike,
    Bold,
    Italic,
}

impl Style {
    pub const ALL: [Style; 4] = [Style::Highlight, Style::Strike, Style::Bold, Style::Italic];

    fn mark(self) -> &'static str {
        match self {
            Style::Highlight => "==",
            Style::Strike => "~~",
            Style::Bold => "**",
            Style::Italic => "*",
        }
    }
}

/// The styles of one character.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Styles(u8);

impl Styles {
    pub fn has(self, style: Style) -> bool {
        self.0 & (1 << style as u8) != 0
    }

    pub fn set(&mut self, style: Style, on: bool) {
        let bit = 1 << style as u8;
        self.0 = if on { self.0 | bit } else { self.0 & !bit };
    }
}

pub const MAX_HEADING: u8 = 6;

/// A line as the editor shows it: checkboxes are characters, marks are styles.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    /// 1 to 6 for a heading, 0 for any other line.
    pub heading: u8,
    pub chars: Vec<(char, Styles)>,
}

pub fn parse(markdown: &str) -> Vec<Line> {
    markdown.split('\n').map(Line::parse).collect()
}

pub fn to_markdown(lines: &[Line]) -> String {
    let lines: Vec<_> = lines.iter().map(Line::to_markdown).collect();
    lines.join("\n")
}

/// The text without any marks.
pub fn plain(markdown: &str) -> String {
    let lines: Vec<_> = parse(markdown).iter().map(Line::text).collect();
    lines.join("\n")
}

impl Line {
    fn parse(markdown: &str) -> Line {
        let display: Vec<char> = checklist::to_display(markdown).chars().collect();
        let (heading, skip) = heading_mark(&display);
        let chars = display[skip..]
            .iter()
            .map(|c| (*c, Styles::default()))
            .collect();
        let mut line = Line { heading, chars };
        let start = line.body_start();
        let raw = line.chars.split_off(start);
        let raw: Vec<char> = raw.into_iter().map(|(c, _)| c).collect();
        let shown = decode(&raw).into_iter();
        line.chars
            .extend(shown.map(|(index, styles)| (raw[index], styles)));
        let has_styles = |(_, styles): &(char, Styles)| *styles != Styles::default();
        if line.chars.iter().any(has_styles) {
            // Marks inside a word can leave it styled in part.
            line = line.tidy().0;
        }
        line
    }

    fn to_markdown(&self) -> String {
        let (prefix, body) = self.chars.split_at(self.body_start());
        let prefix = prefix.iter().map(|(c, _)| *c);
        let text: String = prefix
            .chain(encode(body).into_iter().map(|(c, _)| c))
            .collect();
        if self.is_heading() {
            format!("{} {text}", "#".repeat(self.heading.into()))
        } else {
            checklist::to_markdown(&text)
        }
    }

    pub fn text(&self) -> String {
        self.chars.iter().map(|(c, _)| *c).collect()
    }

    pub fn is_blank(&self) -> bool {
        self.chars.iter().all(|(c, _)| c.is_whitespace())
    }

    fn is_heading(&self) -> bool {
        self.heading > 0 && !self.is_blank()
    }

    /// Makes the line a heading, or an ordinary line with level 0. A heading has
    /// no checkbox or bullet.
    pub fn set_heading(&mut self, level: u8) {
        if level > 0 {
            self.chars.drain(..self.body_start());
        }
        self.heading = level;
    }

    /// Where the text starts, after a checkbox or bullet.
    pub fn body_start(&self) -> usize {
        if self.is_heading() {
            return 0;
        }
        checklist::parse_line(&self.text()).map_or(0, |item| item.prefix_chars())
    }

    /// Whether all the text in the range has the style. None without any text.
    pub fn has(&self, range: Range<usize>, style: Style) -> Option<bool> {
        let range = self.words(range);
        let mut text = self.chars[range]
            .iter()
            .filter(|(c, _)| !c.is_whitespace())
            .peekable();
        text.peek()?;
        Some(text.all(|(_, styles)| styles.has(style)))
    }

    /// Styles the words that the range touches.
    pub fn set(&mut self, range: Range<usize>, style: Style, on: bool) {
        let range = self.words(range);
        for (_, styles) in &mut self.chars[range] {
            styles.set(style, on);
        }
    }

    /// Markdown has no reliable way to style a part of a word, so styles always
    /// apply to whole ones.
    pub fn words(&self, range: Range<usize>) -> Range<usize> {
        let first = self.body_start();
        let mut start = range.start.clamp(first, self.chars.len());
        let mut end = range.end.clamp(start, self.chars.len());
        let joined = |at: usize| in_word(self.chars[at - 1].0) && in_word(self.chars[at].0);
        while start > first
            && (start == end || in_word(self.chars[start].0))
            && in_word(self.chars[start - 1].0)
        {
            start -= 1;
        }
        while end < self.chars.len()
            && (start == end && in_word(self.chars[end].0) || end > start && joined(end))
        {
            end += 1;
        }
        start..end
    }

    /// The part of the line in the range. A heading stays one only as a whole.
    pub fn slice(&self, range: Range<usize>) -> Line {
        let whole = range.start == 0 && range.end >= self.chars.len();
        Line {
            heading: if whole { self.heading } else { 0 },
            chars: self.chars[range.start..range.end.min(self.chars.len())].to_vec(),
        }
    }

    /// Makes the line what it would be after saving and loading it. Marks that
    /// were typed turn into styles; also returns where those characters were.
    pub fn tidy(&self) -> (Line, Vec<usize>) {
        let mut line = self.clone();
        let mut kept: Vec<usize> = (0..self.chars.len()).collect();
        // Without the typed marks, two words can have become one, or a line a
        // list item. Each pass but the last takes something out of the line.
        for _ in 0..self.chars.len() + 4 {
            let (next, still) = line.tidy_once();
            kept = still.into_iter().map(|index| kept[index]).collect();
            if next == line {
                break;
            }
            line = next;
        }
        let gone = (0..self.chars.len()).filter(|index| kept.binary_search(index).is_err());
        (line, gone.collect())
    }

    /// Also returns which characters are left.
    fn tidy_once(&self) -> (Line, Vec<usize>) {
        let mut line = self.clone();
        let mut skipped = 0;
        if !line.is_heading() {
            let text: Vec<char> = line.chars.iter().map(|(c, _)| *c).collect();
            let (heading, length) = heading_mark(&text);
            // A styled "# " is text: on disk a mark comes before it.
            let is_plain = |(_, styles): &(char, Styles)| *styles == Styles::default();
            (line.heading, skipped) = if line.chars[..length].iter().all(is_plain) {
                (heading, length)
            } else {
                (0, 0)
            };
            line.chars.drain(..skipped);
        }
        let start = line.body_start();
        for (_, styles) in &mut line.chars[..start] {
            *styles = Styles::default();
        }
        let mut body = line.chars.split_off(start);
        let mut kept: Vec<usize> = (skipped..skipped + start).collect();

        // Text can get in the way of a mark, for example an asterisk beside
        // one. The style that causes it goes; the text always stays.
        for style in Style::ALL.into_iter().map(Some).chain([None]) {
            let raw = encode(&body);
            let chars: Vec<char> = raw.iter().map(|(c, _)| *c).collect();
            let shown = decode(&chars);
            let left: Option<Vec<usize>> = shown.iter().map(|(at, _)| raw[*at].1).collect();
            if let Some(left) = left {
                let shown = shown.into_iter();
                body = shown.map(|(at, styles)| (chars[at], styles)).collect();
                kept.extend(left.into_iter().map(|index| skipped + start + index));
                break;
            }
            for (_, styles) in &mut body {
                style.inspect(|style| styles.set(*style, false));
            }
        }
        line.chars.extend(body);
        (line, kept)
    }
}

/// The level of a heading and the length of its mark.
fn heading_mark(text: &[char]) -> (u8, usize) {
    let level = text.iter().take_while(|c| **c == '#').count();
    let is_heading = (1..=MAX_HEADING.into()).contains(&level)
        && text.get(level) == Some(&' ')
        && text[level..].iter().any(|c| !c.is_whitespace());
    if is_heading {
        (level as u8, level + 1)
    } else {
        (0, 0)
    }
}

/// Letters of scripts without upper and lower case do not count, because some
/// of those, such as Chinese, have no spaces between words.
fn in_word(c: char) -> bool {
    c.is_lowercase() || c.is_uppercase() || c.is_numeric()
}

/// Finds the marks. Returns the other characters by index, with their styles.
fn decode(raw: &[char]) -> Vec<(usize, Styles)> {
    /// The mark at the start of the range, and the one at its end.
    struct Span(Style, Range<usize>);

    let mut spans: Vec<Span> = Vec::new();
    let mut open: [Option<usize>; 4] = [None; 4];
    let mut at = 0;
    while at < raw.len() {
        if raw[at] == '`'
            && let Some(length) = raw[at + 1..].iter().position(|c| *c == '`')
        {
            // Code: an asterisk in it is just that.
            at += length + 2;
            continue;
        }
        let run = raw[at..].iter().take_while(|c| **c == raw[at]).count();
        let styles: &[Style] = match (raw[at], run) {
            ('=', 2) => &[Style::Highlight],
            ('~', 2) => &[Style::Strike],
            ('*', 2) => &[Style::Bold],
            ('*', 1) => &[Style::Italic],
            ('*', 3) => &[Style::Bold, Style::Italic],
            _ => &[],
        };
        let before = at.checked_sub(1).map(|index| raw[index]);
        let after = raw.get(at + run).copied();
        let end = at + run;
        // 2*3*4 and a==b are not marks, and neither is \*.
        let literal =
            before.is_some_and(in_word) && after.is_some_and(in_word) || before == Some('\\');
        if !literal {
            let can_open = after.is_some_and(|c| !c.is_whitespace());
            let can_close = before.is_some_and(|c| !c.is_whitespace());
            let closes = |style: &&Style| can_close && open[**style as usize].is_some();
            let closing: Vec<Style> = styles.iter().rev().filter(closes).copied().collect();
            for style in &closing {
                let length = style.mark().len();
                if let Some(start) = open[*style as usize].take() {
                    spans.push(Span(*style, start..at + length));
                    at += length;
                }
            }
            for style in styles.iter().filter(|style| !closing.contains(style)) {
                if can_open {
                    open[*style as usize] = Some(at);
                    at += style.mark().len();
                }
            }
        }
        at = end;
    }

    // Marks around nothing but marks are text.
    loop {
        let mut is_mark = vec![false; raw.len()];
        for Span(style, range) in &spans {
            let length = style.mark().len();
            is_mark[range.start..range.start + length].fill(true);
            is_mark[range.end - length..range.end].fill(true);
        }
        let count = spans.len();
        spans.retain(|Span(_, range)| is_mark[range.clone()].contains(&false));
        if spans.len() == count {
            let mut shown: Vec<_> = (0..raw.len())
                .map(|index| (index, Styles::default()))
                .collect();
            for Span(style, range) in &spans {
                for (_, styles) in &mut shown[range.clone()] {
                    styles.set(*style, true);
                }
            }
            shown.retain(|(index, _)| !is_mark[*index]);
            return shown;
        }
    }
}

/// Writes the marks. Each character comes with its index in the text; a mark
/// has none.
fn encode(text: &[(char, Styles)]) -> Vec<(char, Option<usize>)> {
    let mut runs: Vec<(Style, Range<usize>)> = Vec::new();
    for style in Style::ALL {
        runs.extend(runs_of(text, style).into_iter().map(|run| (style, run)));
    }
    let mut out = Vec::with_capacity(text.len() + 4 * runs.len());
    let mark = |out: &mut Vec<_>, style: Style| {
        out.extend(style.mark().chars().map(|c| (c, None)));
    };
    for at in 0..=text.len() {
        // What opened last closes first.
        let mut closing: Vec<_> = runs.iter().filter(|(_, run)| run.end == at).collect();
        closing.sort_by_key(|(style, run)| (run.start, *style as u8));
        for (style, _) in closing.into_iter().rev() {
            mark(&mut out, *style);
        }
        let mut opening: Vec<_> = runs.iter().filter(|(_, run)| run.start == at).collect();
        opening.sort_by_key(|(style, run)| (std::cmp::Reverse(run.end), *style as u8));
        for (style, _) in opening {
            mark(&mut out, *style);
        }
        if let Some((c, _)) = text.get(at) {
            out.push((*c, Some(at)));
        }
    }
    out
}

/// Where the style is: whole words, with the space between but not around them.
fn runs_of(text: &[(char, Styles)], style: Style) -> Vec<Range<usize>> {
    let mut on: Vec<bool> = text.iter().map(|(_, styles)| styles.has(style)).collect();
    let mut start = 0;
    while start < text.len() {
        let word = text[start..]
            .iter()
            .take_while(|(c, _)| in_word(*c))
            .count();
        let word = start..start + word.max(1);
        if on[word.clone()].contains(&true) {
            on[word.clone()].fill(true);
        }
        start = word.end;
    }
    // Space between two words of a style has it too.
    let mut last = None;
    for at in (0..text.len()).filter(|at| !text[*at].0.is_whitespace()) {
        if let Some(last) = last.filter(|last| on[*last] && on[at]) {
            on[last..at].fill(true);
        }
        last = Some(at);
    }
    let mut runs = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let length = on[at..].iter().take_while(|on| **on).count();
        let mut run = at..at + length;
        at = run.end + 1;
        while !run.is_empty() && text[run.start].0.is_whitespace() {
            run.start += 1;
        }
        while !run.is_empty() && text[run.end - 1].0.is_whitespace() {
            run.end -= 1;
        }
        if !run.is_empty() {
            runs.push(run);
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(markdown: &str) -> Line {
        Line::parse(markdown)
    }

    /// Shows styles as letters under the text: h, s, b, i, or a sum of them.
    fn styled(line: &Line, style: Style) -> String {
        let on = line.chars.iter().filter(|(_, styles)| styles.has(style));
        on.map(|(c, _)| *c).collect()
    }

    #[test]
    fn reads_and_writes_each_style() {
        for (markdown, style) in [
            ("buy ==milk now== ok", Style::Highlight),
            ("buy ~~milk now~~ ok", Style::Strike),
            ("buy **milk now** ok", Style::Bold),
            ("buy *milk now* ok", Style::Italic),
        ] {
            let line = line(markdown);
            assert_eq!(line.text(), "buy milk now ok");
            assert_eq!(styled(&line, style), "milk now");
            assert_eq!(line.to_markdown(), markdown);
        }
        let both = line("***a* b**");
        assert_eq!(styled(&both, Style::Bold), "a b");
        assert_eq!(styled(&both, Style::Italic), "a");
        assert_eq!(both.to_markdown(), "***a* b**");
        assert_eq!(line("- [x] ~~milk~~").text(), "☑ milk");
        assert_eq!(line("- [x] ~~milk~~").to_markdown(), "- [x] ~~milk~~");
    }

    #[test]
    fn leaves_other_characters_alone() {
        for text in [
            "2*3*4",
            "2 * 3 * 4",
            "a==b and c==d",
            "if (a == b)",
            "x**2 + y**2",
            "*.rs *.toml",
            "~~~",
            "====",
            "** a **",
            "~~open",
            "`**kwargs**` x",
            "\\*a\\*",
            "**un**believable",
            "==**==**",
            "#tag",
            "#",
            "# ",
            "####### x",
            "~/notes",
            "a*",
            "*a",
            "****",
        ] {
            let line = line(text);
            assert_eq!(line.text(), text);
            assert_eq!(line.to_markdown(), text);
            assert_eq!(line.tidy(), (line.clone(), vec![]), "{text}");
        }
    }

    #[test]
    fn headings() {
        let title = line("## Plan *b*");
        assert_eq!((title.heading, title.text().as_str()), (2, "Plan b"));
        assert_eq!(title.to_markdown(), "## Plan *b*");
        assert_eq!(plain("# A\n- [ ] **b**"), "A\n☐ b");
    }

    #[test]
    fn styles_whole_words_and_leaves_the_checkbox_out() {
        let mut milk = line("- [ ] milk and bread");
        milk.set(0..9, Style::Strike, true);
        assert_eq!(milk.to_markdown(), "- [ ] ~~milk and~~ bread");
        assert_eq!(milk.has(0..5, Style::Strike), Some(true));
        assert_eq!(milk.has(0..14, Style::Strike), Some(false));
        assert_eq!(milk.has(0..2, Style::Strike), Some(true));
        milk.set(3..4, Style::Strike, false);
        assert_eq!(milk.to_markdown(), "- [ ] milk ~~and~~ bread");

        // A cursor without a selection means the word it is in.
        let mut words = line("one two");
        words.set(5..5, Style::Bold, true);
        assert_eq!(words.to_markdown(), "one **two**");
        words.set(3..3, Style::Bold, true);
        assert_eq!(words.to_markdown(), "**one two**");
        assert_eq!(line("a  b").has(2..2, Style::Bold), None);
        assert_eq!(line("").has(0..0, Style::Bold), None);
        // Space around the selection makes no difference.
        let mut spaces = line("a b c");
        spaces.set(1..4, Style::Highlight, true);
        assert_eq!(spaces.to_markdown(), "a ==b== c");
    }

    #[test]
    fn typed_marks_become_styles() {
        let typed = |text: &str| Line {
            heading: 0,
            chars: text.chars().map(|c| (c, Styles::default())).collect(),
        };
        assert_eq!(typed("a ~~b~~").tidy(), (line("a ~~b~~"), vec![2, 3, 5, 6]));
        assert_eq!(typed("# T *x*").tidy(), (line("# T *x*"), vec![0, 1, 4, 6]));
        assert_eq!(typed("☐ *x*").tidy(), (line("- [ ] *x*"), vec![2, 4]));

        // An edit that joins a styled word to another styles both.
        let mut joined = line("**ab** cd");
        joined.chars.remove(2);
        assert_eq!(joined.tidy().0.to_markdown(), "**abcd**");
        // One that leaves a space at the end takes it out.
        let mut shorter = line("~~ab cd~~ e");
        shorter.chars.drain(3..5);
        assert_eq!(shorter.tidy().0.to_markdown(), "~~ab~~  e");
    }

    #[test]
    fn overlapping_styles_survive() {
        let mut text = line("one two three");
        text.set(0..7, Style::Bold, true);
        text.set(4..13, Style::Italic, true);
        assert_eq!(line(&text.to_markdown()), text);
        assert_eq!(styled(&text, Style::Bold), "one two");
        assert_eq!(styled(&text, Style::Italic), "two three");
    }

    /// Every short line made of these characters keeps its text and styles
    /// through saving and loading, whatever is styled in it.
    #[test]
    fn nothing_is_lost_in_any_short_line() {
        const CHARS: [char; 7] = ['a', ' ', '*', '~', '=', '.', '`'];
        for length in 0..=4u32 {
            for mut code in 0..CHARS.len().pow(length) {
                let mut text = String::new();
                for _ in 0..length {
                    text.push(CHARS[code % CHARS.len()]);
                    code /= CHARS.len();
                }
                let loaded = line(&text);
                let saved = loaded.to_markdown();
                assert_eq!(line(&saved), loaded, "{text:?} saved as {saved:?}");
                let marks = |text: &str| text.chars().filter(|c| "*~=".contains(*c)).count();
                assert!(marks(&saved) == marks(&text), "{text:?} saved as {saved:?}");

                for style in Style::ALL {
                    for start in 0..loaded.chars.len() {
                        let mut edited = loaded.clone();
                        edited.set(start..start + 2, style, true);
                        let (tidy, typed) = edited.tidy();
                        let saved = tidy.to_markdown();
                        assert_eq!(line(&saved), tidy, "{text:?} at {start} is {saved:?}");
                        let shown = tidy.chars.len() + typed.len();
                        assert_eq!(shown, loaded.chars.len(), "{text:?} at {start}");
                    }
                }
            }
        }
    }
}

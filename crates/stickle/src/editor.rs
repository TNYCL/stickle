//! The text area of a note: styled text and clickable checklists.
//!
//! The buffer holds the text without Markdown marks, and tags hold the styles.
//! After each edit `settle` brings the two in the form that a save and a load
//! would give, so what is on the screen is what is in the file.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib, pango};
use stickle_core::History;
use stickle_core::checklist::{self, DONE, Kind, OPEN};
use stickle_core::rich::{self, Line, MAX_HEADING, Style};

use crate::note_text::{NoteText, Travel};

pub struct Editor {
    pub view: NoteText,
    buffer: gtk::TextBuffer,
    /// One for each bit of a `Look`.
    tags: Vec<gtk::TextTag>,
    history: RefCell<History>,
    changed: RefCell<Option<Box<dyn Fn()>>>,
    /// Between the start and the end of an edit.
    in_edit: Cell<bool>,
}

/// The tags of a character: the styles, then a heading's level, then done.
type Look = u16;
const HEADING: usize = Style::ALL.len();
const FINISHED: usize = HEADING + MAX_HEADING as usize;

/// What the selected text is, for the buttons that change it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Format {
    pub styles: [bool; 4],
    pub heading: bool,
    pub checklist: bool,
}

impl Editor {
    pub fn new(markdown: &str) -> Rc<Editor> {
        let buffer = gtk::TextBuffer::new(None);
        buffer.set_enable_undo(false);
        let tags = tags();
        for tag in &tags {
            buffer.tag_table().add(tag);
        }
        // Its text color has to win from that of a finished item.
        tags[Style::Highlight as usize].set_priority(buffer.tag_table().size() - 1);
        let view = NoteText::new();
        view.set_buffer(Some(&buffer));
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        view.set_top_margin(10);
        view.set_bottom_margin(14);
        view.set_left_margin(16);
        view.set_right_margin(16);
        view.set_pixels_below_lines(2);
        view.set_vexpand(true);
        view.update_property(&[gtk::accessible::Property::Label("Note text")]);

        let editor = Rc::new(Editor {
            view,
            buffer,
            tags,
            history: RefCell::default(),
            changed: RefCell::default(),
            in_edit: Cell::new(false),
        });
        editor.set_markdown(markdown);
        editor.update_dimming();
        editor.connect_edits();
        editor.connect_keys();
        editor.connect_pointer();
        editor
    }

    /// Runs after each edit, but not after `set_markdown`.
    pub fn connect_changed(&self, changed: impl Fn() + 'static) {
        self.changed.replace(Some(Box::new(changed)));
    }

    pub fn markdown(&self) -> String {
        rich::to_markdown(&lines(&self.looks()))
    }

    /// Replaces the text. This is loading, not editing, so it cannot be undone.
    pub fn set_markdown(&self, markdown: &str) {
        let was_in_edit = self.in_edit.replace(true);
        self.show(&rich::parse(markdown));
        self.in_edit.set(was_in_edit);
        self.history.replace(History::new(self.markdown()));
        self.update_travel();
    }

    pub fn cursor_to_end(&self) {
        self.buffer.place_cursor(&self.buffer.end_iter());
    }

    /// Finished items are faded with a color that fits the light or dark note.
    pub fn update_dimming(&self) {
        let level = if adw::StyleManager::default().is_dark() {
            1.0
        } else {
            0.0
        };
        self.tags[FINISHED].set_foreground_rgba(Some(&gdk::RGBA::new(level, level, level, 0.5)));
    }

    pub fn format(&self) -> Format {
        let lines = lines(&self.looks());
        let touched = self.touched(&lines);
        let is_all = |test: &dyn Fn(&Line) -> bool| {
            let mut full = touched.iter().map(|(index, _)| &lines[*index]);
            let mut full = full.by_ref().filter(|line| !line.is_blank()).peekable();
            full.peek().is_some() && full.all(test)
        };
        Format {
            styles: Style::ALL.map(|style| has_style(&lines, &touched, style)),
            heading: is_all(&|line| line.heading > 0),
            checklist: is_all(&|line| is_check(&line.text())),
        }
    }

    /// Styles the selected words, or the word at the cursor. Takes the style
    /// away if they all have it.
    pub fn toggle_style(&self, style: Style) {
        let mut lines = lines(&self.looks());
        let touched = self.touched(&lines);
        let on = !has_style(&lines, &touched, style);
        for (index, range) in touched {
            lines[index].set(range, style, on);
        }
        self.edit(|| self.show(&lines));
    }

    pub fn toggle_heading(&self) {
        let level = u8::from(!self.format().heading);
        let mut lines = lines(&self.looks());
        for (index, _) in self.touched(&lines) {
            if !lines[index].is_blank() {
                lines[index].set_heading(level);
            }
        }
        self.edit(|| self.show(&lines));
    }

    /// The selected words for another note. None if there are none.
    pub fn selected_markdown(&self) -> Option<String> {
        let lines = lines(&self.looks());
        let parts: Vec<_> = overlaps(&lines, &self.selected_words(&lines))
            .into_iter()
            .map(|(index, range)| lines[index].slice(range))
            .collect();
        let has_text = parts.iter().any(|line| !line.is_blank());
        has_text.then(|| rich::to_markdown(&parts))
    }

    /// Deletes what `selected_markdown` gave.
    pub fn delete_moved(&self) {
        let looks = self.looks();
        let Range { start, mut end } = self.selected_words(&lines(&looks));
        let before = start.checked_sub(1).map_or('\n', |index| looks[index].0);
        // Not a blank line where a whole line was, nor two spaces for a word.
        if let Some((after, _)) = looks.get(end)
            && before.is_whitespace()
            && (*after == before || *after == ' ')
        {
            end += 1;
        }
        self.edit(|| {
            self.buffer
                .delete(&mut self.offset(start), &mut self.offset(end));
        });
    }

    /// The selection in whole words, with the checkbox of an item that it has
    /// the start of.
    fn selected_words(&self, lines: &[Line]) -> Range<usize> {
        let selection = self.selection();
        let parts = overlaps(lines, &selection);
        let (Some((first, from)), Some((last, to))) = (parts.first(), parts.last()) else {
            return selection;
        };
        let offset = |index: usize| -> usize {
            let before = lines[..index].iter();
            before.map(|line| line.chars.len() + 1).sum()
        };
        let mut start = lines[*first].words(from.clone()).start;
        if start == lines[*first].body_start() {
            start = 0;
        }
        let end = lines[*last].words(to.clone()).end;
        offset(*first) + start..offset(*last) + end
    }

    /// Turns the selected lines into a checklist, or back if they all are one.
    pub fn toggle_checklist(&self) {
        let (start, end) = self.selected_lines();
        let lines: Vec<_> = (start..=end)
            .map(|line| (line, self.line_text(line)))
            .collect();
        // Blank lines only count when there is nothing else.
        let only_blank = lines.iter().all(|(_, text)| text.trim().is_empty());
        let lines: Vec<_> = lines
            .into_iter()
            .filter(|(_, text)| only_blank || !text.trim().is_empty())
            .collect();
        let remove = lines.iter().all(|(_, text)| is_check(text));

        self.edit(|| {
            for (line, text) in lines {
                let item = checklist::parse_line(&text);
                let indent = text.len() - text.trim_start_matches([' ', '\t']).len();
                if item.is_some() && (remove || !is_check(&text)) {
                    self.replace(line, indent, indent + 2, "");
                }
                if !remove && !is_check(&text) {
                    self.replace(line, indent, indent, &format!("{OPEN} "));
                }
                let (start, end) = (self.iter_at(line, 0), self.line_end(line));
                for tag in &self.tags[HEADING..FINISHED] {
                    self.buffer.remove_tag(tag, &start, &end);
                }
            }
        });
        self.view.grab_focus();
    }

    /// Checks or unchecks the items on the selected lines.
    pub fn toggle_done(&self) {
        let (start, end) = self.selected_lines();
        self.edit(|| {
            for line in start..=end {
                self.toggle_line(line);
            }
        });
    }

    fn toggle_line(&self, line: i32) {
        let text = self.line_text(line);
        let Some(item) = checklist::parse_line(&text) else {
            return;
        };
        let marker = match item.kind {
            Kind::Open => DONE,
            Kind::Done => OPEN,
            Kind::Bullet => return,
        };
        let cursor = self.buffer.cursor_position();
        let at = item.prefix_chars() - 2;
        self.replace(line, at, at + 1, &marker.to_string());
        self.buffer
            .place_cursor(&self.buffer.iter_at_offset(cursor));
    }

    /// Runs an edit as one step for undo.
    fn edit<T>(&self, run: impl FnOnce() -> T) -> T {
        self.buffer.begin_user_action();
        let result = run();
        self.buffer.end_user_action();
        result
    }

    fn connect_edits(self: &Rc<Self>) {
        let editor = Rc::downgrade(self);
        self.buffer.connect_begin_user_action(move |_| {
            if let Some(editor) = editor.upgrade() {
                editor.in_edit.set(true);
            }
        });
        let editor = Rc::downgrade(self);
        self.buffer.connect_end_user_action(move |_| {
            if let Some(editor) = editor.upgrade() {
                editor.settle();
                editor.in_edit.set(false);
            }
        });
        // GTK marks what a person does as a user action. In case it ever does
        // not, the note still has to know that there is something to save.
        let editor = Rc::downgrade(self);
        self.buffer.connect_changed(move |_| {
            let Some(strong) = editor.upgrade() else {
                return;
            };
            if !strong.in_edit.get() {
                strong.emit_changed();
                let editor = editor.clone();
                glib::idle_add_local_once(move || {
                    if let Some(editor) = editor.upgrade() {
                        editor.edit(|| ());
                    }
                });
            }
        });
        let editor = Rc::downgrade(self);
        self.view.connect_travel(move |travel| {
            if let Some(editor) = editor.upgrade() {
                editor.travel(travel);
            }
        });
    }

    /// Turns typed marks into styles, lets styles cover whole words, and
    /// remembers the result for undo.
    fn settle(&self) {
        let mut looks = self.looks();
        let mut tidy = Vec::new();
        let mut typed = Vec::new();
        let mut start = 0;
        for line in lines(&looks) {
            let (line_tidy, gone) = line.tidy();
            typed.extend(gone.into_iter().map(|index| start + index));
            start += line.chars.len() + 1;
            tidy.push(line_tidy);
        }
        for index in typed.iter().rev() {
            looks.remove(*index);
            let at = *index as i32;
            self.buffer.delete(
                &mut self.buffer.iter_at_offset(at),
                &mut self.buffer.iter_at_offset(at + 1),
            );
        }
        self.paint(&looks, &looks_of(&tidy));

        let markdown = rich::to_markdown(&tidy);
        if markdown != self.history.borrow().now() {
            self.history
                .borrow_mut()
                .record(markdown, !typed.is_empty());
            self.update_travel();
            self.emit_changed();
        }
    }

    fn travel(&self, travel: Travel) {
        let mut history = self.history.borrow_mut();
        let text = match travel {
            Travel::Undo => history.undo(),
            Travel::Redo => history.redo(),
        };
        let Some(lines) = text.map(rich::parse) else {
            return;
        };
        drop(history);
        self.in_edit.set(true);
        if let Some(changed) = self.show(&lines) {
            self.buffer.place_cursor(&self.offset(changed));
        }
        self.in_edit.set(false);
        self.view.scroll_mark_onscreen(&self.buffer.get_insert());
        self.update_travel();
        self.emit_changed();
    }

    fn update_travel(&self) {
        let history = self.history.borrow();
        self.view
            .set_can_travel(history.can_undo(), history.can_redo());
    }

    fn emit_changed(&self) {
        if let Some(changed) = &*self.changed.borrow() {
            changed();
        }
    }

    /// Changes the buffer where it differs from these lines. Returns the end of
    /// the text that is new, if any text is.
    fn show(&self, lines: &[Line]) -> Option<usize> {
        let (have, want) = (self.looks(), looks_of(lines));
        let same = |((a, _), (b, _)): &(&(char, Look), &(char, Look))| a == b;
        let start = have.iter().zip(&want).take_while(same).count();
        let rest = have[start..].iter().rev().zip(want[start..].iter().rev());
        let end = rest.take_while(same).count();
        let changed = have.len() != want.len() || start < have.len();
        if changed {
            let mut at = self.offset(start);
            self.buffer
                .delete(&mut at, &mut self.offset(have.len() - end));
            let text: String = want[start..want.len() - end]
                .iter()
                .map(|(c, _)| c)
                .collect();
            self.buffer.insert(&mut self.offset(start), &text);
        }
        self.paint(&self.looks(), &want);
        changed.then_some(want.len() - end)
    }

    /// Adds and removes tags where the two differ.
    fn paint(&self, have: &[(char, Look)], want: &[(char, Look)]) {
        for (bit, tag) in self.tags.iter().enumerate() {
            let has = |look: Look| look & (1 << bit) != 0;
            let change = |index: usize| {
                let (have, want) = (has(have[index].1), has(want[index].1));
                (have != want).then_some(want)
            };
            let mut at = 0;
            while at < want.len() {
                let on = change(at);
                let length = (at..want.len())
                    .take_while(|index| change(*index) == on)
                    .count();
                let (start, end) = (self.offset(at), self.offset(at + length));
                match on {
                    Some(true) => self.buffer.apply_tag(tag, &start, &end),
                    Some(false) => self.buffer.remove_tag(tag, &start, &end),
                    None => {}
                }
                at += length;
            }
        }
    }

    /// The text of the buffer with its tags.
    fn looks(&self) -> Vec<(char, Look)> {
        let mut looks = Vec::with_capacity(self.buffer.char_count() as usize);
        let mut at = self.buffer.start_iter();
        while !at.is_end() {
            let on = at.tags();
            let look = (0..self.tags.len())
                .filter(|bit| on.contains(&self.tags[*bit]))
                .fold(0, |look, bit| look | 1 << bit);
            let mut next = at;
            next.forward_to_tag_toggle(None::<&gtk::TextTag>);
            let text = self.buffer.text(&at, &next, true);
            looks.extend(text.chars().map(|c| (c, look)));
            at = next;
        }
        looks
    }

    /// The selection, or the cursor as an empty range.
    fn selection(&self) -> Range<usize> {
        let (start, end) = self.buffer.selection_bounds().unwrap_or_else(|| {
            let cursor = self.buffer.iter_at_mark(&self.buffer.get_insert());
            (cursor, cursor)
        });
        start.offset() as usize..end.offset() as usize
    }

    /// The lines with selected text and where it is in them, or the line and
    /// place of the cursor.
    fn touched(&self, lines: &[Line]) -> Vec<(usize, Range<usize>)> {
        overlaps(lines, &self.selection())
    }

    fn offset(&self, offset: usize) -> gtk::TextIter {
        self.buffer.iter_at_offset(offset as i32)
    }

    fn connect_keys(self: &Rc<Self>) {
        let keys = gtk::EventControllerKey::new();
        let editor = Rc::downgrade(self);
        keys.connect_key_pressed(move |keys, key, _, modifiers| {
            let Some(editor) = editor.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let held = gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::SHIFT_MASK
                | gdk::ModifierType::ALT_MASK;
            if modifiers.intersects(held) || editor.buffer.has_selection() {
                return glib::Propagation::Proceed;
            }
            let Some(edit) = editor.list_edit(key) else {
                return glib::Propagation::Proceed;
            };
            // An input method that is composing text gets the key first.
            if let Some(event) = keys.current_event()
                && editor.view.im_context_filter_keypress(&event)
            {
                return glib::Propagation::Stop;
            }
            editor.edit(|| match edit {
                ListEdit::NewItem(prefix) => {
                    editor.buffer.insert_at_cursor(&format!("\n{prefix}"));
                }
                ListEdit::RemoveMarker { line, start, end } => {
                    editor.replace(line, start, end, "");
                }
                ListEdit::RemoveHeading => editor.toggle_heading(),
            });
            editor
                .view
                .scroll_mark_onscreen(&editor.buffer.get_insert());
            glib::Propagation::Stop
        });
        self.view.add_controller(keys);
    }

    /// What Enter or Backspace does at the cursor beyond the usual, if anything.
    fn list_edit(&self, key: gdk::Key) -> Option<ListEdit> {
        let cursor = self.buffer.iter_at_mark(&self.buffer.get_insert());
        let (line, column) = (cursor.line(), cursor.line_offset() as usize);
        let text = self.line_text(line);
        let heading = &self.tags[HEADING..FINISHED];
        if key == gdk::Key::BackSpace
            && column == 0
            && heading.iter().any(|tag| cursor.has_tag(tag))
        {
            return Some(ListEdit::RemoveHeading);
        }
        let item = checklist::parse_line(&text)?;
        let end = item.prefix_chars();
        let remove = ListEdit::RemoveMarker {
            line,
            start: end - 2,
            end,
        };
        match key {
            gdk::Key::Return | gdk::Key::KP_Enter if column >= end => {
                // Enter on an empty item ends the list.
                let empty = item.text.trim().is_empty();
                Some(if empty {
                    remove
                } else {
                    ListEdit::NewItem(item.next_prefix())
                })
            }
            gdk::Key::BackSpace if column == end && item.is_check() => Some(remove),
            _ => None,
        }
    }

    fn connect_pointer(self: &Rc<Self>) {
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let editor = Rc::downgrade(self);
        click.connect_pressed(move |click, _, x, y| {
            if let Some(editor) = editor.upgrade()
                && let Some(line) = editor.checkbox_at(x, y)
            {
                click.set_state(gtk::EventSequenceState::Claimed);
                editor.edit(|| editor.toggle_line(line));
            }
        });
        self.view.add_controller(click);

        let motion = gtk::EventControllerMotion::new();
        let editor = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            if let Some(editor) = editor.upgrade() {
                let over = editor.checkbox_at(x, y).is_some();
                editor
                    .view
                    .set_cursor_from_name(Some(if over { "pointer" } else { "text" }));
            }
        });
        self.view.add_controller(motion);
    }

    /// The line whose checkbox is at this point of the view.
    fn checkbox_at(&self, x: f64, y: f64) -> Option<i32> {
        let widget = gtk::TextWindowType::Widget;
        let (x, y) = self
            .view
            .window_to_buffer_coords(widget, x as i32, y as i32);
        let (at, _) = self.view.line_at_y(y);
        let text = self.line_text(at.line());
        let item = checklist::parse_line(&text).filter(|item| item.is_check())?;
        let marker = self.iter_at(at.line(), item.prefix_chars() - 2);
        let area = self.view.iter_location(&marker);
        let reach = 4;
        let inside = x >= area.x() - reach
            && x <= area.x() + area.width() + reach
            && y >= area.y()
            && y <= area.y() + area.height();
        inside.then(|| at.line())
    }

    fn selected_lines(&self) -> (i32, i32) {
        match self.buffer.selection_bounds() {
            Some((start, end)) => {
                // A selection that stops at the start of a line leaves it out.
                let last = end.line() - i32::from(end.starts_line());
                (start.line(), last.max(start.line()))
            }
            None => {
                let line = self.buffer.iter_at_mark(&self.buffer.get_insert()).line();
                (line, line)
            }
        }
    }

    fn line_text(&self, line: i32) -> String {
        let (start, end) = (self.iter_at(line, 0), self.line_end(line));
        self.buffer.text(&start, &end, true).into()
    }

    fn line_end(&self, line: i32) -> gtk::TextIter {
        let mut end = self.iter_at(line, 0);
        if !end.ends_line() {
            end.forward_to_line_end();
        }
        end
    }

    /// Columns count characters.
    fn iter_at(&self, line: i32, column: usize) -> gtk::TextIter {
        self.buffer
            .iter_at_line_offset(line, column as i32)
            .unwrap_or_else(|| self.buffer.end_iter())
    }

    fn replace(&self, line: i32, start: usize, end: usize, text: &str) {
        let (mut from, mut to) = (self.iter_at(line, start), self.iter_at(line, end));
        if start != end {
            self.buffer.delete(&mut from, &mut to);
        }
        if !text.is_empty() {
            self.buffer.insert(&mut from, text);
        }
    }
}

enum ListEdit {
    NewItem(String),
    RemoveMarker { line: i32, start: usize, end: usize },
    RemoveHeading,
}

fn tags() -> Vec<gtk::TextTag> {
    let styles = Style::ALL.map(|style| {
        let tag = gtk::TextTag::builder();
        match style {
            Style::Highlight => tag.background("#ffd54a").foreground("#2b2300"),
            Style::Strike => tag.strikethrough(true),
            Style::Bold => tag.weight(700),
            Style::Italic => tag.style(pango::Style::Italic),
        }
        .build()
    });
    let headings = (1..=MAX_HEADING).map(|level| {
        let scale = match level {
            1 => 1.4,
            2 => 1.2,
            _ => 1.05,
        };
        gtk::TextTag::builder().weight(700).scale(scale).build()
    });
    let finished = gtk::TextTag::builder().strikethrough(true).build();
    styles
        .into_iter()
        .chain(headings)
        .chain([finished])
        .collect()
}

fn is_check(text: &str) -> bool {
    checklist::parse_line(text).is_some_and(|item| item.is_check())
}

fn has_style(lines: &[Line], touched: &[(usize, Range<usize>)], style: Style) -> bool {
    let mut parts = touched
        .iter()
        .filter_map(|(index, range)| lines[*index].has(range.clone(), style))
        .peekable();
    parts.peek().is_some() && parts.all(|has| has)
}

/// The lines that a range of the text covers a part of, and which part. An empty
/// range is in one line.
fn overlaps(lines: &[Line], range: &Range<usize>) -> Vec<(usize, Range<usize>)> {
    let mut found = Vec::new();
    let mut first = 0;
    for (index, line) in lines.iter().enumerate() {
        let last = first + line.chars.len();
        let (start, end) = (range.start.max(first), range.end.min(last));
        if start < end || range.is_empty() && start == end {
            found.push((index, start - first..end - first));
        }
        first = last + 1;
    }
    found
}

fn lines(looks: &[(char, Look)]) -> Vec<Line> {
    let line = |looks: &[(char, Look)]| {
        // Text that is typed before a heading or pasted in one belongs to it, but
        // a heading that is pasted in a longer line does not change that line.
        let heading = (1..=MAX_HEADING).find(|level| {
            let bit = 1 << (HEADING + usize::from(*level) - 1);
            let count = looks.iter().filter(|(_, look)| look & bit != 0).count();
            count > 0 && count * 2 >= looks.len()
        });
        let chars = looks.iter().map(|(c, look)| {
            let mut styles = rich::Styles::default();
            for style in Style::ALL {
                styles.set(style, look & (1 << style as usize) != 0);
            }
            (*c, styles)
        });
        Line {
            heading: heading.unwrap_or(0),
            chars: chars.collect(),
        }
    };
    looks.split(|(c, _)| *c == '\n').map(line).collect()
}

fn looks_of(lines: &[Line]) -> Vec<(char, Look)> {
    let mut looks = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            looks.push(('\n', 0));
        }
        let text = line.text();
        let item = checklist::parse_line(&text).filter(|item| item.kind == Kind::Done);
        let finished = item.map_or(line.chars.len(), |item| item.prefix_chars());
        let heading = match line.heading {
            0 => 0,
            level => 1 << (HEADING + usize::from(level) - 1),
        };
        for (column, (c, styles)) in line.chars.iter().enumerate() {
            let mut look = heading;
            for style in Style::ALL {
                look |= Look::from(styles.has(style)) << style as usize;
            }
            look |= Look::from(column >= finished) << FINISHED;
            looks.push((*c, look));
        }
    }
    looks
}

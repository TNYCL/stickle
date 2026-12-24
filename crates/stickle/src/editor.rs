//! The text area of a note: plain text plus clickable checklists.

use gtk::prelude::*;
use gtk::{gdk, glib};
use stickle_core::checklist::{self, DONE, Kind, OPEN};

#[derive(Clone)]
pub struct Editor {
    pub view: gtk::TextView,
    buffer: gtk::TextBuffer,
    done: gtk::TextTag,
}

impl Editor {
    pub fn new(markdown: &str) -> Editor {
        let buffer = gtk::TextBuffer::new(None);
        let done = gtk::TextTag::builder()
            .name("done")
            .strikethrough(true)
            .build();
        buffer.tag_table().add(&done);
        let view = gtk::TextView::builder()
            .buffer(&buffer)
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(10)
            .bottom_margin(14)
            .left_margin(16)
            .right_margin(16)
            .pixels_below_lines(2)
            .vexpand(true)
            .build();
        view.update_property(&[gtk::accessible::Property::Label("Note text")]);

        let editor = Editor { view, buffer, done };
        editor.set_markdown(markdown);
        editor.update_dimming();
        editor.connect_keys();
        editor.connect_pointer();
        editor
    }

    pub fn connect_changed(&self, changed: impl Fn() + 'static) {
        let editor = self.downgrade();
        self.buffer.connect_changed(move |_| {
            if let Some(editor) = editor.upgrade() {
                editor.restyle();
            }
            changed();
        });
    }

    pub fn markdown(&self) -> String {
        let (start, end) = self.buffer.bounds();
        checklist::to_markdown(&self.buffer.text(&start, &end, true))
    }

    /// Replaces the text. This is loading, not editing, so it cannot be undone.
    pub fn set_markdown(&self, markdown: &str) {
        let cursor = self.buffer.cursor_position();
        self.buffer.begin_irreversible_action();
        self.buffer.set_text(&checklist::to_display(markdown));
        self.buffer.end_irreversible_action();
        self.buffer
            .place_cursor(&self.buffer.iter_at_offset(cursor));
        self.restyle();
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
        self.done
            .set_foreground_rgba(Some(&gdk::RGBA::new(level, level, level, 0.5)));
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
        let is_check = |text: &str| checklist::parse_line(text).is_some_and(|item| item.is_check());
        let remove = lines.iter().all(|(_, text)| is_check(text));

        self.buffer.begin_user_action();
        for (line, text) in lines {
            let item = checklist::parse_line(&text);
            let indent = text.len() - text.trim_start_matches([' ', '\t']).len();
            if item.is_some() && (remove || !is_check(&text)) {
                self.replace(line, indent, indent + 2, "");
            }
            if !remove && !is_check(&text) {
                self.replace(line, indent, indent, &format!("{OPEN} "));
            }
        }
        self.buffer.end_user_action();
        self.view.grab_focus();
    }

    /// Checks or unchecks the items on the selected lines.
    pub fn toggle_done(&self) {
        let (start, end) = self.selected_lines();
        self.buffer.begin_user_action();
        for line in start..=end {
            self.toggle_line(line);
        }
        self.buffer.end_user_action();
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

    fn connect_keys(&self) {
        let keys = gtk::EventControllerKey::new();
        let editor = self.downgrade();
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
            editor.buffer.begin_user_action();
            match edit {
                ListEdit::NewItem(prefix) => {
                    editor.buffer.insert_at_cursor(&format!("\n{prefix}"));
                }
                ListEdit::RemoveMarker { line, start, end } => {
                    editor.replace(line, start, end, "");
                }
            }
            editor.buffer.end_user_action();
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

    fn connect_pointer(&self) {
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let editor = self.downgrade();
        click.connect_pressed(move |click, _, x, y| {
            if let Some(editor) = editor.upgrade()
                && let Some(line) = editor.checkbox_at(x, y)
            {
                click.set_state(gtk::EventSequenceState::Claimed);
                editor.buffer.begin_user_action();
                editor.toggle_line(line);
                editor.buffer.end_user_action();
            }
        });
        self.view.add_controller(click);

        let motion = gtk::EventControllerMotion::new();
        let editor = self.downgrade();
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

    fn restyle(&self) {
        let (start, end) = self.buffer.bounds();
        self.buffer.remove_tag(&self.done, &start, &end);
        for line in 0..self.buffer.line_count() {
            let text = self.line_text(line);
            if let Some(item) = checklist::parse_line(&text)
                && item.kind == Kind::Done
            {
                let start = self.iter_at(line, item.prefix_chars());
                let end = self.iter_at(line, text.chars().count());
                self.buffer.apply_tag(&self.done, &start, &end);
            }
        }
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
        let start = self.iter_at(line, 0);
        let mut end = start;
        if !end.ends_line() {
            end.forward_to_line_end();
        }
        self.buffer.text(&start, &end, true).into()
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

    /// Handlers on the view and the buffer must not keep them alive.
    fn downgrade(&self) -> WeakEditor {
        WeakEditor {
            view: self.view.downgrade(),
            buffer: self.buffer.downgrade(),
            done: self.done.downgrade(),
        }
    }
}

enum ListEdit {
    NewItem(String),
    RemoveMarker { line: i32, start: usize, end: usize },
}

struct WeakEditor {
    view: glib::WeakRef<gtk::TextView>,
    buffer: glib::WeakRef<gtk::TextBuffer>,
    done: glib::WeakRef<gtk::TextTag>,
}

impl WeakEditor {
    fn upgrade(&self) -> Option<Editor> {
        Some(Editor {
            view: self.view.upgrade()?,
            buffer: self.buffer.upgrade()?,
            done: self.done.upgrade()?,
        })
    }
}

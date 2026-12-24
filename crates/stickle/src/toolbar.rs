//! The toolbar that pops up over selected text.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib};

use crate::debounce::Debounce;

/// Long enough for a double click to become a triple one.
const DELAY: Duration = Duration::from_millis(150);

pub struct Toolbar {
    popover: gtk::Popover,
    view: gtk::TextView,
    timer: Debounce,
    /// A mouse button is down, so the selection is not finished.
    pressed: Cell<bool>,
    /// Closed by the person, until they select something else.
    dismissed: Cell<bool>,
    show_format: Box<dyn Fn()>,
}

impl Toolbar {
    /// The buttons run and show the window's actions. `show_format` brings those
    /// up to date with the selection. The parent is a widget around the view: a
    /// text view itself never finishes closing with a popover in it.
    pub fn new(
        view: &impl IsA<gtk::TextView>,
        parent: &impl IsA<gtk::Widget>,
        show_format: impl Fn() + 'static,
    ) -> Rc<Toolbar> {
        let view = view.upcast_ref::<gtk::TextView>().clone();
        let popover = gtk::Popover::builder()
            .child(&buttons())
            .autohide(false)
            .has_arrow(false)
            .can_focus(false)
            .position(gtk::PositionType::Top)
            .css_classes(["format-bar"])
            .build();
        popover.set_offset(0, -6);
        popover.set_parent(parent);
        parent.connect_destroy({
            let popover = popover.downgrade();
            move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.unparent();
                }
            }
        });
        let toolbar = Rc::new(Toolbar {
            popover,
            view,
            timer: Debounce::default(),
            pressed: Cell::new(false),
            dismissed: Cell::new(false),
            show_format: Box::new(show_format),
        });
        toolbar.connect_selection();
        toolbar.connect_scrolling();
        toolbar.connect_input();
        toolbar
    }

    pub fn is_shown(&self) -> bool {
        self.popover.is_visible()
    }

    /// Shows, moves or hides the toolbar shortly after something changed.
    pub fn update_later(self: &Rc<Self>) {
        if !self.view.buffer().has_selection() {
            self.popover.popdown();
            return;
        }
        let toolbar = Rc::downgrade(self);
        self.timer.schedule(DELAY, move || {
            if let Some(toolbar) = toolbar.upgrade() {
                toolbar.update();
            }
        });
    }

    fn update(&self) {
        let window = self.view.root().and_downcast::<gtk::Window>();
        let is_active = window.is_some_and(|window| window.is_active());
        let place = self
            .place()
            .filter(|_| is_active && !self.pressed.get() && !self.dismissed.get());
        if let Some(place) = place {
            (self.show_format)();
            self.popover.set_pointing_to(Some(&place));
            self.popover.popup();
        } else {
            self.popover.popdown();
        }
    }

    /// The part of the selection that can be seen, in the parent's coordinates.
    fn place(&self) -> Option<gdk::Rectangle> {
        let (start, end) = self.view.buffer().selection_bounds()?;
        let (first, last) = (
            self.view.iter_location(&start),
            self.view.iter_location(&end),
        );
        let visible = self.view.visible_rect();
        let top = first.y().max(visible.y());
        let bottom = (last.y() + last.height()).min(visible.y() + visible.height());
        if top >= bottom {
            return None;
        }
        let right = if first.y() == last.y() {
            last.x()
        } else {
            visible.x() + visible.width()
        };
        let widget = gtk::TextWindowType::Widget;
        let (x, y) = self.view.buffer_to_window_coords(widget, first.x(), top);
        let at = gtk::graphene::Point::new(x as f32, y as f32);
        let at = self.view.compute_point(&self.popover.parent()?, &at)?;
        let width = (right - first.x()).max(1);
        Some(gdk::Rectangle::new(
            at.x() as i32,
            at.y() as i32,
            width,
            bottom - top,
        ))
    }

    fn connect_selection(self: &Rc<Self>) {
        let buffer = self.view.buffer();
        let toolbar = Rc::downgrade(self);
        let changed = move || {
            if let Some(toolbar) = toolbar.upgrade() {
                toolbar.dismissed.set(false);
                toolbar.update_later();
            }
        };
        buffer.connect_has_selection_notify({
            let changed = changed.clone();
            move |_| changed()
        });
        buffer.connect_mark_set(move |buffer, _, mark| {
            if *mark == buffer.get_insert() || *mark == buffer.selection_bound() {
                changed();
            }
        });
    }

    /// Out of the way while the text scrolls, and back when it stops.
    fn connect_scrolling(self: &Rc<Self>) {
        let Some(vertical) = self.view.vadjustment() else {
            return;
        };
        let toolbar = Rc::downgrade(self);
        vertical.connect_value_changed(move |_| {
            if let Some(toolbar) = toolbar.upgrade() {
                toolbar.popover.popdown();
                toolbar.timer.cancel();
                toolbar.update_later();
            }
        });
        // The toolbar can come back right under the pointer.
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.connect_scroll(move |wheel, _, distance| {
            let step = match wheel.unit() {
                // As far as a scrolled window goes.
                gdk::ScrollUnit::Wheel => vertical.page_size().powf(2.0 / 3.0),
                _ => 1.0,
            };
            vertical.set_value(vertical.value() + distance * step);
            glib::Propagation::Stop
        });
        self.popover.add_controller(wheel);
    }

    fn connect_input(self: &Rc<Self>) {
        let pointer = gtk::EventControllerLegacy::new();
        pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
        let toolbar = Rc::downgrade(self);
        pointer.connect_event(move |_, event| {
            let Some(toolbar) = toolbar.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let kind = event.event_type();
            if matches!(
                kind,
                gdk::EventType::ButtonPress | gdk::EventType::ButtonRelease
            ) {
                toolbar.pressed.set(kind == gdk::EventType::ButtonPress);
                if event.triggers_context_menu() {
                    toolbar.dismiss();
                }
                toolbar.update_later();
            }
            glib::Propagation::Proceed
        });
        self.view.add_controller(pointer);

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let toolbar = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| match toolbar.upgrade() {
            Some(toolbar) if key == gdk::Key::Escape && toolbar.is_shown() => {
                toolbar.dismiss();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        self.view.add_controller(keys);
    }

    fn dismiss(&self) {
        self.dismissed.set(true);
        self.popover.popdown();
    }
}

fn buttons() -> gtk::Box {
    let bar = gtk::Box::builder().spacing(2).build();
    let toggle = |content: &gtk::Widget, tooltip: &str, action: &str| {
        let button = gtk::ToggleButton::builder()
            .child(content)
            .tooltip_text(tooltip)
            .action_name(action)
            .focus_on_click(false)
            .css_classes(["flat"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label(tooltip)]);
        bar.append(&button);
    };
    let letter = |markup: &str| {
        let label = gtk::Label::new(None);
        label.set_markup(markup);
        label.set_halign(gtk::Align::Center);
        label.set_valign(gtk::Align::Center);
        label.upcast::<gtk::Widget>()
    };
    let separator = || bar.append(&gtk::Separator::new(gtk::Orientation::Vertical));

    toggle(&letter("<b>B</b>"), "Bold (Ctrl+B)", "win.bold");
    toggle(&letter("<i>I</i>"), "Italic (Ctrl+I)", "win.italic");
    toggle(
        &letter("<s>\u{a0}S\u{a0}</s>"),
        "Strikethrough (Ctrl+Shift+X)",
        "win.strike",
    );
    let highlight = letter("A");
    highlight.add_css_class("highlight");
    toggle(&highlight, "Highlight (Ctrl+Shift+H)", "win.highlight");
    separator();
    toggle(&letter("<b>H</b>"), "Heading", "win.heading");
    let checkbox = gtk::Image::from_icon_name("checkbox-checked-symbolic");
    toggle(checkbox.upcast_ref(), "Checklist (Ctrl+L)", "win.checklist");
    separator();
    let to_new_note = gtk::Button::builder()
        .icon_name("window-new-symbolic")
        .tooltip_text("Move to a New Note")
        .action_name("win.move-to-new-note")
        .focus_on_click(false)
        .css_classes(["flat"])
        .build();
    bar.append(&to_new_note);
    bar
}

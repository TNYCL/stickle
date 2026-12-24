use std::cell::{Cell, OnceCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::glib::{self, clone};
use gtk::{gio, pango};
use stickle_core::rich::Style;
use stickle_core::{
    Color, DEFAULT_FONT_SIZE, MAX_FONT_SIZE, MIN_FONT_SIZE, Note, NoteId, Saved, WindowState,
    summary,
};

use crate::app::App;
use crate::debounce::Debounce;
use crate::editor::Editor;
use crate::style;
use crate::toolbar::Toolbar;

const SAVE_DELAY: Duration = Duration::from_secs(1);
const RETRY_DELAY: Duration = Duration::from_secs(5);
const FONT_STEP: u32 = 2;
/// The actions for the styles, in the order of `Style::ALL`.
const STYLE_ACTIONS: [&str; 4] = ["highlight", "strike", "bold", "italic"];

pub struct NoteWindow {
    app: Weak<App>,
    id: NoteId,
    pub window: adw::ApplicationWindow,
    editor: Rc<Editor>,
    toolbar: OnceCell<Rc<Toolbar>>,
    banner: adw::Banner,
    pin: gtk::ToggleButton,
    font_size: Cell<u32>,
    /// The editor has text that is not in the file.
    dirty: Cell<bool>,
    save_timer: Debounce,
}

impl NoteWindow {
    pub fn new(app: &Rc<App>, note: &Note, state: WindowState) -> Rc<NoteWindow> {
        let editor = Editor::new(&note.body);
        editor.cursor_to_end();

        let new = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("New Note (Ctrl+N)")
            .action_name("app.new")
            .build();
        let menu = menu_button(note.color);
        let header = adw::HeaderBar::builder()
            .show_title(false)
            .decoration_layout(close_button_only())
            .build();
        header.pack_start(&new);
        header.pack_end(&menu);
        let pin = gtk::ToggleButton::builder()
            .icon_name("view-pin-symbolic")
            .tooltip_text("Keep on Top (Ctrl+P)")
            .action_name("win.pin")
            .build();
        header.pack_end(&pin);

        let banner = adw::Banner::new("");
        banner.connect_button_clicked(|banner| banner.set_revealed(false));
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&editor.view)
            .build();
        let content = adw::ToolbarView::builder().content(&scroller).build();
        content.add_top_bar(&header);
        content.add_top_bar(&banner);
        content.add_bottom_bar(&tools());

        let window = adw::ApplicationWindow::builder()
            .application(app.gtk())
            .default_width(state.width)
            .default_height(state.height)
            .width_request(180)
            .height_request(140)
            .content(&content)
            .build();
        window.add_css_class("note");
        style::set_color(&window, note.color);
        style::follow_dark(&window);
        GtkWindowExt::set_focus(&window, Some(&editor.view));

        let this = Rc::new(NoteWindow {
            app: Rc::downgrade(app),
            id: note.id.clone(),
            window,
            editor,
            toolbar: OnceCell::new(),
            banner,
            pin,
            font_size: Cell::new(0),
            dirty: Cell::new(false),
            save_timer: Debounce::default(),
        });
        this.show_font_size(note.font_size);
        this.update_title();
        this.add_actions(note.color, state.pinned);
        this.add_format_actions();
        let toolbar = Toolbar::new(
            &this.editor.view,
            &scroller,
            clone!(
                #[weak]
                this,
                move || this.show_format()
            ),
        );
        let _ = this.toolbar.set(toolbar);
        this.connect();
        this
    }

    fn connect(self: &Rc<Self>) {
        self.editor.connect_changed(clone!(
            #[weak(rename_to = this)]
            self,
            move || {
                this.update_title();
                this.dirty.set(true);
                this.save_later(SAVE_DELAY);
                if let Some(toolbar) = this.toolbar.get() {
                    toolbar.update_later();
                }
            }
        ));
        self.window.connect_is_active_notify(clone!(
            #[weak(rename_to = this)]
            self,
            move |window| {
                if !window.is_active() {
                    this.flush();
                }
                if let Some(toolbar) = this.toolbar.get() {
                    toolbar.update_later();
                }
            }
        ));
        self.window.connect_close_request(clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_| this.close_requested()
        ));
        let resized = clone!(
            #[weak(rename_to = this)]
            self,
            move |window: &adw::ApplicationWindow| {
                if let Some(app) = this.app.upgrade() {
                    let (width, height) = window.default_size();
                    app.remember_size(&this.id, width, height);
                }
            }
        );
        self.window.connect_default_width_notify(resized.clone());
        self.window.connect_default_height_notify(resized);
        let dark = adw::StyleManager::default().connect_dark_notify(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.editor.update_dimming()
        ));
        let dark = Cell::new(Some(dark));
        self.window.connect_destroy(move |_| {
            if let Some(dark) = dark.take() {
                adw::StyleManager::default().disconnect(dark);
            }
        });
    }

    fn add_actions(self: &Rc<Self>, color: Color, pinned: bool) {
        let action = |name: &str, run: fn(&Rc<NoteWindow>)| {
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(clone!(
                #[weak(rename_to = this)]
                self,
                move |_, _| run(&this)
            ));
            self.window.add_action(&action);
        };
        action("close", |this| this.window.close());
        action("trash", |this| this.trash());
        action("move-to-new-note", |this| this.move_to_new_note());
        action("toggle-done", |this| this.editor.toggle_done());
        action("bigger", |this| {
            this.set_font_size(this.font_size.get() + FONT_STEP)
        });
        action("smaller", |this| {
            this.set_font_size(this.font_size.get() - FONT_STEP)
        });
        action("normal-size", |this| this.set_font_size(DEFAULT_FONT_SIZE));

        let initial = color.name().to_variant();
        let color =
            gio::SimpleAction::new_stateful("color", Some(glib::VariantTy::STRING), &initial);
        color.connect_activate(clone!(
            #[weak(rename_to = this)]
            self,
            move |action, name| {
                let Some(name) = name.and_then(|name| name.str()) else {
                    return;
                };
                if let Some(color) = Color::from_name(name) {
                    action.set_state(&name.to_variant());
                    this.set_color(color);
                }
            }
        ));
        self.window.add_action(&color);

        let pin = gio::SimpleAction::new_stateful("pin", None, &pinned.to_variant());
        pin.connect_activate(clone!(
            #[weak(rename_to = this)]
            self,
            move |action, _| {
                let pinned = action
                    .state()
                    .and_then(|state| state.get())
                    .unwrap_or(false);
                if let Some(app) = this.app.upgrade() {
                    app.set_pinned(&this.id, !pinned);
                }
            }
        ));
        self.window.add_action(&pin);
    }

    /// The buttons of the toolbar show the state of these.
    fn add_format_actions(self: &Rc<Self>) {
        let toggle = |name: &str, run: Box<dyn Fn(&Editor)>| {
            let action = gio::SimpleAction::new_stateful(name, None, &false.to_variant());
            action.connect_activate(clone!(
                #[weak(rename_to = this)]
                self,
                move |_, _| {
                    run(&this.editor);
                    this.show_format();
                }
            ));
            self.window.add_action(&action);
        };
        for (name, style) in STYLE_ACTIONS.into_iter().zip(Style::ALL) {
            toggle(name, Box::new(move |editor| editor.toggle_style(style)));
        }
        toggle("heading", Box::new(Editor::toggle_heading));
        toggle("checklist", Box::new(Editor::toggle_checklist));
    }

    fn show_format(&self) {
        let format = self.editor.format();
        let show = |name: &str, on: bool| self.window.change_action_state(name, &on.to_variant());
        for (name, on) in STYLE_ACTIONS.into_iter().zip(format.styles) {
            show(name, on);
        }
        show("heading", format.heading);
        show("checklist", format.checklist);
    }

    fn move_to_new_note(self: &Rc<Self>) {
        let (Some(app), Some(text)) = (self.app.upgrade(), self.editor.selected_markdown()) else {
            return;
        };
        // The text leaves this note only once it is saved in the other.
        if app.new_note().is_some_and(|new| new.fill(&text)) {
            self.editor.delete_moved();
            self.flush();
        }
    }

    /// Puts text in a new note and saves it.
    fn fill(self: &Rc<Self>, markdown: &str) -> bool {
        self.editor.set_markdown(markdown);
        self.editor.cursor_to_end();
        self.update_title();
        self.dirty.set(true);
        self.flush()
    }

    pub fn id(&self) -> &NoteId {
        &self.id
    }

    /// Pinning needs the GNOME extension. Without it there is no button.
    pub fn set_can_pin(&self, can_pin: bool) {
        self.pin.set_visible(can_pin);
        let action = self.window.lookup_action("pin");
        if let Some(action) = action.and_downcast::<gio::SimpleAction>() {
            action.set_enabled(can_pin);
        }
    }

    pub fn show_pinned(&self, pinned: bool) {
        self.window.change_action_state("pin", &pinned.to_variant());
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty.get()
    }

    /// Writes unsaved text now. On failure says so in the note, tries again
    /// later and returns false.
    pub fn flush(self: &Rc<Self>) -> bool {
        self.save_timer.cancel();
        if !self.dirty.get() {
            return true;
        }
        let body = self.editor.markdown();
        self.edit(move |note| note.body = body)
    }

    fn edit(self: &Rc<Self>, change: impl FnOnce(&mut Note)) -> bool {
        let Some(app) = self.app.upgrade() else {
            return false;
        };
        let result = app.store().borrow_mut().edit(&self.id, change);
        match result {
            Ok(saved) => {
                // The note may have been saved for its color or size alone.
                let current = app
                    .store()
                    .borrow()
                    .get(&self.id)
                    .map(|note| note.body.clone());
                if current.is_some_and(|body| body == self.editor.markdown()) {
                    self.dirty.set(false);
                }
                if let Saved::Conflict(_) = saved {
                    self.warn("Also changed elsewhere. That version is now a separate note.");
                    // Stays until dismissed; the next save is a second away.
                    self.banner.set_button_label(Some("OK"));
                } else if self.banner.button_label().is_none() {
                    self.banner.set_revealed(false);
                }
                app.notes_changed();
                true
            }
            Err(error) => {
                self.dirty.set(true);
                self.warn(&format!("Not saved: {error}"));
                self.save_later(RETRY_DELAY);
                false
            }
        }
    }

    fn save_later(self: &Rc<Self>, delay: Duration) {
        let this = Rc::downgrade(self);
        self.save_timer.schedule(delay, move || {
            if let Some(this) = this.upgrade() {
                this.flush();
            }
        });
    }

    fn warn(&self, message: &str) {
        self.banner.set_title(message);
        self.banner.set_button_label(None);
        self.banner.set_revealed(true);
    }

    /// Shows what is in the store after another program changed the file.
    pub fn reload(&self, note: &Note) {
        self.editor.set_markdown(&note.body);
        style::set_color(&self.window, note.color);
        self.window
            .change_action_state("color", &note.color.name().to_variant());
        self.show_font_size(note.font_size);
        self.update_title();
    }

    fn close_requested(self: &Rc<Self>) -> glib::Propagation {
        if self.flush() {
            if let Some(app) = self.app.upgrade() {
                app.note_closed(&self.id);
            }
            return glib::Propagation::Proceed;
        }
        let dialog = adw::AlertDialog::new(
            Some("Close Without Saving?"),
            Some(
                "Stickle could not save this note. What you typed since the last save will be lost.",
            ),
        );
        dialog.add_responses(&[("cancel", "Keep Open"), ("close", "Close")]);
        dialog.set_response_appearance("close", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.connect_response(
            Some("close"),
            clone!(
                #[weak(rename_to = this)]
                self,
                move |_, _| {
                    this.save_timer.cancel();
                    if let Some(app) = this.app.upgrade() {
                        app.note_closed(&this.id);
                    }
                    this.window.destroy();
                }
            ),
        );
        dialog.present(Some(&self.window));
        glib::Propagation::Stop
    }

    fn trash(self: &Rc<Self>) {
        if !self.flush() {
            return;
        }
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if let Err(error) = app.trash(&self.id) {
            self.warn(&format!("Not moved to the trash: {error}"));
        }
    }

    fn set_color(self: &Rc<Self>, color: Color) {
        style::set_color(&self.window, color);
        self.edit(|note| note.color = color);
        if let Some(app) = self.app.upgrade() {
            app.remember_color(color);
        }
    }

    fn set_font_size(self: &Rc<Self>, size: u32) {
        let size = size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.show_font_size(size);
        self.edit(|note| note.font_size = size);
    }

    fn show_font_size(&self, size: u32) {
        let old = self.font_size.replace(size);
        self.editor.view.remove_css_class(&style::font_class(old));
        self.editor.view.add_css_class(&style::font_class(size));
    }

    /// The title is not drawn in the note, but the window list shows it.
    fn update_title(&self) {
        let (title, _) = summary(&self.editor.markdown());
        let title: String = title.chars().take(60).collect();
        let shown = if title.is_empty() { "New Note" } else { &title };
        self.window.set_title(Some(shown));
    }
}

fn tools() -> gtk::Box {
    let button = |label: &str, tooltip: &str, action: &str| {
        let label = gtk::Label::new(Some(label));
        label.set_ellipsize(pango::EllipsizeMode::None);
        gtk::Button::builder()
            .child(&label)
            .tooltip_text(tooltip)
            .action_name(action)
            .css_classes(["flat"])
            .build()
    };
    let checklist = gtk::Button::builder()
        .icon_name("checkbox-checked-symbolic")
        .tooltip_text("Checklist (Ctrl+L)")
        .action_name("win.checklist")
        .css_classes(["flat"])
        .build();
    let tools = gtk::Box::builder()
        .css_classes(["tools"])
        .spacing(2)
        .build();
    tools.append(&checklist);
    tools.append(&button("A−", "Smaller Text (Ctrl+−)", "win.smaller"));
    tools.append(&button("A+", "Larger Text (Ctrl++)", "win.bigger"));
    tools
}

fn menu_button(color: Color) -> gtk::MenuButton {
    let menu = gio::Menu::new();
    let colors = gio::Menu::new();
    let item = gio::MenuItem::new(None, None);
    item.set_attribute_value("custom", Some(&"colors".to_variant()));
    colors.append_item(&item);
    menu.append_section(None, &colors);
    let actions = gio::Menu::new();
    actions.append(Some("All Notes"), Some("app.overview"));
    actions.append(Some("Move to Trash"), Some("win.trash"));
    menu.append_section(None, &actions);

    let swatches = gtk::Box::builder()
        .spacing(6)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    swatches.set_margin_start(6);
    swatches.set_margin_end(6);
    for choice in Color::ALL {
        let swatch = gtk::ToggleButton::builder()
            .css_classes(["swatch", choice.name()])
            .tooltip_text(color_label(choice))
            .active(choice == color)
            .action_name("win.color")
            .action_target(&choice.name().to_variant())
            .build();
        swatches.append(&swatch);
    }
    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.add_child(&swatches, "colors");
    gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text("Note Menu")
        .popover(&popover)
        .build()
}

fn color_label(color: Color) -> &'static str {
    match color {
        Color::Yellow => "Yellow",
        Color::Orange => "Orange",
        Color::Pink => "Pink",
        Color::Purple => "Purple",
        Color::Blue => "Blue",
        Color::Green => "Green",
        Color::Gray => "Gray",
    }
}

/// A note only needs a close button, on the side where the desktop has it.
fn close_button_only() -> &'static str {
    let layout = gtk::Settings::default().and_then(|settings| settings.gtk_decoration_layout());
    let on_left = layout.is_some_and(|layout| {
        layout
            .split(':')
            .next()
            .is_some_and(|left| left.contains("close"))
    });
    if on_left { "close:" } else { ":close" }
}

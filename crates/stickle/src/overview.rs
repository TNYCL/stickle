use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::glib::{self, clone};
use gtk::{gio, pango};
use stickle_core::{Note, NoteId, matches, summary};

use crate::app::App;
use crate::style;

/// The window with all notes, and the trash.
pub struct Overview {
    app: Weak<App>,
    pub window: adw::ApplicationWindow,
    search: gtk::SearchEntry,
    trash: gtk::ToggleButton,
    trash_bar: adw::Banner,
    error_bar: adw::Banner,
    cards: gtk::FlowBox,
    pages: gtk::Stack,
    empty: adw::StatusPage,
    /// The note behind each card, in order.
    shown: RefCell<Vec<NoteId>>,
    in_trash: Cell<bool>,
}

impl Overview {
    pub fn new(app: &Rc<App>) -> Rc<Overview> {
        let new = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("New Note (Ctrl+N)")
            .action_name("app.new")
            .build();
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Search notes")
            .hexpand(true)
            .build();
        let trash = gtk::ToggleButton::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Trash")
            .build();
        let menu = gio::Menu::new();
        menu.append(Some("Open Notes Folder"), Some("app.open-folder"));
        menu.append(Some("Quit"), Some("app.quit"));
        let menu = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text("Main Menu")
            .menu_model(&menu)
            .primary(true)
            .build();
        let title = adw::Clamp::builder()
            .maximum_size(420)
            .child(&search)
            .build();
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        header.pack_start(&new);
        header.pack_end(&menu);
        header.pack_end(&trash);

        let trash_bar = adw::Banner::new("Notes here are deleted after 30 days");
        trash_bar.set_button_label(Some("Empty Trash"));
        let error_bar = adw::Banner::new("");

        let cards = gtk::FlowBox::builder()
            .homogeneous(true)
            .selection_mode(gtk::SelectionMode::None)
            .min_children_per_line(1)
            .max_children_per_line(6)
            .row_spacing(12)
            .column_spacing(12)
            .margin_top(18)
            .margin_bottom(18)
            .margin_start(18)
            .margin_end(18)
            .valign(gtk::Align::Start)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&cards)
            .build();
        let empty = adw::StatusPage::new();
        let pages = gtk::Stack::builder().vexpand(true).build();
        pages.add_named(&scroller, Some("cards"));
        pages.add_named(&empty, Some("empty"));

        let content = adw::ToolbarView::builder().content(&pages).build();
        content.add_top_bar(&header);
        content.add_top_bar(&error_bar);
        content.add_top_bar(&trash_bar);
        let window = adw::ApplicationWindow::builder()
            .application(app.gtk())
            .title("All Notes")
            .default_width(760)
            .default_height(560)
            .width_request(360)
            .height_request(300)
            .content(&content)
            .build();
        style::follow_dark(&window);
        search.set_key_capture_widget(Some(&window));

        let this = Rc::new(Overview {
            app: Rc::downgrade(app),
            window,
            search,
            trash,
            trash_bar,
            error_bar,
            cards,
            pages,
            empty,
            shown: RefCell::default(),
            in_trash: Cell::new(false),
        });
        this.connect();
        this.refresh();
        this
    }

    fn connect(self: &Rc<Self>) {
        self.search.connect_search_changed(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.refresh()
        ));
        // Typing anywhere searches. The entry then needs the focus, or a space
        // would open the note that has it.
        self.search.connect_changed(|search| {
            let text = search.delegate().and_downcast::<gtk::Text>();
            if let Some(text) = text.filter(|text| !text.has_focus() && text.text_length() > 0) {
                text.grab_focus_without_selecting();
            }
        });
        self.trash.connect_toggled(clone!(
            #[weak(rename_to = this)]
            self,
            move |button| {
                this.in_trash.set(button.is_active());
                this.refresh();
            }
        ));
        self.trash_bar.connect_button_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.confirm_empty_trash()
        ));
        self.cards.connect_child_activated(clone!(
            #[weak(rename_to = this)]
            self,
            move |_, child| {
                let id = this.shown.borrow().get(child.index() as usize).cloned();
                if let (false, Some(id), Some(app)) = (this.in_trash.get(), id, this.app.upgrade())
                {
                    app.open_note(&id);
                }
            }
        ));
        self.window.connect_close_request(clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_| {
                if let Some(app) = this.app.upgrade() {
                    app.overview_closed();
                }
                glib::Propagation::Proceed
            }
        ));
        let close = gio::SimpleAction::new("close", None);
        close.connect_activate(clone!(
            #[weak(rename_to = this)]
            self,
            move |_, _| this.window.close()
        ));
        self.window.add_action(&close);
    }

    pub fn refresh(self: &Rc<Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let in_trash = self.in_trash.get();
        let all = if in_trash {
            let trashed = app.store().borrow().trashed();
            trashed.unwrap_or_else(|error| {
                self.show_error(&format!("Could not read the trash: {error}"));
                Vec::new()
            })
        } else {
            app.store().borrow().recent().into_iter().cloned().collect()
        };
        let query = self.search.text();
        let found: Vec<_> = all.iter().filter(|note| matches(note, &query)).collect();

        self.cards.remove_all();
        for note in &found {
            self.cards.append(&self.card(note));
        }
        self.shown
            .replace(found.iter().map(|note| note.id.clone()).collect());
        self.trash_bar.set_revealed(in_trash && !all.is_empty());

        let (icon, title, text) = match (all.is_empty(), in_trash) {
            (false, _) => ("system-search-symbolic", "No Matches", "Try other words."),
            (true, true) => ("user-trash-symbolic", "Trash Is Empty", ""),
            (true, false) => (
                "document-edit-symbolic",
                "No Notes Yet",
                "Press Ctrl+N to write one.",
            ),
        };
        self.empty.set_icon_name(Some(icon));
        self.empty.set_title(title);
        self.empty.set_description(Some(text));
        self.pages
            .set_visible_child_name(if found.is_empty() { "empty" } else { "cards" });
    }

    fn card(self: &Rc<Self>, note: &Note) -> gtk::FlowBoxChild {
        let (title, rest) = summary(&note.body);
        let label = |text: &str, lines: i32, class: &str| {
            gtk::Label::builder()
                .label(text)
                .css_classes([class])
                .xalign(0.0)
                .yalign(0.0)
                .wrap(true)
                .wrap_mode(pango::WrapMode::WordChar)
                .natural_wrap_mode(gtk::NaturalWrapMode::None)
                .ellipsize(pango::EllipsizeMode::End)
                .lines(lines)
                .width_chars(16)
                .max_width_chars(16)
                .build()
        };
        let preview: Vec<_> = rest.lines().take(5).collect();
        let preview = label(&preview.join("\n"), 5, "preview");
        preview.set_vexpand(true);

        let bottom = gtk::Box::builder().spacing(2).build();
        let when = if self.in_trash.get() {
            note.trashed
        } else {
            None
        };
        let date = label(&format_date(when.unwrap_or(note.modified)), 1, "date");
        date.set_hexpand(true);
        date.set_valign(gtk::Align::Center);
        date.set_width_chars(-1);
        bottom.append(&date);
        if self.in_trash.get() {
            bottom.append(&self.card_button("edit-undo-symbolic", "Restore", note, Self::restore));
            bottom.append(&self.card_button(
                "edit-delete-symbolic",
                "Delete Forever",
                note,
                Self::confirm_delete,
            ));
        } else {
            bottom.append(&self.card_button(
                "user-trash-symbolic",
                "Move to Trash",
                note,
                Self::move_to_trash,
            ));
        }

        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .height_request(150)
            .build();
        card.append(&label(&title, 2, "heading"));
        card.append(&preview);
        card.append(&bottom);
        let child = gtk::FlowBoxChild::builder()
            .child(&card)
            .css_classes(["note-card", note.color.name()])
            .build();
        child.update_property(&[gtk::accessible::Property::Label(&title)]);
        child
    }

    fn card_button(
        self: &Rc<Self>,
        icon: &str,
        tooltip: &str,
        note: &Note,
        run: fn(&Rc<Self>, &Rc<App>, &NoteId),
    ) -> gtk::Button {
        let button = gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(tooltip)
            .css_classes(["flat", "circular"])
            .build();
        let id = note.id.clone();
        button.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                if let Some(app) = this.app.upgrade() {
                    run(&this, &app, &id);
                }
            }
        ));
        button
    }

    fn move_to_trash(self: &Rc<Self>, app: &Rc<App>, id: &NoteId) {
        self.report(app.trash(id), "move the note to the trash");
    }

    fn restore(self: &Rc<Self>, app: &Rc<App>, id: &NoteId) {
        let restored = app.store().borrow_mut().restore(id);
        self.report(restored.map(|_| ()), "restore the note");
        app.notes_changed();
    }

    fn confirm_delete(self: &Rc<Self>, _: &Rc<App>, id: &NoteId) {
        let id = id.clone();
        self.confirm("Delete This Note Forever?", "Delete", move |this, app| {
            let deleted = app.store().borrow_mut().delete_forever(&id);
            this.report(deleted, "delete the note");
        });
    }

    fn confirm_empty_trash(self: &Rc<Self>) {
        self.confirm(
            "Delete All Notes in the Trash?",
            "Empty Trash",
            |this, app| {
                let result = app.store().borrow().trashed().and_then(|notes| {
                    let mut store = app.store().borrow_mut();
                    notes
                        .iter()
                        .try_for_each(|note| store.delete_forever(&note.id))
                });
                this.report(result, "empty the trash");
            },
        );
    }

    fn confirm(
        self: &Rc<Self>,
        question: &str,
        button: &str,
        run: impl Fn(&Rc<Self>, &Rc<App>) + 'static,
    ) {
        let dialog = adw::AlertDialog::new(Some(question), Some("This cannot be undone."));
        dialog.add_responses(&[("cancel", "Cancel"), ("delete", button)]);
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.connect_response(
            Some("delete"),
            clone!(
                #[weak(rename_to = this)]
                self,
                move |_, _| {
                    if let Some(app) = this.app.upgrade() {
                        run(&this, &app);
                        this.refresh();
                    }
                }
            ),
        );
        dialog.present(Some(&self.window));
    }

    fn report(&self, result: std::io::Result<()>, what: &str) {
        match result {
            Ok(()) => self.error_bar.set_revealed(false),
            Err(error) => self.show_error(&format!("Could not {what}: {error}")),
        }
    }

    pub fn show_error(&self, message: &str) {
        self.error_bar.set_title(message);
        self.error_bar.set_revealed(true);
    }
}

fn format_date(time: jiff::Timestamp) -> String {
    glib::DateTime::from_unix_local(time.as_second())
        .and_then(|time| time.format("%-d %b %Y %H:%M"))
        .map_or_else(|_| String::new(), Into::into)
}

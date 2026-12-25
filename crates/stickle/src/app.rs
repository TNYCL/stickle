use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib::{self, clone};
use gtk::{gdk, gio};
use stickle_core::{Change, Color, NoteId, State, Store};

use crate::debounce::Debounce;
use crate::note_window::NoteWindow;
use crate::overview::Overview;
use crate::shell::{Event, Shell, window_path};
use crate::style;

pub const APP_ID: &str = "io.github.tnycl.Stickle";

/// Everything the windows share. Lives as long as the process.
pub struct App {
    gtk: adw::Application,
    store: RefCell<Store>,
    state: RefCell<State>,
    state_path: PathBuf,
    state_timer: Debounce,
    windows: RefCell<HashMap<NoteId, Rc<NoteWindow>>>,
    overview: RefCell<Option<Rc<Overview>>>,
    overview_timer: Debounce,
    monitor: OnceCell<gio::FileMonitor>,
    rescan_timer: Debounce,
    shell: OnceCell<Shell>,
    /// The extension is running, so notes can be pinned.
    can_pin: Cell<bool>,
    started: Cell<bool>,
}

pub fn run() -> glib::ExitCode {
    let gtk = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let option = |name: &str, letter: u8, text: &str| {
        let (flags, arg) = (glib::OptionFlags::NONE, glib::OptionArg::None);
        gtk.add_main_option(name, letter.into(), flags, arg, text, None);
    };
    option("new", b'n', "Write a new note");
    option("list", b'l', "Show all notes");
    option("version", b'v', "Print the version");

    let app: Rc<OnceCell<Rc<App>>> = Rc::default();
    gtk.connect_startup(clone!(
        #[strong]
        app,
        move |gtk| {
            style::load();
            gtk::Window::set_default_icon_name(APP_ID);
            match App::new(gtk) {
                Ok(new) => {
                    let _ = app.set(new);
                }
                Err(error) => show_startup_error(gtk, &error),
            }
        }
    ));
    gtk.connect_command_line(clone!(
        #[strong]
        app,
        move |_, command| {
            if let Some(app) = app.get() {
                let options = command.options_dict();
                app.show(options.contains("new"), options.contains("list"));
            }
            glib::ExitCode::SUCCESS
        }
    ));
    gtk.connect_shutdown(move |_| {
        if let Some(app) = app.get() {
            app.flush();
        }
    });
    gtk.run()
}

impl App {
    fn new(gtk: &adw::Application) -> io::Result<Rc<App>> {
        let mut store = Store::open(&glib::user_data_dir().join("stickle"))?;
        // Trouble with old copies must not keep the notes from opening.
        if let Err(error) = store.back_up(jiff::ZonedDateTime::now().date()) {
            glib::g_warning!("stickle", "No backup made: {error}");
        }
        if let Err(error) = store.purge_trash(jiff::Timestamp::now()) {
            glib::g_warning!("stickle", "Old trash not deleted: {error}");
        }
        let state_path = glib::user_state_dir().join("stickle/state.json");
        let mut state = State::load(&state_path);
        state.windows.retain(|id, _| store.get(id).is_some());

        let app = Rc::new(App {
            gtk: gtk.clone(),
            store: RefCell::new(store),
            state: RefCell::new(state),
            state_path,
            state_timer: Debounce::default(),
            windows: RefCell::default(),
            overview: RefCell::default(),
            overview_timer: Debounce::default(),
            monitor: OnceCell::new(),
            rescan_timer: Debounce::default(),
            shell: OnceCell::new(),
            can_pin: Cell::new(false),
            started: Cell::new(false),
        });
        app.add_actions();
        app.connect_shell();
        app.watch_folder();
        app.back_up_daily();
        app.quit_on_signals();
        Ok(app)
    }

    pub fn gtk(&self) -> &adw::Application {
        &self.gtk
    }

    pub fn store(&self) -> &RefCell<Store> {
        &self.store
    }

    /// Handles a launch. The first one brings back the notes that were open.
    fn show(self: &Rc<Self>, new: bool, list: bool) {
        let restored = !self.started.replace(true) && self.reopen_notes();
        if new && restored {
            // The shell focuses whichever window comes up last, and that has to
            // be the new note.
            let app = Rc::downgrade(self);
            glib::timeout_add_local_once(Duration::from_millis(250), move || {
                if let Some(app) = app.upgrade() {
                    app.new_note();
                }
            });
        } else if new {
            self.new_note();
        } else if list || !(restored || self.store.borrow().recent().is_empty()) {
            self.show_overview();
        } else if !restored {
            self.new_note();
        }
    }

    fn reopen_notes(self: &Rc<Self>) -> bool {
        let state = self.state.borrow();
        let open = state.windows.iter().filter(|(_, window)| window.open);
        let open: Vec<_> = open.map(|(id, _)| id.clone()).collect();
        drop(state);
        for id in &open {
            self.open_note(id);
        }
        !open.is_empty()
    }

    pub fn new_note(self: &Rc<Self>) -> Option<Rc<NoteWindow>> {
        let color = {
            let store = self.store.borrow();
            let windows = self.windows.borrow();
            let open: Vec<_> = windows
                .keys()
                .filter_map(|id| store.get(id))
                .map(|note| note.color)
                .collect();
            Color::for_new_note(self.state.borrow().last_color, &open)
        };
        self.state.borrow_mut().last_color = Some(color);
        let id = self.store.borrow_mut().create(color);
        self.open_note(&id);
        self.windows.borrow().get(&id).cloned()
    }

    pub fn open_note(self: &Rc<Self>, id: &NoteId) {
        let open = self.windows.borrow().get(id).cloned();
        if let Some(open) = open {
            open.window.present();
            return;
        }
        let Some(note) = self.store.borrow().get(id).cloned() else {
            return;
        };
        let state = {
            let mut state = self.state.borrow_mut();
            let window = state.windows.entry(id.clone()).or_default();
            window.open = true;
            *window
        };
        let window = NoteWindow::new(self, &note, state);
        window.set_can_pin(self.can_pin.get());
        if let Some(shell) = self.shell.get() {
            shell.open(&window_path(&self.gtk, &window.window), &state);
        }
        self.windows.borrow_mut().insert(id.clone(), window.clone());
        // Not present(): the shell focuses a new window by itself, but when asked
        // for it several times at launch it turns some down and announces them.
        window.window.set_visible(true);
        self.save_state_later();
    }

    /// The person closed the note, so it stays closed next time.
    pub fn note_closed(self: &Rc<Self>, id: &NoteId) {
        self.windows.borrow_mut().remove(id);
        let discarded = self.store.borrow_mut().discard_if_blank(id);
        let mut state = self.state.borrow_mut();
        if discarded.unwrap_or(false) {
            state.windows.remove(id);
        } else if let Some(window) = state.windows.get_mut(id) {
            window.open = false;
        }
        drop(state);
        self.save_state_later();
        self.notes_changed();
    }

    pub fn trash(self: &Rc<Self>, id: &NoteId) -> io::Result<()> {
        let open = self.windows.borrow().get(id).cloned();
        if let Some(open) = &open
            && !open.flush()
        {
            return Err(io::Error::other("its latest text is not saved"));
        }
        self.store.borrow_mut().trash(id)?;
        self.drop_window(id);
        self.notes_changed();
        Ok(())
    }

    /// Closes the window of a note that is gone.
    fn drop_window(self: &Rc<Self>, id: &NoteId) {
        let open = self.windows.borrow_mut().remove(id);
        if let Some(open) = open {
            open.window.destroy();
        }
        self.state.borrow_mut().windows.remove(id);
        self.save_state_later();
    }

    fn show_overview(self: &Rc<Self>) {
        let open = self.overview.borrow().clone();
        let overview = open.unwrap_or_else(|| {
            let overview = Overview::new(self);
            self.overview.replace(Some(overview.clone()));
            overview
        });
        overview.window.present();
    }

    pub fn overview_closed(&self) {
        self.overview.take();
    }

    pub fn notes_changed(self: &Rc<Self>) {
        let app = Rc::downgrade(self);
        self.overview_timer
            .schedule(Duration::from_millis(50), move || {
                let overview = app.upgrade().and_then(|app| app.overview.borrow().clone());
                if let Some(overview) = overview {
                    overview.refresh();
                }
            });
    }

    pub fn remember_size(self: &Rc<Self>, id: &NoteId, width: i32, height: i32) {
        if let Some(window) = self.state.borrow_mut().windows.get_mut(id) {
            (window.width, window.height) = (width, height);
        }
        self.save_state_later();
    }

    /// Pins a note or lets it go, by its button or shortcut.
    pub fn set_pinned(self: &Rc<Self>, id: &NoteId, pinned: bool) {
        let window = self.windows.borrow().get(id).cloned();
        if let (Some(shell), Some(window)) = (self.shell.get(), window) {
            shell.set_above(&window_path(&self.gtk, &window.window), pinned);
            self.pinned_changed(&window, pinned);
        }
    }

    fn pinned_changed(self: &Rc<Self>, window: &NoteWindow, pinned: bool) {
        window.show_pinned(pinned);
        if let Some(state) = self.state.borrow_mut().windows.get_mut(window.id()) {
            state.pinned = pinned;
        }
        self.save_state_later();
    }

    fn connect_shell(self: &Rc<Self>) {
        let app = Rc::downgrade(self);
        let shell = Shell::connect(&self.gtk, move |event| {
            if let Some(app) = app.upgrade() {
                app.shell_event(event);
            }
        });
        if let Some(shell) = shell {
            let _ = self.shell.set(shell);
        }
    }

    fn shell_event(self: &Rc<Self>, event: Event) {
        let windows: Vec<_> = self.windows.borrow().values().cloned().collect();
        let find = |path: String| {
            let is_it = |window: &&Rc<NoteWindow>| window_path(&self.gtk, &window.window) == path;
            windows.iter().find(is_it)
        };
        match event {
            Event::Available => {
                self.can_pin.set(true);
                for window in &windows {
                    window.set_can_pin(true);
                    // The extension starts over after the screen was locked.
                    let state = self.state.borrow().windows.get(window.id()).copied();
                    if let (Some(shell), Some(state)) = (self.shell.get(), state) {
                        let path = window_path(&self.gtk, &window.window);
                        shell.set_above(&path, state.pinned);
                    }
                }
            }
            Event::Gone => {
                self.can_pin.set(false);
                windows.iter().for_each(|window| window.set_can_pin(false));
            }
            Event::AboveChanged(path, above) => {
                if let Some(window) = find(path) {
                    self.pinned_changed(window, above);
                }
            }
            Event::Moved(path, position) => {
                if let Some(window) = find(path)
                    && let Some(state) = self.state.borrow_mut().windows.get_mut(window.id())
                {
                    state.position = Some(position);
                }
                self.save_state_later();
            }
        }
    }

    /// The next new note gets a different color than this one.
    pub fn remember_color(self: &Rc<Self>, color: Color) {
        self.state.borrow_mut().last_color = Some(color);
        self.save_state_later();
    }

    fn save_state_later(self: &Rc<Self>) {
        let app = Rc::downgrade(self);
        self.state_timer
            .schedule(Duration::from_millis(500), move || {
                if let Some(app) = app.upgrade() {
                    app.save_state();
                }
            });
    }

    fn save_state(&self) {
        if let Err(error) = self.state.borrow().save(&self.state_path) {
            glib::g_warning!("stickle", "Window sizes not saved: {error}");
        }
    }

    /// Writes everything that is waiting. Returns the notes that failed.
    fn flush(&self) -> Vec<Rc<NoteWindow>> {
        let windows: Vec<_> = self.windows.borrow().values().cloned().collect();
        self.state_timer.cancel();
        self.save_state();
        windows
            .into_iter()
            .filter(|window| !window.flush())
            .collect()
    }

    fn quit(&self) {
        match self.flush().first() {
            Some(unsaved) => unsaved.window.present(),
            None => self.gtk.quit(),
        }
    }

    fn add_actions(self: &Rc<Self>) {
        let action = |name: &str, run: fn(&Rc<App>)| {
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(clone!(
                #[weak(rename_to = app)]
                self,
                move |_, _| run(&app)
            ));
            self.gtk.add_action(&action);
        };
        action("new", |app| {
            app.new_note();
        });
        action("overview", |app| app.show_overview());
        action("open-folder", |app| app.open_folder());
        action("quit", |app| app.quit());
        for (action, keys) in [
            ("app.new", &["<Control>n"][..]),
            ("app.overview", &["<Control><Shift>f"]),
            ("app.quit", &["<Control>q"]),
            ("win.close", &["<Control>w"]),
            ("win.checklist", &["<Control>l"]),
            ("win.bold", &["<Control>b"]),
            ("win.italic", &["<Control>i"]),
            ("win.strike", &["<Control><Shift>x"]),
            ("win.highlight", &["<Control><Shift>h"]),
            ("win.pin", &["<Control>p"]),
            ("win.toggle-done", &["<Control>Return", "<Control>KP_Enter"]),
            (
                "win.bigger",
                &["<Control>plus", "<Control>equal", "<Control>KP_Add"],
            ),
            ("win.smaller", &["<Control>minus", "<Control>KP_Subtract"]),
            ("win.normal-size", &["<Control>0", "<Control>KP_0"]),
        ] {
            self.gtk.set_accels_for_action(action, keys);
        }
    }

    fn open_folder(self: &Rc<Self>) {
        let folder = gio::File::for_path(self.store.borrow().notes_dir());
        let overview = self.overview.borrow().clone();
        let parent = overview.as_ref().map(|overview| &overview.window);
        let launcher = gtk::FileLauncher::new(Some(&folder));
        launcher.launch(
            parent,
            gio::Cancellable::NONE,
            clone!(
                #[weak(rename_to = app)]
                self,
                move |result| {
                    let overview = app.overview.borrow().clone();
                    if let (Err(error), Some(overview)) = (result, overview) {
                        overview.show_error(&format!("Could not open the folder: {error}"));
                    }
                }
            ),
        );
    }

    /// Follows changes from other programs, such as a sync client.
    fn watch_folder(self: &Rc<Self>) {
        let folder = gio::File::for_path(self.store.borrow().notes_dir());
        let monitor =
            folder.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE);
        let Ok(monitor) = monitor else {
            glib::g_warning!("stickle", "Changes by other programs will not show up");
            return;
        };
        monitor.connect_changed(clone!(
            #[weak(rename_to = app)]
            self,
            move |_, _, _, _| {
                let weak = Rc::downgrade(&app);
                app.rescan_timer
                    .schedule(Duration::from_millis(300), move || {
                        if let Some(app) = weak.upgrade() {
                            app.rescan();
                        }
                    });
            }
        ));
        let _ = self.monitor.set(monitor);
    }

    fn rescan(self: &Rc<Self>) {
        let windows = self.windows.borrow().clone();
        let is_busy = |id: &NoteId| windows.get(id).is_some_and(|window| window.is_dirty());
        let changes = self.store.borrow_mut().rescan(is_busy);
        let changes = match changes {
            Ok(changes) if changes.is_empty() => return,
            Ok(changes) => changes,
            Err(error) => {
                glib::g_warning!("stickle", "Notes folder not read: {error}");
                return;
            }
        };
        for change in changes {
            match change {
                Change::Added(_) => {}
                Change::Updated(id) => {
                    let note = self.store.borrow().get(&id).cloned();
                    if let (Some(window), Some(note)) = (windows.get(&id), note) {
                        window.reload(&note);
                    }
                }
                Change::Removed(id) => self.drop_window(&id),
            }
        }
        self.notes_changed();
    }

    /// Covers sessions that run for days. A new day needs at most an hour.
    fn back_up_daily(self: &Rc<Self>) {
        glib::timeout_add_seconds_local(
            3600,
            clone!(
                #[weak(rename_to = app)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    if let Err(error) = app
                        .store
                        .borrow()
                        .back_up(jiff::ZonedDateTime::now().date())
                    {
                        glib::g_warning!("stickle", "No backup made: {error}");
                    }
                    glib::ControlFlow::Continue
                }
            ),
        );
    }

    /// Logging out or stopping the process saves first.
    fn quit_on_signals(self: &Rc<Self>) {
        const SIGHUP: i32 = 1;
        const SIGINT: i32 = 2;
        const SIGTERM: i32 = 15;
        for signal in [SIGHUP, SIGINT, SIGTERM] {
            let gtk = self.gtk.clone();
            glib_unix::unix_signal_add_local(signal, move || {
                // The shutdown handler does the saving.
                gtk.quit();
                glib::ControlFlow::Continue
            });
        }
        // Losing the display ends the process without a shutdown.
        if let Some(display) = gdk::Display::default() {
            display.connect_closed(clone!(
                #[weak(rename_to = app)]
                self,
                move |_, _| {
                    app.flush();
                }
            ));
        }
    }
}

fn show_startup_error(gtk: &adw::Application, error: &io::Error) {
    eprintln!("stickle: cannot open the notes folder: {error}");
    let page = adw::StatusPage::builder()
        .icon_name("dialog-error-symbolic")
        .title("Cannot Open Your Notes")
        .description(glib::markup_escape_text(&error.to_string()))
        .build();
    let content = adw::ToolbarView::builder().content(&page).build();
    content.add_top_bar(&adw::HeaderBar::new());
    let window = adw::ApplicationWindow::builder()
        .application(gtk)
        .title("Stickle")
        .default_width(420)
        .default_height(320)
        .content(&content)
        .build();
    window.present();
}

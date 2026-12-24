//! The link to the Stickle extension in GNOME Shell, which can keep notes on
//! top and place them. Without the extension nothing here has an effect.

use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;
use gtk::glib::{self, variant::ObjectPath};
use stickle_core::WindowState;

const NAME: &str = "io.github.tnycl.Stickle.Shell";
const PATH: &str = "/io/github/tnycl/Stickle/Shell";

/// What the extension reports, with the object path of the window.
pub enum Event {
    Available,
    Gone,
    AboveChanged(String, bool),
    Moved(String, (i32, i32)),
}

pub struct Shell {
    connection: gio::DBusConnection,
    _signals: gio::SignalSubscription,
}

impl Shell {
    /// Calls on_event from the main loop for as long as the process runs.
    pub fn connect(gtk: &adw::Application, on_event: impl Fn(Event) + 'static) -> Option<Shell> {
        let connection = gtk.dbus_connection()?;
        let on_event = Rc::new(on_event);
        let signals = connection.subscribe_to_signal(
            Some(NAME),
            Some(NAME),
            None,
            Some(PATH),
            None,
            gio::DBusSignalFlags::NONE,
            {
                let on_event = on_event.clone();
                move |signal| {
                    let event = match signal.signal_name {
                        "AboveChanged" => signal
                            .parameters
                            .get::<(ObjectPath, bool)>()
                            .map(|(window, above)| Event::AboveChanged(window.into(), above)),
                        "Moved" => signal
                            .parameters
                            .get::<(ObjectPath, i32, i32)>()
                            .map(|(window, x, y)| Event::Moved(window.into(), (x, y))),
                        _ => None,
                    };
                    if let Some(event) = event {
                        on_event(event);
                    }
                }
            },
        );
        let gone = on_event.clone();
        gio::bus_watch_name_on_connection(
            &connection,
            NAME,
            gio::BusNameWatcherFlags::NONE,
            move |_, _, _| on_event(Event::Available),
            move |_, _| gone(Event::Gone),
        );
        Some(Shell {
            connection,
            _signals: signals,
        })
    }

    /// Says how a window should open. Comes before the window is shown.
    pub fn open(&self, window: &str, state: &WindowState) {
        if let Some((x, y)) = state.position {
            let place = (path(window), x, y, state.width, state.height);
            self.call("SetPlace", place.to_variant());
        }
        self.set_above(window, state.pinned);
    }

    pub fn set_above(&self, window: &str, above: bool) {
        self.call("SetAbove", (path(window), above).to_variant());
    }

    fn call(&self, method: &str, parameters: glib::Variant) {
        self.connection.call(
            Some(NAME),
            PATH,
            NAME,
            method,
            Some(&parameters),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            -1,
            gio::Cancellable::NONE,
            // Fails whenever the extension is not installed, which is fine.
            |_| {},
        );
    }
}

/// The name that GTK gives a window on D-Bus and tells the shell.
pub fn window_path(gtk: &adw::Application, window: &adw::ApplicationWindow) -> String {
    let app = gtk.dbus_object_path().unwrap_or_default();
    format!("{app}/window/{}", window.id())
}

fn path(window: &str) -> ObjectPath {
    ObjectPath::try_from(window).expect("GTK makes valid object paths")
}

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk::glib;

/// Runs a closure a while after the first of a burst of events.
#[derive(Default)]
pub struct Debounce(Rc<RefCell<Option<glib::SourceId>>>);

impl Debounce {
    /// Does nothing if a run is already waiting, so constant events cannot
    /// postpone it forever.
    pub fn schedule(&self, delay: Duration, run: impl FnOnce() + 'static) {
        if self.0.borrow().is_some() {
            return;
        }
        let slot = self.0.clone();
        let id = glib::timeout_add_local_once(delay, move || {
            slot.take();
            run();
        });
        self.0.replace(Some(id));
    }

    pub fn cancel(&self) {
        if let Some(id) = self.0.take() {
            id.remove();
        }
    }
}

impl Drop for Debounce {
    fn drop(&mut self) {
        self.cancel();
    }
}

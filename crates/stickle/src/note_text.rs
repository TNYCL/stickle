//! A text view whose undo and redo, also in its context menu, are the editor's.

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

mod imp {
    use std::cell::RefCell;

    use super::*;

    type OnTravel = Box<dyn Fn(super::Travel)>;

    #[derive(Default)]
    pub struct NoteText {
        pub travel: RefCell<Option<OnTravel>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for NoteText {
        const NAME: &'static str = "StickleNoteText";
        type Type = super::NoteText;
        type ParentType = gtk::TextView;

        fn class_init(class: &mut Self::Class) {
            // The names of the parent's actions, which its keys and menu use.
            class.install_action("text.undo", None, |view, _, _| {
                view.travel(super::Travel::Undo);
            });
            class.install_action("text.redo", None, |view, _, _| {
                view.travel(super::Travel::Redo);
            });
        }
    }

    impl ObjectImpl for NoteText {}
    impl WidgetImpl for NoteText {}
    impl TextViewImpl for NoteText {}
}

#[derive(Clone, Copy)]
pub enum Travel {
    Undo,
    Redo,
}

glib::wrapper! {
    pub struct NoteText(ObjectSubclass<imp::NoteText>)
        @extends gtk::TextView, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Scrollable;
}

impl NoteText {
    pub fn new() -> NoteText {
        glib::Object::new()
    }

    pub fn connect_travel(&self, run: impl Fn(Travel) + 'static) {
        self.imp().travel.replace(Some(Box::new(run)));
    }

    pub fn set_can_travel(&self, undo: bool, redo: bool) {
        self.action_set_enabled("text.undo", undo);
        self.action_set_enabled("text.redo", redo);
    }

    fn travel(&self, travel: Travel) {
        if let Some(run) = &*self.imp().travel.borrow() {
            run(travel);
        }
    }
}

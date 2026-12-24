//! Everything Stickle does that is not user interface. No GTK in here.

mod backup;
pub mod checklist;
mod fsutil;
mod history;
mod note;
pub mod rich;
mod search;
mod state;
mod store;

pub use history::History;
pub use note::{Color, DEFAULT_FONT_SIZE, MAX_FONT_SIZE, MIN_FONT_SIZE, Note, NoteId, summary};
pub use search::matches;
pub use state::{State, WindowState};
pub use store::{Change, Saved, Store};

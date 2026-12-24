use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::fsutil::{create_private_dir, write_atomic};
use crate::{Color, NoteId};

/// Which notes are open and how big, on this computer. Kept apart from the
/// notes so that syncing the notes folder does not sync window sizes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The color last given to a note, so that the next new one differs.
    pub last_color: Option<Color>,
    pub windows: BTreeMap<NoteId, WindowState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    pub open: bool,
    pub width: i32,
    pub height: i32,
    /// Kept on top of other windows.
    pub pinned: bool,
    /// Where the person last put it. None until they move it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<(i32, i32)>,
}

impl Default for WindowState {
    fn default() -> Self {
        WindowState {
            open: false,
            width: 420,
            height: 590,
            pinned: false,
            position: None,
        }
    }
}

impl State {
    /// A missing or damaged file gives the defaults: no note depends on it.
    pub fn load(path: &Path) -> State {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            create_private_dir(dir)?;
        }
        write_atomic(path, &serde_json::to_vec_pretty(self)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_survives_damage() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deep/state.json");
        assert_eq!(State::load(&path), State::default());

        let mut state = State {
            last_color: Some(Color::Green),
            ..State::default()
        };
        let window = WindowState {
            open: true,
            width: 250,
            height: 400,
            pinned: true,
            position: Some((-20, 60)),
        };
        state.windows.insert(NoteId::new("a").unwrap(), window);
        state.save(&path).unwrap();
        assert_eq!(State::load(&path), state);

        let older = r#"{"last_color": "pink", "windows": {"a": {"open": true, "width": 250, "height": 400}}}"#;
        std::fs::write(&path, older).unwrap();
        let state = State::load(&path);
        assert_eq!(state.last_color, Some(Color::Pink));
        let window = state.windows[&NoteId::new("a").unwrap()];
        assert_eq!(
            (window.width, window.pinned, window.position),
            (250, false, None)
        );

        std::fs::write(&path, "{ half a fi").unwrap();
        assert_eq!(State::load(&path), State::default());
    }
}

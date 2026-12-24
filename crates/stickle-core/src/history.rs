//! Undo and redo. The toolkit's own undo knows about text but not about styles.

use std::collections::VecDeque;
use std::mem;

/// Old versions are dropped once they take up more than this.
const MAX_BYTES: usize = 4 << 20;

#[derive(Debug, Default)]
pub struct History {
    past: VecDeque<String>,
    now: String,
    future: Vec<String>,
    last: Option<Step>,
}

/// A change of one character, at a byte offset.
#[derive(Clone, Copy, Debug)]
enum Step {
    Typed { at: usize, c: char },
    Erased { at: usize },
}

impl History {
    /// Starts over with this text.
    pub fn new(text: String) -> History {
        History {
            now: text,
            ..History::default()
        }
    }

    pub fn now(&self) -> &str {
        &self.now
    }

    /// Adds a version. Typing a word is one step, unless the change is said to
    /// stand on its own.
    pub fn record(&mut self, text: String, alone: bool) {
        if text == self.now {
            return;
        }
        let step = step(&self.now, &text).filter(|_| !alone);
        let continues = match (self.last, step) {
            (Some(Step::Typed { at, c: last }), Some(Step::Typed { at: next, c })) => {
                next == at + last.len_utf8() && (c.is_whitespace() || !last.is_whitespace())
            }
            (Some(Step::Erased { at }), Some(Step::Erased { at: next })) => {
                next <= at
                    && self.now[next..]
                        .chars()
                        .next()
                        .is_some_and(|c| next + c.len_utf8() >= at)
            }
            _ => false,
        };
        self.last = step;
        self.future.clear();
        let before = mem::replace(&mut self.now, text);
        if !continues {
            self.past.push_back(before);
        }
        let mut bytes: usize = self.past.iter().map(String::len).sum();
        while bytes > MAX_BYTES
            && let Some(oldest) = self.past.pop_front()
        {
            bytes -= oldest.len();
        }
    }

    pub fn undo(&mut self) -> Option<&str> {
        let before = self.past.pop_back()?;
        self.future.push(mem::replace(&mut self.now, before));
        self.last = None;
        Some(&self.now)
    }

    pub fn redo(&mut self) -> Option<&str> {
        let next = self.future.pop()?;
        self.past.push_back(mem::replace(&mut self.now, next));
        self.last = None;
        Some(&self.now)
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }
}

fn step(old: &str, new: &str) -> Option<Step> {
    let same = old.chars().zip(new.chars()).take_while(|(a, b)| a == b);
    let at = same.map(|(c, _)| c.len_utf8()).sum();
    let (longer, shorter) = if new.len() > old.len() {
        (new, old)
    } else {
        (old, new)
    };
    let c = longer[at..].chars().next()?;
    if longer[at + c.len_utf8()..] != shorter[at..] || c == '\n' {
        return None;
    }
    Some(if new.len() > old.len() {
        Step::Typed { at, c }
    } else {
        Step::Erased { at }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_text(history: &mut History, text: &str) {
        for c in text.chars() {
            let next = format!("{}{c}", history.now());
            history.record(next, false);
        }
    }

    #[test]
    fn undoes_word_by_word() {
        let mut history = History::new(String::new());
        type_text(&mut history, "süt al\nçay");
        for expected in ["süt al\n", "süt al", "süt ", ""] {
            assert_eq!(history.undo(), Some(expected));
        }
        assert_eq!(history.undo(), None);
        for expected in ["süt ", "süt al", "süt al\n", "süt al\nçay"] {
            assert_eq!(history.redo(), Some(expected));
        }
        assert_eq!(history.redo(), None);
    }

    #[test]
    fn erasing_is_one_step_and_a_style_its_own() {
        let mut history = History::new("abcd".into());
        for text in ["abc", "ab", "a"] {
            history.record(text.into(), false);
        }
        history.record("**a**".into(), true);
        assert_eq!(history.undo(), Some("a"));
        assert_eq!(history.undo(), Some("abcd"));
        assert!(!history.can_undo() && history.can_redo());

        // A new change ends the way forward.
        history.record("abcde".into(), false);
        assert!(!history.can_redo());
        // Typing somewhere else is a new step.
        history.record("Xabcde".into(), false);
        assert_eq!(history.undo(), Some("abcde"));
    }

    #[test]
    fn forgets_the_oldest_when_it_gets_big() {
        let mut history = History::new("x".repeat(MAX_BYTES / 2));
        for c in ["a", "b", "c", "d"] {
            history.record(c.repeat(MAX_BYTES / 2), false);
        }
        assert_eq!(history.past.len(), 2);
    }
}

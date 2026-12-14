//! The original unwrapped JSON representation remains valid for ordinary entries.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Entry<T> {
    Locked { locked: T },
    Plain(T),
}

impl<T> Entry<T> {
    pub(crate) fn value(&self) -> &T {
        match self {
            Self::Plain(value) | Self::Locked { locked: value } => value,
        }
    }
    pub(crate) fn marker(&self) -> &'static str {
        if matches!(self, Self::Plain(_)) {
            ""
        } else {
            "[+]"
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Change {
    Toggle,
    Remove,
}

impl Change {
    pub(crate) fn key(key: KeyEvent) -> Option<Self> {
        match (key.code, key.modifiers) {
            (KeyCode::Insert, KeyModifiers::NONE) => Some(Self::Toggle),
            (KeyCode::Delete, KeyModifiers::SHIFT) => Some(Self::Remove),
            _ => None,
        }
    }
    pub(crate) fn apply<T: Clone>(self, list: &mut Vec<Entry<T>>, index: usize) -> bool {
        let Some(entry) = list.get_mut(index) else {
            return false;
        };
        match (self, &*entry) {
            (Self::Toggle, Entry::Plain(value)) => {
                *entry = Entry::Locked {
                    locked: value.clone(),
                }
            }
            (Self::Toggle, Entry::Locked { locked }) => *entry = Entry::Plain(locked.clone()),
            (Self::Remove, Entry::Plain(_)) => {
                list.remove(index);
            }
            (Self::Remove, Entry::Locked { .. }) => return false,
        }
        true
    }
}

// Commands are oldest first, and repeated commands may be separate rows.
// Folders and documents are unique and most recent first.
pub(crate) fn remember<T: Eq>(list: &mut Vec<Entry<T>>, value: T, command: bool) -> bool {
    if (if command { list.last() } else { list.first() }).is_some_and(|e| e.value() == &value) {
        return false;
    }
    if !command && let Some(index) = list.iter().position(|e| e.value() == &value) {
        let existing = list.remove(index);
        list.insert(0, existing);
        return true;
    }
    if list.len() >= 64 {
        let unlocked = |e: &Entry<T>| matches!(e, Entry::Plain(_));
        let index = if command {
            list.iter().position(unlocked)
        } else {
            list.iter().rposition(unlocked)
        };
        let Some(index) = index else {
            return false;
        };
        list.remove(index);
    }
    list.insert(if command { list.len() } else { 0 }, Entry::Plain(value));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_and_locked_rows_round_trip_together() {
        let json = r#"["first",{"locked":"second"},"first"]"#;
        let mut rows: Vec<Entry<String>> = serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_string(&rows).unwrap(), json);
        assert!(Change::Remove.apply(&mut rows, 2));
        assert_eq!(rows[0].value(), "first");
        assert!(!Change::Remove.apply(&mut rows, 1));
        assert!(Change::Toggle.apply(&mut rows, 1));
        assert_eq!(
            serde_json::to_string(&rows).unwrap(),
            r#"["first","second"]"#
        );
    }

    #[test]
    fn retention_and_revisits_preserve_locks() {
        for command in [true, false] {
            let mut rows = Vec::new();
            for i in 0..64 {
                remember(&mut rows, i, command);
            }
            let oldest = if command { 0 } else { 63 };
            Change::Toggle.apply(&mut rows, oldest);
            assert!(!Change::Remove.apply(&mut rows, oldest));
            remember(&mut rows, 64, command);
            assert_eq!(rows[oldest], Entry::Locked { locked: 0 });
            assert!(!rows.iter().any(|r| r.value() == &1));
            remember(&mut rows, 0, command);
            if command {
                assert_eq!(rows[63], Entry::Plain(0));
            }
            assert_eq!(rows[0], Entry::Locked { locked: 0 });
            for i in 1..64 {
                Change::Toggle.apply(&mut rows, i);
            }
            assert!(!remember(&mut rows, 65, command));
        }
    }
}

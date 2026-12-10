use std::fmt::{Display, Write};
use std::sync::atomic::{AtomicU8, Ordering};

include!(concat!(env!("OUT_DIR"), "/messages.rs"));

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Language {
    #[default]
    English,
    Russian,
    Ukrainian,
    Japanese,
    Spanish,
    German,
    Italian,
    Swedish,
}

static ACTIVE: AtomicU8 = AtomicU8::new(Language::English as u8);

impl Language {
    pub(crate) const ALL: [Self; 8] = [
        Self::English,
        Self::Russian,
        Self::Ukrainian,
        Self::Japanese,
        Self::Spanish,
        Self::German,
        Self::Italian,
        Self::Swedish,
    ];

    pub(crate) fn code(self) -> &'static str {
        ["en", "ru", "uk", "ja", "es", "de", "it", "sv"][self as usize]
    }

    pub(crate) fn name(self) -> &'static str {
        [
            "English",
            "Русский",
            "Українська",
            "日本語",
            "Español",
            "Deutsch",
            "Italiano",
            "Svenska",
        ][self as usize]
    }

    pub(crate) fn from_code(code: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|l| l.code().eq_ignore_ascii_case(code))
    }

    fn from_locale(locale: &str) -> Self {
        let code = locale.split(['.', '_', '-', '@']).next().unwrap_or("");
        Self::from_code(code).unwrap_or_default()
    }

    pub(crate) fn system() -> Self {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(|key| std::env::var(key).ok().filter(|s| !s.is_empty()))
            .map_or_else(Self::default, |s| Self::from_locale(&s))
    }

    pub(crate) fn active() -> Self {
        Self::ALL[usize::from(ACTIVE.load(Ordering::Relaxed))]
    }

    pub(crate) fn activate(self) {
        ACTIVE.store(self as u8, Ordering::Relaxed);
    }

    pub(crate) fn translate(self, key: &'static str) -> &'static str {
        if self == Self::English {
            return key;
        }
        let Ok(index) = MESSAGES.binary_search_by_key(&key, |row| row.0) else {
            return key;
        };
        MESSAGES[index].1[self as usize - 1]
    }
}

#[cfg(test)]
pub(crate) fn has_message(key: &str) -> bool {
    MESSAGES.binary_search_by_key(&key, |row| row.0).is_ok()
}

pub(crate) fn tr(key: &'static str) -> &'static str {
    Language::active().translate(key)
}

pub(crate) fn format(key: &'static str, args: &[&dyn Display]) -> String {
    interpolate(tr(key), args)
}

// Substitute only in the template. Filenames, command output and plugin data can contain braces.
fn interpolate(mut template: &str, args: &[&dyn Display]) -> String {
    let mut result = String::with_capacity(template.len());
    while let Some((prefix, tail)) = template.split_once('{') {
        result.push_str(prefix);
        if let Some((number, rest)) = tail.split_once('}')
            && let Ok(index) = number.parse::<usize>()
            && let Some(value) = args.get(index)
        {
            write!(result, "{value}").expect("write to string");
            template = rest;
        } else {
            result.push('{');
            template = tail;
        }
    }
    result.push_str(template);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_system_locales_and_keeps_inserted_text_literal() {
        assert_eq!(Language::from_locale("uk_UA.UTF-8"), Language::Ukrainian);
        assert_eq!(Language::from_locale("ja-JP"), Language::Japanese);
        assert_eq!(Language::from_locale("C"), Language::English);
        assert_eq!(
            interpolate("{1} / {0} / {1}", &[&"a{1}", &"猫"]),
            "猫 / a{1} / 猫"
        );
        for lang in Language::ALL {
            assert_eq!(Language::from_code(lang.code()), Some(lang));
        }
    }
}

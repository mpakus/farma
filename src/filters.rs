//! Named masks and inclusive metadata bounds shared by local and archive operations.
use crate::{
    MaskAction,
    archive::{Archive, MemberInfo, MemberTime},
    i18n::{self, tr},
    masks::Masks,
    profile_data::ProfileData,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, os::unix::fs::MetadataExt, path::Path};

#[derive(Default, Serialize, Deserialize)]
struct Library(BTreeMap<String, [String; 5]>);

impl ProfileData for Library {
    const FILE: &'static str = "filters.json";
    const TOO_LARGE: &'static str = "Too many saved filters.";
    const LIMIT: u64 = 128 * 1024;
}

#[derive(Default, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct Bounds {
    min: Option<u64>,
    max: Option<u64>,
    from: Option<i32>,
    to: Option<i32>,
}

fn invalid() -> io::Error {
    io::Error::other(tr("Check the filter name, size and date range."))
}

fn size(value: &str) -> io::Result<Option<u64>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let (digits, power) = match value.as_bytes().last().unwrap().to_ascii_uppercase() {
        unit @ (b'B' | b'K' | b'M' | b'G' | b'T' | b'P') => (
            &value[..value.len() - 1],
            b"BKMGTP".iter().position(|&c| c == unit).unwrap(),
        ),
        _ => (value, 0),
    };
    digits
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(1 << (power * 10)))
        .map(Some)
        .ok_or_else(invalid)
}

fn date(value: &str) -> io::Result<Option<i32>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    crate::attributes::parse_time(&format!("{value} 00:00:00")).ok_or_else(invalid)?;
    value
        .replace('-', "")
        .parse()
        .map(Some)
        .map_err(|_| invalid())
}

fn day(seconds: i64) -> Option<i32> {
    let tm = crate::classic::local_calendar(seconds)?;
    (tm.tm_year + 1900)
        .checked_mul(10000)?
        .checked_add((tm.tm_mon + 1) * 100 + tm.tm_mday)
}

impl Bounds {
    fn accepts(&self, size: u64, modified: impl FnOnce() -> Option<i32>) -> bool {
        if self.min.is_some_and(|n| size < n) || self.max.is_some_and(|n| size > n) {
            return false;
        }
        if self.from.is_none() && self.to.is_none() {
            return true;
        }
        modified()
            .is_some_and(|d| self.from.is_none_or(|n| d >= n) && self.to.is_none_or(|n| d <= n))
    }
}

fn reference(mask: &str) -> Option<&str> {
    mask.strip_prefix('<')?.strip_suffix('>')
}

fn compile(name: &str, [mask, min, max, from, to]: &[String; 5]) -> io::Result<Masks> {
    if name.trim().is_empty()
        || name.contains(['<', '>'])
        || name.chars().any(char::is_control)
        || name.len() > 128
    {
        return Err(invalid());
    }
    let mut parsed = Masks::parse(mask.clone())?;
    parsed.source = format!("<{name}>");
    let bounds = Bounds {
        min: size(min)?,
        max: size(max)?,
        from: date(from)?,
        to: date(to)?,
    };
    if bounds.min.zip(bounds.max).is_some_and(|(a, b)| a > b)
        || bounds.from.zip(bounds.to).is_some_and(|(a, b)| a > b)
    {
        return Err(invalid());
    }
    parsed.bounds = (bounds != Bounds::default()).then_some(bounds);
    Ok(parsed)
}

impl Masks {
    pub(crate) fn resolve(source: String) -> io::Result<Self> {
        let Some(name) = reference(&source) else {
            return Self::parse(source);
        };
        let library = Library::load()?;
        compile(
            name,
            library
                .0
                .get(name)
                .ok_or_else(|| io::Error::other(tr("Named filter not found.")))?,
        )
    }

    pub(crate) fn metadata_matches(&self, meta: &fs::Metadata) -> bool {
        self.bounds
            .as_ref()
            .is_none_or(|b| b.accepts(meta.len(), || day(meta.mtime())))
    }

    pub(crate) fn member_matches(&self, info: MemberInfo) -> bool {
        self.bounds.as_ref().is_none_or(|b| {
            b.accepts(info.size, || match info.modified? {
                MemberTime::Unix(seconds) => day(seconds.try_into().ok()?),
                MemberTime::Dos(date, _) => {
                    let d = i32::from(date);
                    Some(((d >> 9) + 1980) * 10000 + ((d >> 5) & 15) * 100 + (d & 31))
                }
            })
        })
    }

    pub(crate) fn path_matches(&self, path: &Path, archive: Option<&Archive>) -> bool {
        if self.bounds.is_none() {
            return true;
        }
        match archive {
            Some(a) => a
                .member_info(path)
                .is_some_and(|info| self.member_matches(*info)),
            None => fs::symlink_metadata(path).is_ok_and(|m| self.metadata_matches(&m)),
        }
    }
}

pub(crate) fn cycle(input: &mut String) -> io::Result<()> {
    let library = Library::load()?;
    let key = reference(input).unwrap_or("");
    let name = library
        .0
        .keys()
        .find(|n| n.as_str() > key)
        .or_else(|| library.0.keys().next())
        .ok_or_else(|| io::Error::other(tr("Named filter not found.")))?;
    *input = format!("<{name}>");
    Ok(())
}

pub(crate) struct Form {
    pub action: MaskAction,
    name: String,
    values: [String; 5],
    field: usize,
    original: Option<(String, [String; 5])>,
    pub error: String,
    pub deleting: bool,
}

impl Form {
    pub(crate) fn new(action: MaskAction, input: &str) -> io::Result<Self> {
        let name = reference(input).unwrap_or("").to_owned();
        let mut values: [String; 5] = Default::default();
        let original = if name.is_empty() {
            input.clone_into(&mut values[0]);
            None
        } else {
            values = Library::load()?
                .0
                .remove(&name)
                .ok_or_else(|| io::Error::other(tr("Named filter not found.")))?;
            Some((name.clone(), values.clone()))
        };
        Ok(Self {
            action,
            name,
            values,
            field: 0,
            original,
            error: String::new(),
            deleting: false,
        })
    }

    pub(crate) fn input(&self) -> &str {
        if self.field == 0 {
            &self.name
        } else {
            &self.values[self.field - 1]
        }
    }

    pub(crate) fn input_mut(&mut self) -> &mut String {
        self.error.clear();
        self.deleting = false;
        if self.field == 0 {
            &mut self.name
        } else {
            &mut self.values[self.field - 1]
        }
    }

    pub(crate) fn next(&mut self) {
        self.deleting = false;
        self.field = (self.field + 1) % 6;
    }

    pub(crate) fn body(&self) -> String {
        let mut lines = Vec::new();
        for (index, label) in [
            "Name",
            "File mask",
            "Minimum bytes",
            "Maximum bytes",
            "Modified from",
            "Modified through",
        ]
        .iter()
        .enumerate()
        {
            let value = if index == 0 {
                &self.name
            } else {
                &self.values[index - 1]
            };
            let marker = if index == self.field { "›" } else { " " };
            lines.push(format!(
                "{marker} {}",
                i18n::format("{0}: {1}", &[&tr(label), &crate::status_line(value)])
            ));
        }
        lines.push(if self.deleting {
            tr("Press F8 again to delete the saved filter.").into()
        } else if self.error.is_empty() {
            tr("F6 Next field · K/M/G · YYYY-MM-DD · F8 Delete").into()
        } else {
            self.error.clone()
        });
        lines.join("\n")
    }

    pub(crate) fn store(&self, delete: bool) -> io::Result<String> {
        let name = self.name.trim();
        let parsed = compile(name, &self.values)?;
        let mut saved = false;
        Library::change(|lib| {
            let unchanged = self
                .original
                .as_ref()
                .is_some_and(|(n, v)| n == name && lib.0.get(name) == Some(v));
            if delete {
                if unchanged {
                    lib.0.remove(name);
                    saved = true;
                }
            } else if unchanged
                || (!lib.0.contains_key(name)
                    && self.original.as_ref().is_none_or(|(n, _)| n != name))
            {
                lib.0.insert(name.to_owned(), self.values.clone());
                saved = true;
            }
            saved
        })?;
        if !saved {
            return Err(io::Error::other(tr(
                "Filter name taken or changed. Reload with F5.",
            )));
        }
        Ok(parsed.source)
    }
}

impl crate::App {
    pub(crate) fn filter_key(&mut self, mut dialog: crate::Dialog, key: crossterm::event::KeyCode) {
        use crate::Dialog;
        use crossterm::event::KeyCode;
        match &mut dialog {
            Dialog::Mask { action, input } if key == KeyCode::F(4) => {
                match Form::new(*action, input) {
                    Ok(form) => dialog = Dialog::Filter(Box::new(form)),
                    Err(e) => self.status = crate::status_line(&e.to_string()),
                }
            }
            Dialog::Mask { input, .. } => self.navigation_result(cycle(input)),
            Dialog::Filter(form) if key == KeyCode::F(6) => form.next(),
            Dialog::Filter(form) if key == KeyCode::F(8) && !form.deleting => {
                form.deleting = true;
            }
            Dialog::Filter(form) => {
                let delete = key == KeyCode::F(8);
                form.deleting = false;
                match form.store(delete) {
                    Ok(name) => {
                        if !delete {
                            self.apply_mask(form.action, name);
                        } else if self.panels[self.active].filter() == name {
                            self.apply_mask(MaskAction::Filter, String::new());
                        }
                        return;
                    }
                    Err(e) => form.error = crate::status_line(&e.to_string()),
                }
            }
            _ => unreachable!(),
        }
        self.dialog = Some(dialog);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_are_inclusive_and_checked() {
        assert_eq!(size("2k").unwrap(), Some(2048));
        assert!(size("18446744073709551615G").is_err());
        assert!(date("2025-02-29").is_err());
        assert!(compile("test", &["*.txt", "2", "1", "", ""].map(String::from)).is_err());
        let m = compile(
            "test",
            &["*.txt", "1K", "2K", "2024-02-29", "2024-03-01"].map(String::from),
        )
        .unwrap();
        let b = m.bounds.unwrap();
        assert!(b.accepts(1024, || Some(2024_0229)));
        assert!(b.accepts(2048, || Some(2024_0301)));
        assert!(!b.accepts(2049, || Some(2024_0301)));
        assert!(!b.accepts(1500, || None));
        assert!(!b.accepts(1500, || Some(2024_0302)));
    }
}

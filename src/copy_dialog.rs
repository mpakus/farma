//! Local F5 options. Archive extraction and F6 keep their single target.
use std::{
    io,
    path::{Path, PathBuf},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::{
    copy,
    dialog_ui::{CANCEL, Controls, State},
    i18n,
    masks::Masks,
    panels::display_path,
};

pub(crate) struct LocalCopy {
    sources: copy::LocalSources,
    destination: PathBuf,
    draft: Option<String>,
    mask: String,
    editing_mask: bool,
    multiple: bool,
    newer: bool,
    pub(crate) error: Option<String>,
}

impl LocalCopy {
    pub(crate) fn new(sources: Vec<PathBuf>, destination: PathBuf, mask: String) -> Self {
        Self {
            sources: copy::LocalSources::Paths(sources),
            destination,
            draft: None,
            mask,
            editing_mask: false,
            multiple: false,
            newer: false,
            error: None,
        }
    }

    pub(crate) fn from_hits(
        hits: Vec<crate::search_worker::SearchHit>,
        destination: PathBuf,
    ) -> Self {
        Self {
            sources: copy::LocalSources::Results(hits),
            ..Self::new(Vec::new(), destination, String::new())
        }
    }

    pub(crate) fn controls(&self) -> Controls {
        let field = self.field().is_some();
        Controls {
            buttons: &[
                ("Copy", KeyCode::Enter),
                ("F6 Newer only", KeyCode::F(6)),
                ("F7 Filter", KeyCode::F(7)),
                ("F8 Multiple", KeyCode::F(8)),
                CANCEL,
            ],
            field,
            initial: usize::from(field),
        }
    }

    pub(crate) fn field(&self) -> Option<&str> {
        if self.editing_mask {
            Some(&self.mask)
        } else {
            self.draft.as_deref().or_else(|| self.destination.to_str())
        }
    }

    pub(crate) fn description(&self) -> String {
        let mut lines = vec![i18n::format("Copy {0} item(s) to", &[&self.sources.len()])];
        if self.editing_mask || self.field().is_none() {
            let display = self
                .draft
                .as_ref()
                .map_or_else(|| display_path(&self.destination), Clone::clone);
            lines.push(crate::status_line(&display));
        }
        if self.newer {
            lines.push(i18n::tr("Only newer files").into());
        }
        if self.editing_mask {
            lines.push(i18n::tr("File masks: *.rs,*.toml | test*").into());
            lines.push(i18n::tr("F5 Named filter").into());
        } else {
            if !self.mask.is_empty() {
                lines.push(i18n::format("Copy filter: {0}", &[&self.mask]));
            }
            if self.multiple {
                lines.push(
                    i18n::tr("Separate folders with ; or , and quote names containing either.")
                        .into(),
                );
            }
        }
        if let Some(error) = &self.error {
            lines.push(error.clone());
        }
        lines.join("\n")
    }

    pub(crate) fn option(&mut self, key: KeyEvent, state: &mut State) -> bool {
        match key.code {
            KeyCode::F(5) if self.editing_mask => {
                self.error = crate::filters::cycle(&mut self.mask)
                    .err()
                    .map(|e| e.to_string());
                state.focus_field();
                return true;
            }
            KeyCode::F(6) => self.newer = !self.newer,
            KeyCode::F(7) => {
                self.editing_mask = !self.editing_mask;
                state.focus_field();
            }
            KeyCode::F(8) => {
                self.multiple = !self.multiple;
                self.editing_mask = false;
                // The unedited passive path is a single target, even if its name contains commas.
                if let Some(path) = self.destination.to_str() {
                    let quoted = quote_destination(path);
                    if self.multiple && self.draft.is_none() && quoted != path {
                        self.draft = Some(quoted);
                    } else if !self.multiple && self.draft.as_deref() == Some(&quoted) {
                        self.draft = None;
                    }
                }
                state.focus_field();
            }
            _ => return false,
        }
        self.error = None;
        true
    }

    fn field_mut(&mut self) -> Option<&mut String> {
        self.error = None;
        if self.editing_mask {
            Some(&mut self.mask)
        } else {
            let path = self.destination.to_str()?;
            Some(self.draft.get_or_insert_with(|| path.to_owned()))
        }
    }

    pub(crate) fn edit(&mut self, state: &mut State, key: KeyEvent) {
        if let Some(field) = self.field_mut() {
            if key.code == KeyCode::Char('u') && key.modifiers == KeyModifiers::CONTROL {
                field.clear();
                state.focus_field();
            } else {
                state.edit(field, key, 4096);
            }
        }
    }

    pub(crate) fn paste(&mut self, state: &mut State, text: &str) {
        if let Some(field) = self.field_mut() {
            state.insert(field, text, 4096);
        }
    }

    pub(crate) fn prepare(&self, cwd: &Path) -> io::Result<(Vec<PathBuf>, Masks)> {
        let targets = match self.draft.as_deref() {
            None => vec![self.destination.clone()],
            Some("") => return Err(empty_destination()),
            Some(input) if self.multiple => destinations(input, cwd)?,
            Some(input) => vec![cwd.join(input)],
        };
        Ok((targets, Masks::resolve(self.mask.clone())?))
    }

    pub(crate) fn start(self, targets: Vec<PathBuf>, mask: Masks) -> io::Result<copy::Job> {
        copy::start_options(self.sources, targets, self.newer, mask)
    }
}

fn quote_destination(path: &str) -> String {
    if path.contains([',', ';', '"']) || path.trim() != path {
        format!("\"{}\"", path.replace('"', "\"\""))
    } else {
        path.to_owned()
    }
}

fn empty_destination() -> io::Error {
    io::Error::other(i18n::tr("Enter a destination directory."))
}

// Parse Far's quoted comma/semicolon-separated entries only in multiple-target mode.
// A doubled quote inside a quoted Unix name denotes one literal quote.
fn destinations(input: &str, cwd: &Path) -> io::Result<Vec<PathBuf>> {
    let invalid = || {
        io::Error::other(i18n::tr(
            "Use double quotes around a folder name containing separators.",
        ))
    };
    let mut targets = Vec::new();
    let mut quoted = false;
    let mut start = 0;
    for (end, ch) in input
        .char_indices()
        .chain(std::iter::once((input.len(), ';')))
    {
        match ch {
            '"' => quoted = !quoted,
            ',' | ';' if !quoted => {
                let field = input[start..end].trim();
                let path = if let Some(s) = field.strip_prefix('"') {
                    let inner = s.strip_suffix('"').ok_or_else(invalid)?;
                    let mut value = String::new();
                    let mut chars = inner.chars();
                    while let Some(c) = chars.next() {
                        if c == '"' && chars.next() != Some('"') {
                            return Err(invalid());
                        }
                        value.push(c);
                    }
                    value
                } else if field.contains('"') {
                    return Err(invalid());
                } else {
                    field.to_owned()
                };
                if path.is_empty() {
                    return Err(empty_destination());
                }
                targets.push(cwd.join(path));
                start = end + 1;
            }
            _ => {}
        }
    }
    if quoted {
        return Err(invalid());
    }
    Ok(targets)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_existing_directory_names_only_in_multi_target_mode() {
        let cwd = Path::new("/base");
        let a = "  one;雪, \"quoted\"  ";
        let list = format!("{}, /two; three", quote_destination(a));
        assert_eq!(
            destinations(&list, cwd).unwrap(),
            [cwd.join(a), "/two".into(), cwd.join("three")]
        );
        for invalid in ["one;", "\"one", "one\"\";two", "\"\"", "\"a\" b \"c\""] {
            assert!(destinations(invalid, cwd).is_err(), "{invalid}");
        }
        let mut copy = LocalCopy::new(vec![], cwd.join(a), String::new());
        let mut state = State::default();
        copy.option(KeyCode::F(8).into(), &mut state);
        assert_eq!(copy.prepare(cwd).unwrap().0, [cwd.join(a)]);
        copy.option(KeyCode::F(8).into(), &mut state);
        assert_eq!(copy.prepare(cwd).unwrap().0, [cwd.join(a)]);
    }
}

//! User-configured commands for local panel files.
use std::ffi::OsStr;
use std::path::Path;

use crate::masks::Masks;
use serde::{Deserialize, Deserializer};

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Open,
    View,
    Edit,
}

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Association {
    #[serde(deserialize_with = "mask", serialize_with = "write_mask")]
    pub(crate) mask: Masks,
    #[serde(default)]
    pub(crate) description: String,
    pub(crate) open: Option<String>,
    pub(crate) view: Option<String>,
    pub(crate) edit: Option<String>,
}

fn write_mask<S: serde::Serializer>(mask: &Masks, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&mask.source)
}

fn mask<'de, D: Deserializer<'de>>(source: D) -> Result<Masks, D::Error> {
    let source = String::deserialize(source)?;
    if source.trim().is_empty() {
        return Err(serde::de::Error::custom(crate::i18n::tr(
            "Enter a file mask. Use * for all files.",
        )));
    }
    Masks::parse(source).map_err(serde::de::Error::custom)
}

impl Association {
    fn matching(&self, name: &OsStr, action: Action) -> Option<(&str, &str)> {
        let command = match action {
            Action::Open => &self.open,
            Action::View => &self.view,
            Action::Edit => &self.edit,
        }
        .as_deref()
        .filter(|s| !s.trim().is_empty())?;
        if !self.mask.matches(name) {
            return None;
        }
        let label = if self.description.trim().is_empty() {
            command
        } else {
            &self.description
        };
        Some((label, command))
    }
}

impl crate::App {
    pub(crate) fn panel_association(&mut self, action: Action) -> bool {
        let panel = &self.panels[self.active];
        if self.profile.settings.associations.is_empty() || panel.local_directory().is_none() {
            return false;
        }
        let Some(path) = panel.file_to_view() else {
            return false;
        };
        self.match_association(&path, action)
    }

    pub(crate) fn match_association(&mut self, path: &Path, action: Action) -> bool {
        let rules = &self.profile.settings.associations;
        let Some(name) = path.file_name() else {
            return false;
        };
        let matches: Vec<_> = rules
            .iter()
            .filter_map(|rule| rule.matching(name, action))
            .collect();
        if matches.is_empty() || !path.is_file() {
            return false;
        }
        if let [(_, cmd)] = matches.as_slice() {
            let command = (*cmd).to_owned();
            self.execute_association(path, &command);
        } else {
            self.menu = Some(crate::classic::Menu::associations(path, matches));
        }
        true
    }

    pub(crate) fn execute_association(&mut self, path: &Path, command: &str) {
        if let Some(find) = self.find.as_mut().filter(|find| find.visible) {
            if find.ui.current_local_path() != Some(path) || !path.is_file() {
                find.ui.set_error(
                    crate::i18n::tr("The selected file changed. Choose it again.").into(),
                );
                return;
            }
            let marks = find.ui.marked_local_paths();
            self.run_search_template(command, path, marks.as_deref());
        } else if let Some(results) = &self.temp_panels[self.active] {
            if results.selected_local_path() == Some(path) && path.is_file() {
                let marks = results.local_marks();
                self.run_search_template(command, path, marks.as_deref());
            } else {
                self.search_error(crate::i18n::tr(
                    "The selected file changed. Choose it again.",
                ));
            }
        } else if self.panels[self.active].local_directory().is_some()
            && self.panels[self.active].file_to_view().as_deref() == Some(path)
            && path.is_file()
        {
            self.run_command_template(command, true);
        } else {
            self.status = crate::i18n::tr("The selected file changed. Choose it again.").into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_apply_to_each_action_in_declared_order() {
        #[derive(Deserialize)]
        struct Config {
            associations: Vec<Association>,
        }
        let config: Config = toml::from_str(
            r"
            [[associations]]
            mask = '*.log;*.txt|private*'
            description = 'Inspect'
            view = 'less -- !.!'

            [[associations]]
            mask = '*.txt'
            view = 'wc -l'
            edit = 'vi -- !.!'
        ",
        )
        .unwrap();
        let matches = |name: &str, action| {
            config
                .associations
                .iter()
                .filter_map(|r| r.matching(OsStr::new(name), action))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            matches("sample.txt", Action::View),
            [("Inspect", "less -- !.!"), ("wc -l", "wc -l")]
        );
        assert_eq!(matches("private.txt", Action::View), [("wc -l", "wc -l")]);
        assert_eq!(
            matches("sample.txt", Action::Edit),
            [("vi -- !.!", "vi -- !.!")]
        );
        assert!(matches("sample.txt", Action::Open).is_empty());
        for invalid in ["", "*.txt|a|b"] {
            assert!(toml::from_str::<Association>(&format!("mask = '{invalid}'")).is_err());
        }
    }
}

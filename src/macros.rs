//! Panel macros store host action IDs. Never replay input bytes into a prompt.
use crate::{
    App, Context, Dialog, NamedAction, classic, control_c, i18n, profile_data::ProfileData,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_STEPS: usize = 64;
#[derive(Default, Deserialize, Serialize)]
#[serde(transparent)]
struct Library(BTreeMap<String, Vec<String>>);

impl ProfileData for Library {
    const FILE: &'static str = "macros.json";
    const LIMIT: u64 = 64 * 1024;
    const TOO_LARGE: &'static str = "profile file exceeds 64 KiB";
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name.trim() == name
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " -_.".contains(c))
}

fn supported(id: &str) -> bool {
    matches!(
        id,
        "up" | "down"
            | "first"
            | "last"
            | "page_up"
            | "page_down"
            | "switch_panel"
            | "mark"
            | "mark_advance"
            | "invert_selection"
            | "restore_selection"
            | "sort_name"
            | "sort_extension"
            | "sort_time"
            | "sort_size"
            | "show_hidden"
            | "filter"
            | "mark_mask"
            | "unmark_mask"
    )
}

impl App {
    fn macro_ready(&self) -> bool {
        self.context() == Context::Panels
            && self.panels_unobstructed()
            && self.panels[self.active].local_directory().is_some()
            && self.temp_panels[self.active].is_none()
            && self.tree.is_none()
            && self.fast_find.is_none()
            && self.job.is_none()
            && self.opening.is_none()
            && self.comparing.is_none()
            && !self.console.running()
            && !self.panel_console_active()
            && !self.quick_view.git_focused()
    }

    pub(crate) fn add_macros(&mut self, menu: &mut classic::Menu) {
        match Library::load() {
            Ok(library) => {
                for name in library.0.into_keys().filter(|s| valid_name(s)) {
                    let shortcut = self.profile.settings.macro_keys.label(&name);
                    menu.add_macro(name, shortcut);
                }
            }
            Err(e) => self.status = crate::status_line(&e.to_string()),
        }
    }

    pub(crate) fn macro_command(&mut self, key: KeyEvent) -> bool {
        if key.code != KeyCode::Char('.') || key.modifiers != KeyModifiers::CONTROL {
            return false;
        }
        self.start_recording();
        true
    }

    fn start_recording(&mut self) {
        if !self.macro_ready() {
            self.status = i18n::tr("Macros require an idle local panel.").into();
            return;
        }
        self.recording = Some(Vec::new());
        self.recording_status();
    }

    fn recording_status(&mut self) {
        if let Some(steps) = &self.recording {
            let key = self
                .profile
                .settings
                .keymap
                .actions(Context::Panels)
                .find(|b| b.id == "user_menu" && !b.keys.is_empty())
                .map_or("Ctrl+.", |b| b.keys.as_str());
            self.status = i18n::format(
                "Recording · {0} steps · {1} Save · Esc Cancel",
                &[&steps.len(), &key],
            );
        }
    }

    pub(crate) fn record_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc || control_c(key) {
            self.recording = None;
            self.status = i18n::tr("operation cancelled").into();
            return;
        }
        let keys = &self.profile.settings.keymap;
        let resolved = keys.resolve(Context::Panels, key);
        let Some(binding) = keys.actions(Context::Panels).find(|b| {
            Some((b.event.code, b.event.modifiers)) == resolved.map(|k| (k.code, k.modifiers))
        }) else {
            self.status = i18n::tr("Action unavailable while recording.").into();
            return;
        };
        let (id, event) = (binding.id, binding.event);
        if matches!(id, "record_macro" | "user_menu") {
            let steps = self.recording.take().expect("recording");
            if steps.is_empty() {
                self.status = i18n::tr("operation cancelled").into();
            } else {
                self.status.clear();
                self.dialog = Some(Dialog::Name {
                    action: NamedAction::Macro(steps),
                    input: String::new(),
                });
            }
            return;
        }
        if !self.macro_ready()
            || !supported(id)
            || self
                .recording
                .as_ref()
                .is_some_and(|s| s.len() >= MAX_STEPS)
        {
            self.status = i18n::tr("Action unavailable while recording.").into();
            return;
        }
        self.recording.as_mut().expect("recording").push(id.into());
        self.dispatch_panel(event);
        self.recording_status();
    }

    pub(crate) fn save_macro(&mut self, name: String, steps: Vec<String>) {
        let mut saved = false;
        let result = if valid_name(&name) {
            Library::change(|library| {
                if library.0.contains_key(&name) {
                    return false;
                }
                library.0.insert(name.clone(), steps.clone());
                saved = true;
                true
            })
        } else {
            Ok(Library::default())
        };
        self.status = match result {
            Ok(_) if saved => i18n::format("Macro saved · {0}", &[&name]),
            Ok(_) => {
                self.dialog = Some(Dialog::Name {
                    action: NamedAction::Macro(steps),
                    input: name,
                });
                i18n::tr("Choose a new macro name.").into()
            }
            Err(e) => crate::status_line(&e.to_string()),
        };
    }

    pub(crate) fn play_macro(&mut self, name: &str) {
        let library = match Library::load() {
            Ok(library) => library,
            Err(e) => {
                self.status = crate::status_line(&e.to_string());
                return;
            }
        };
        let Some(steps) = library
            .0
            .get(name)
            .filter(|s| valid_name(name) && !s.is_empty() && s.len() <= MAX_STEPS)
        else {
            self.status = i18n::tr("Macro unavailable.").into();
            return;
        };
        let mut expected = self.active;
        for (i, id) in steps.iter().enumerate() {
            let halted = || i18n::format("Macro stopped at step {0}.", &[&(i + 1)]);
            if !self.macro_ready() || self.active != expected || !supported(id) {
                self.status = halted();
                return;
            }
            let Some(event) = self
                .profile
                .settings
                .keymap
                .actions(Context::Panels)
                .find(|b| b.id == id)
                .map(|b| b.event)
            else {
                self.status = halted();
                return;
            };
            self.status.clear();
            self.dispatch_panel(event);
            if id == "switch_panel" {
                expected ^= 1;
            }
            if !self.status.is_empty() || self.dialog.is_some() {
                if i + 1 < steps.len() {
                    self.status = halted();
                }
                return;
            }
        }
        self.status = i18n::format("Macro finished · {0}", &[&name]);
    }
}

use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::ffi::OsString;
use std::fs::{DirBuilder, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::i18n::{self, Language};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};

const MAX_PROFILE_BYTES: u64 = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Context {
    Panels,
    Editor,
    Viewer,
}

type Action = (&'static str, &'static str, &'static [&'static str]);

const PANELS: &[Action] = &[
    ("switch_panel", "Switch panel", &["Tab", "Shift+Tab"]),
    ("up", "Up", &["Up"]),
    ("down", "Down", &["Down"]),
    ("first", "First entry", &["Home"]),
    ("last", "Last entry", &["End"]),
    ("page_up", "Page up", &["PageUp"]),
    ("page_down", "Page down", &["PageDown"]),
    ("open", "Open", &["Enter"]),
    ("parent", "Parent directory", &["Ctrl+PageUp"]),
    ("mark", "Mark", &["Space"]),
    ("copy_names", "Copy names", &["Ctrl+Insert"]),
    (
        "copy_panel_names",
        "Copy panel names",
        &["Ctrl+Shift+Insert"],
    ),
    (
        "paste_command",
        "Paste from clipboard",
        &["Shift+Insert", "Ctrl+V"],
    ),
    ("copy_paths", "Copy full paths", &["Alt+Shift+Insert"]),
    ("mark_advance", "Mark and advance", &["Insert"]),
    (
        "insert_name",
        "Insert active name",
        &["Ctrl+Enter", "Ctrl+J"],
    ),
    (
        "insert_passive_name",
        "Insert passive name",
        &["Ctrl+Shift+Enter"],
    ),
    ("insert_marked", "Insert marked names", &["Ctrl+Alt+J"]),
    ("insert_path", "Insert active file path", &["Ctrl+Alt+P"]),
    (
        "insert_passive_path",
        "Insert passive file path",
        &["Ctrl+;"],
    ),
    ("insert_folder", "Insert active folder", &["Ctrl+Shift+["]),
    (
        "insert_passive_folder",
        "Insert passive folder",
        &["Ctrl+Shift+]"],
    ),
    ("apply_command", "Apply command", &["Ctrl+G"]),
    ("complete_command", "Complete command line", &["Ctrl+Space"]),
    ("user_menu", "User menu", &["F2"]),
    ("save_working_set", "Save working set", &["Alt+Shift+F2"]),
    ("record_macro", "Record macro", &["Ctrl+."]),
    ("menu", "Menu bar", &["F9"]),
    ("console", "Show or hide panels", &["Ctrl+O"]),
    ("swap_panels", "Swap panels", &["Ctrl+U"]),
    ("refresh", "Reread", &["Ctrl+R"]),
    ("same_folder", "Same folder", &["Ctrl+Alt+S"]),
    ("toggle_left", "Toggle left panel", &["Ctrl+F1"]),
    ("toggle_right", "Toggle right panel", &["Ctrl+F2"]),
    ("toggle_passive", "Toggle passive panel", &["Ctrl+Alt+H"]),
    ("toggle_keybar", "Toggle key bar", &["Ctrl+B"]),
    ("divider_left", "Divider left", &["Ctrl+Left"]),
    ("divider_right", "Divider right", &["Ctrl+Right"]),
    ("reset_width", "Reset width", &["Ctrl+Alt+Left"]),
    ("shorter", "Shorten panels", &["Ctrl+Up"]),
    ("taller", "Taller panels", &["Ctrl+Down"]),
    ("shorter_active", "Shorten active panel", &["Ctrl+Shift+Up"]),
    ("taller_active", "Taller active panel", &["Ctrl+Shift+Down"]),
    ("reset_height", "Reset heights", &["Ctrl+Alt+Up"]),
    ("range_up", "Mark up", &["Shift+Up"]),
    ("range_down", "Mark down", &["Shift+Down"]),
    ("range_home", "Mark to start", &["Shift+Home"]),
    ("range_end", "Mark to end", &["Shift+End"]),
    ("range_page_up", "Mark page up", &["Shift+PageUp"]),
    ("range_page_down", "Mark page down", &["Shift+PageDown"]),
    ("left_volumes", "Left panel volumes", &["Alt+F1"]),
    ("right_volumes", "Right panel volumes", &["Alt+F2"]),
    ("folder_history", "Folder history", &["Alt+F12"]),
    ("folder_shortcuts", "Folder shortcuts", &["Ctrl+Alt+B"]),
    ("screens", "Open screens", &["F12"]),
    ("document_history", "Document history", &["Alt+F11"]),
    ("history", "Command history", &["Alt+F8"]),
    ("fast_find", "Fast find", &["Ctrl+F"]),
    ("find_files", "Find files", &["Alt+F7"]),
    ("sort_name", "Sort by name", &["Ctrl+F3"]),
    ("sort_time", "Sort by time", &["Ctrl+F5"]),
    ("sort_size", "Sort by size", &["Ctrl+F6"]),
    ("show_hidden", "Show hidden", &["Ctrl+H"]),
    ("filter", "Filter", &["Ctrl+Alt+F"]),
    ("mark_mask", "Mark by mask", &["Ctrl+Alt+M", "Plus"]),
    ("unmark_mask", "Unmark by mask", &["Ctrl+Alt+U", "-"]),
    ("invert_selection", "Invert selection", &["Ctrl+Alt+I", "*"]),
    (
        "restore_selection",
        "Restore selection",
        &["Ctrl+Alt+R", "Ctrl+M"],
    ),
    ("sort_extension", "Sort by extension", &["Ctrl+F4"]),
    ("view", "View", &["F3"]),
    ("gallery_fullscreen", "Full-screen preview", &["Alt+4"]),
    ("gallery_compare", "Compare two shots", &["Alt+5"]),
    ("edit", "Edit", &["F4"]),
    ("new_file", "Open or create file", &["Shift+F4"]),
    ("copy", "Copy", &["F5"]),
    ("copy_cursor", "Copy current item", &["Shift+F5"]),
    ("move", "Move", &["F6"]),
    ("create_links", "Create links", &["Alt+F6"]),
    ("attributes", "File attributes", &["Ctrl+A"]),
    ("rename", "Rename", &["Shift+F6"]),
    ("mkdir", "Mkdir", &["F7"]),
    ("delete", "Delete selection", &["F8", "Delete", "Backspace"]),
    ("delete_cursor", "Delete current item", &["Shift+F8"]),
    ("permanent_delete", "Permanently delete", &["Shift+Delete"]),
    ("create_zip", "Create archive", &["Shift+F1"]),
    ("info_panel", "Filesystem info", &["Ctrl+L"]),
    ("tree_panel", "Directory tree", &["Ctrl+T"]),
    ("preview", "Quick view", &["Ctrl+Q"]),
    ("previous_page", "Previous page or video frame", &["["]),
    ("next_page", "Next page or video frame", &["]"]),
    ("video_start", "Video beginning", &["Alt+1"]),
    ("video_middle", "Video midpoint", &["Alt+2"]),
    ("video_end", "Video end", &["Alt+3"]),
    ("media_play", "Play or stop inline preview", &["Alt+6"]),
    ("video_play", "Passive panel / play video", &["Ctrl+P"]),
    ("image_zoom_in", "Zoom image in", &["Alt+="]),
    ("image_zoom_out", "Zoom image out", &["Alt+-"]),
    ("image_fit", "Fit image to panel", &["Alt+0"]),
    ("compare", "Compare folders", &["Ctrl+Alt+D"]),
    ("plugins", "Plugins", &["F11"]),
    ("quit", "Quit", &["F10"]),
    ("cancel", "Cancel operation", &["Esc"]),
];

pub(crate) fn panel_action_label(id: &str) -> &str {
    PANELS
        .iter()
        .find(|a| a.0 == id)
        .map_or(id, |a| i18n::tr(a.1))
}

const EDITOR: &[Action] = &[
    ("save", "Save", &["F2", "Ctrl+S"]),
    ("save_as", "Save as", &["Shift+F2", "Ctrl+Shift+S"]),
    ("encoding", "Select source encoding", &["Shift+F8"]),
    ("find", "Find", &["Ctrl+F", "F7"]),
    ("find_next", "Find next", &["F3", "Shift+F7"]),
    ("replace", "Replace", &["Ctrl+R", "Ctrl+H", "Ctrl+F7"]),
    ("undo", "Undo", &["Ctrl+Z"]),
    ("redo", "Redo", &["Ctrl+Y", "Ctrl+Shift+Z"]),
    ("editor_actions", "Editor actions", &["F11"]),
    ("complete", "Completion", &["Ctrl+N", "Ctrl+Space"]),
    ("set_bookmark", "Set bookmark", &["Alt+B"]),
    ("go_bookmark", "Go to bookmark", &["Alt+J"]),
    ("go_to_line", "Go to line", &["Alt+F8", "Ctrl+G"]),
    ("block_left", "Extend block left", &["Alt+Shift+Left"]),
    ("block_right", "Extend block right", &["Alt+Shift+Right"]),
    ("block_up", "Extend block up", &["Alt+Shift+Up"]),
    ("block_down", "Extend block down", &["Alt+Shift+Down"]),
    ("block_clear", "Deselect block", &["Ctrl+U"]),
    ("block_copy", "Copy block", &["Ctrl+Insert"]),
    ("block_cut", "Cut block", &["Shift+Delete", "Ctrl+X"]),
    ("system_paste", "Paste from clipboard", &["Ctrl+Alt+V"]),
    ("block_paste", "Paste block", &["Shift+Insert", "Ctrl+V"]),
    ("select_all", "Select all", &["Ctrl+A"]),
    ("screens", "Open screens", &["F12"]),
    ("close", "Close editor", &["Esc", "F10"]),
];

const VIEWER: &[Action] = &[
    ("up", "Up", &["Up"]),
    ("down", "Down", &["Down"]),
    ("left", "Scroll left", &["Left"]),
    ("right", "Scroll right", &["Right"]),
    ("first", "Start", &["Home"]),
    ("last", "End", &["End"]),
    ("page_up", "Page up", &["PageUp"]),
    ("page_down", "Page down", &["PageDown"]),
    ("wrap", "Wrap text", &["F2"]),
    ("word_wrap", "Word wrap", &["Shift+F2"]),
    ("edit_current", "Edit", &["F6"]),
    ("set_bookmark", "Set bookmark", &["Alt+B"]),
    ("go_bookmark", "Go to bookmark", &["Alt+J"]),
    ("dump", "Dump viewer", &["Shift+F4"]),
    ("copy_match", "Copy match", &["Ctrl+Insert"]),
    ("toggle_mode", "Toggle hex", &["F4", "X", "Shift+X"]),
    ("encoding", "Select source encoding", &["Shift+F8"]),
    ("find", "Find text", &["F7", "Ctrl+F"]),
    ("find_next", "Find next", &["Shift+F7"]),
    ("find_previous", "Find previous", &["Alt+F7"]),
    ("go_to", "Go to byte", &["Ctrl+G"]),
    ("screens", "Open screens", &["F12"]),
    ("close", "Close viewer", &["Esc", "F3", "Q", "Shift+Q"]),
    ("quit", "Quit", &["F10"]),
];

impl Context {
    fn index(self) -> usize {
        match self {
            Self::Panels => 0,
            Self::Editor => 1,
            Self::Viewer => 2,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Panels => "panels",
            Self::Editor => "editor",
            Self::Viewer => "viewer",
        }
    }
}

#[derive(Clone)]
pub(crate) struct HelpBinding {
    pub(crate) id: &'static str,
    pub(crate) label: &'static str,
    pub(crate) event: KeyEvent,
    pub(crate) keys: String,
}

pub(crate) struct Keymap([ContextMap; 3]);

struct ContextMap {
    effective: HashMap<Chord, Chord>,
    defaults: HashSet<Chord>,
    help: Vec<HelpBinding>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Chord(KeyCode, KeyModifiers);

impl Chord {
    fn from_event(event: KeyEvent) -> Self {
        let mut key = event.code;
        let mut modifiers = event.modifiers;
        if key == KeyCode::KeypadBegin && modifiers.contains(KeyModifiers::CONTROL) {
            key = if modifiers.contains(KeyModifiers::ALT) {
                KeyCode::Up
            } else {
                KeyCode::Left
            };
            modifiers.insert(KeyModifiers::ALT);
        }
        if key == KeyCode::BackTab {
            key = KeyCode::Tab;
            modifiers.insert(KeyModifiers::SHIFT);
        }
        if let KeyCode::Char(ch) = key {
            key = KeyCode::Char(ch.to_ascii_lowercase());
        }
        Self(key, modifiers)
    }

    fn event(self) -> KeyEvent {
        KeyEvent::new(self.0, self.1)
    }

    fn reserved(self) -> bool {
        self.0 == KeyCode::Esc
            || self == Self(KeyCode::F(1), KeyModifiers::NONE)
            || self == Self(KeyCode::Char('h'), KeyModifiers::ALT)
            || (self.0 == KeyCode::Char('c') && self.1.contains(KeyModifiers::CONTROL))
    }

    fn parse(input: &str) -> io::Result<Self> {
        let mut parts = input.trim().split('+').peekable();
        let mut modifiers = KeyModifiers::NONE;
        let raw_key = loop {
            let part = parts.next().unwrap_or_default().trim();
            if parts.peek().is_none() {
                break part;
            }
            let flag = match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => KeyModifiers::CONTROL,
                "alt" => KeyModifiers::ALT,
                "shift" => KeyModifiers::SHIFT,
                _ => {
                    return Err(invalid(i18n::format(
                        "unknown key modifier {0}",
                        &[&format!("{part:?}")],
                    )));
                }
            };
            if modifiers.contains(flag) {
                return Err(invalid(i18n::tr("repeated key modifier")));
            }
            modifiers.insert(flag);
        };
        let normalized = raw_key.to_ascii_lowercase();
        let key = normalized.as_str();
        let code = match key {
            "esc" | "escape" => KeyCode::Esc,
            "tab" => KeyCode::Tab,
            "enter" | "return" => KeyCode::Enter,
            "backspace" => KeyCode::Backspace,
            "insert" => KeyCode::Insert,
            "delete" => KeyCode::Delete,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "pageup" => KeyCode::PageUp,
            "pagedown" => KeyCode::PageDown,
            "space" => KeyCode::Char(' '),
            "plus" => KeyCode::Char('+'),
            _ => {
                let mut chars = key.chars();
                if let (Some(ch), None) = (chars.next(), chars.next()) {
                    if ch.is_control() {
                        return Err(invalid(i18n::tr("invalid key character")));
                    }
                    KeyCode::Char(ch)
                } else if let Some(number) = key
                    .strip_prefix('f')
                    .and_then(|value| value.parse::<u8>().ok())
                    .filter(|value| (1..=24).contains(value))
                {
                    KeyCode::F(number)
                } else {
                    return Err(invalid(i18n::format(
                        "unknown key {0}",
                        &[&format!("{raw_key:?}")],
                    )));
                }
            }
        };
        Ok(Self(code, modifiers))
    }
}

impl ContextMap {
    fn compile(context: Context, actions: &[Action], raw: &Bindings) -> io::Result<Self> {
        let mut map = Self {
            effective: HashMap::new(),
            defaults: HashSet::new(),
            help: Vec::new(),
        };
        let mut claims = HashMap::new();
        let mut overrides = HashMap::new();
        for (id, keys) in raw {
            let Some(action) = actions.iter().find(|action| action.0 == id) else {
                return Err(invalid(i18n::format(
                    "unknown action {0}",
                    &[&format!("{}.{id}", context.name())],
                )));
            };
            let mut parsed = Vec::new();
            for text in keys.as_slice() {
                let chord = Chord::parse(text).map_err(|error| {
                    invalid(i18n::format(
                        "{0}: {1}",
                        &[&format!("{}.{id}", context.name()), &error],
                    ))
                })?;
                let help = matches!(context, Context::Panels)
                    && chord.0 == KeyCode::Char('?')
                    && !chord
                        .1
                        .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL);
                if (chord.reserved() && chord.0 != KeyCode::Esc) || help {
                    return Err(invalid(i18n::format("{0} is reserved", &[text])));
                }
                if chord.0 == KeyCode::Esc && action.2.first() != Some(&"Esc") {
                    return Err(invalid(i18n::tr("Esc is reserved for cancel or close")));
                }
                if matches!(context, Context::Editor)
                    && matches!(chord.0, KeyCode::Char(_))
                    && !chord
                        .1
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                {
                    return Err(invalid(i18n::tr(
                        "editor commands need Ctrl, Alt, or a non-text key",
                    )));
                }
                if claims.insert(chord, id.as_str()).is_some() {
                    return Err(invalid(i18n::format(
                        "duplicate shortcut {0} in [{1}]",
                        &[text, &context.name()],
                    )));
                }
                parsed.push((chord, text.as_str()));
            }
            overrides.insert(id.as_str(), parsed);
        }
        for &(id, label, names) in actions {
            let canonical = Chord::parse(names[0]).expect("valid default key");
            let mut active = Vec::new();
            let configured = overrides.get(id);
            for &name in names {
                let chord = Chord::parse(name).expect("valid default key");
                map.defaults.insert(chord);
                if chord.reserved() || (configured.is_none() && !claims.contains_key(&chord)) {
                    active.push((chord, name));
                }
            }
            if let Some(configured) = configured {
                active.extend(
                    configured
                        .iter()
                        .copied()
                        .filter(|(chord, _)| !chord.reserved()),
                );
            }
            let mut display = Vec::new();
            for (key, name) in active {
                map.effective.insert(key, canonical);
                display.push(name);
            }
            map.help.push(HelpBinding {
                id,
                label,
                event: canonical.event(),
                keys: display.join(" / "),
            });
        }
        Ok(map)
    }
}

impl Keymap {
    fn compile(raw: &RawSettings) -> io::Result<Self> {
        Ok(Self([
            ContextMap::compile(Context::Panels, PANELS, &raw.panels)?,
            ContextMap::compile(Context::Editor, EDITOR, &raw.editor)?,
            ContextMap::compile(Context::Viewer, VIEWER, &raw.viewer)?,
        ]))
    }

    pub(crate) fn resolve(&self, context: Context, event: KeyEvent) -> Option<KeyEvent> {
        let map = &self.0[context.index()];
        let chord = Chord::from_event(event);
        if let Some(&canonical) = map.effective.get(&chord) {
            Some(KeyEvent::new_with_kind_and_state(
                canonical.0,
                canonical.1,
                event.kind,
                event.state,
            ))
        } else if matches!(context, Context::Viewer)
            && matches!(chord.0, KeyCode::Char('0'..='9'))
            && (chord.1 == KeyModifiers::CONTROL
                || chord.1 == KeyModifiers::CONTROL | KeyModifiers::SHIFT)
            && !map.defaults.contains(&chord)
        {
            Some(event)
        } else if map.defaults.contains(&chord) || matches!(context, Context::Viewer) {
            None
        } else {
            Some(event)
        }
    }

    pub(crate) fn actions(&self, context: Context) -> impl Iterator<Item = &HelpBinding> {
        self.0[context.index()].help.iter()
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum KeyNames {
    Single(String),
    Multiple(Vec<String>),
}

impl KeyNames {
    fn as_slice(&self) -> &[String] {
        match self {
            Self::Single(key) => std::slice::from_ref(key),
            Self::Multiple(keys) => keys,
        }
    }
}

type Bindings = BTreeMap<String, KeyNames>;

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent user preferences in the TOML format"
)]
struct RawSettings {
    remember_panels: bool,
    use_trash: bool,
    remember_folders: bool,
    remember_commands: bool,
    remember_documents: bool,
    quick_view: bool,
    macro_keys: BTreeMap<String, String>,
    user_menu: Option<crate::customize::MenuConfig>,
    associations: Vec<crate::associations::Association>,
    panels: Bindings,
    editor: Bindings,
    viewer: Bindings,
}

impl Default for RawSettings {
    fn default() -> Self {
        Self {
            remember_panels: true,
            use_trash: true,
            remember_folders: true,
            remember_commands: true,
            remember_documents: true,
            quick_view: false,
            macro_keys: BTreeMap::new(),
            user_menu: None,
            associations: Vec::new(),
            panels: Bindings::new(),
            editor: Bindings::new(),
            viewer: Bindings::new(),
        }
    }
}

#[allow(
    clippy::struct_excessive_bools,
    reason = "independent user preferences"
)]
pub(crate) struct Settings {
    pub(crate) remember_panels: bool,
    pub(crate) use_trash: bool,
    pub(crate) remember_folders: bool,
    pub(crate) remember_commands: bool,
    pub(crate) remember_documents: bool,
    pub(crate) quick_view: bool,
    pub(crate) keymap: Keymap,
    pub(crate) macro_keys: MacroKeys,
    pub(crate) associations: Vec<crate::associations::Association>,
    user_menu: Option<Vec<crate::customize::Item>>,
    source: Option<String>,
}

pub(crate) struct MacroKeys(HashMap<Chord, (String, String)>);

impl MacroKeys {
    fn compile(map: &Keymap, entries: &BTreeMap<String, String>) -> io::Result<Self> {
        let mut keys = HashMap::new();
        for (name, text) in entries {
            let chord = Chord::parse(text)?;
            if chord.reserved()
                || map.0[Context::Panels.index()]
                    .effective
                    .contains_key(&chord)
                || !(chord.1.contains(KeyModifiers::CONTROL) || matches!(chord.0, KeyCode::F(_)))
                || keys.insert(chord, (name.clone(), text.clone())).is_some()
            {
                return Err(invalid(i18n::format(
                    "Invalid macro shortcut: {0}",
                    &[text],
                )));
            }
        }
        Ok(Self(keys))
    }

    pub(crate) fn lookup(&self, key: KeyEvent) -> Option<&str> {
        self.0
            .get(&Chord::from_event(key))
            .map(|(name, _)| name.as_str())
    }
    pub(crate) fn label(&self, name: &str) -> &str {
        self.0
            .values()
            .find(|(id, _)| id == name)
            .map_or("", |(_, label)| label.as_str())
    }
}

impl Settings {
    pub(crate) fn user_menu(&self) -> Vec<crate::customize::Item> {
        self.user_menu.clone().unwrap_or_else(|| {
            [
                (i18n::tr("Current directory"), "pwd"),
                (i18n::tr("Disk space"), "df -h ."),
                (i18n::tr("List all files"), "ls -la"),
            ]
            .into_iter()
            .map(|(name, cmd)| crate::customize::Item::command(name, cmd))
            .collect()
        })
    }

    fn compile(raw: &RawSettings) -> io::Result<Self> {
        let keymap = Keymap::compile(raw)?;
        Ok(Self {
            remember_panels: raw.remember_panels,
            use_trash: raw.use_trash,
            remember_folders: raw.remember_folders,
            remember_commands: raw.remember_commands,
            remember_documents: raw.remember_documents,
            quick_view: raw.quick_view,
            macro_keys: MacroKeys::compile(&keymap, &raw.macro_keys)?,
            keymap,
            user_menu: raw
                .user_menu
                .as_ref()
                .map(crate::customize::MenuConfig::entries)
                .transpose()?,
            source: None,
            associations: raw.associations.clone(),
        })
    }

    fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        let source = std::str::from_utf8(bytes).map_err(invalid)?;
        let raw: RawSettings = toml::from_str(source).map_err(invalid)?;
        let mut settings = Self::compile(&raw)?;
        settings.source = Some(source.to_owned());
        Ok(settings)
    }

    pub(crate) fn save_section<T: Serialize>(
        &mut self,
        section: &str,
        values: &[T],
    ) -> io::Result<()> {
        let path = profile_paths()
            .0
            .ok_or_else(|| invalid(i18n::tr("Profile directory unavailable")))?;
        let _lock = crate::profile_data::lock(&path)?;
        if path.symlink_metadata().is_ok_and(|m| !m.is_file()) {
            return Err(invalid(i18n::tr("a regular profile file is required")));
        }
        let current = load_at(&path, |b| Ok(b.to_vec()))?;
        if current.as_deref() != self.source.as_deref().map(str::as_bytes) {
            return Err(invalid(i18n::tr(
                "Settings changed. Restart Farma before saving.",
            )));
        }
        let mut doc = self
            .source
            .as_deref()
            .unwrap_or_default()
            .parse::<toml_edit::DocumentMut>()
            .map_err(invalid)?;
        let mut replacement = toml::to_string(&BTreeMap::from([(section, values)]))
            .map_err(invalid)?
            .parse::<toml_edit::DocumentMut>()
            .map_err(invalid)?;
        doc[section] = replacement.remove(section).expect("serialized section");
        let mut text = doc.to_string();
        if !text.ends_with('\n') {
            text.push('\n');
        }
        if text.len() as u64 > MAX_PROFILE_BYTES {
            return Err(invalid(i18n::tr("profile file exceeds 64 KiB")));
        }
        let checked = Self::from_bytes(text.as_bytes())?;
        save_text(&path, &text)?;
        *self = checked;
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) panels: [Option<PathBuf>; 2],
}

#[derive(Deserialize, Serialize)]
struct StoredState {
    panels: [Option<Vec<u8>>; 2],
}

pub(crate) struct Profile {
    pub(crate) settings: Settings,
    pub(crate) state: State,
    pub(crate) warning: Option<String>,
    state_path: Option<PathBuf>,
}

impl Profile {
    pub(crate) fn load() -> io::Result<Self> {
        let (config, state) = profile_paths();
        Self::read(config.as_deref(), state)
    }

    fn read(config_path: Option<&Path>, state_path: Option<PathBuf>) -> io::Result<Self> {
        let mut warning = None;
        let defaults = || Settings::compile(&RawSettings::default());
        let settings = match config_path
            .map(|path| load_at(path, Settings::from_bytes))
            .transpose()
        {
            Ok(Some(Some(value))) => value,
            Ok(_) => defaults()?,
            Err(error) => {
                warning = Some(i18n::format("Settings ignored ({0})", &[&error]));
                defaults()?
            }
        };
        let state = if settings.remember_panels
            && let Some(path) = &state_path
        {
            match load_at(path, decode_state) {
                Ok(value) => value.unwrap_or_default(),
                Err(error) => {
                    warning.get_or_insert_with(|| {
                        i18n::format("Session state ignored ({0})", &[&error])
                    });
                    State::default()
                }
            }
        } else {
            State::default()
        };
        Ok(Self {
            settings,
            state,
            warning,
            state_path,
        })
    }

    pub(crate) fn save(&self, panels: [PathBuf; 2]) -> io::Result<()> {
        let Some(path) = &self.state_path else {
            return Ok(());
        };
        if !self.settings.remember_panels {
            return Ok(());
        }
        let panels = panels.map(Some);
        if panels == self.state.panels {
            return Ok(());
        }
        let state = StoredState {
            panels: panels.map(|path| path.map(|path| path.as_os_str().as_bytes().to_vec())),
        };
        let parent = path
            .parent()
            .ok_or_else(|| invalid(i18n::tr("session state path has no parent directory")))?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut temporary, &state)?;
        temporary.write_all(b"\n")?;
        temporary.as_file().sync_all()?;
        temporary.persist(path).map_err(|error| error.error)?;
        Ok(())
    }
}

fn decode_state(bytes: &[u8]) -> io::Result<State> {
    let stored: StoredState = serde_json::from_slice(bytes).map_err(invalid)?;
    let panels = stored.panels.map(|path| {
        path.and_then(|path| {
            let absolute = PathBuf::from(OsString::from_vec(path));
            absolute.is_absolute().then_some(absolute)
        })
    });
    Ok(State { panels })
}

fn load_at<T>(path: &Path, parse: impl FnOnce(&[u8]) -> io::Result<T>) -> io::Result<Option<T>> {
    let result = (|| {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !file.metadata()?.is_file() {
            return Err(invalid(i18n::tr("a regular profile file is required")));
        }
        let mut bytes = Vec::new();
        let read = file.take(MAX_PROFILE_BYTES + 1).read_to_end(&mut bytes)?;
        if read as u64 > MAX_PROFILE_BYTES {
            return Err(invalid(i18n::tr("profile file exceeds 64 KiB")));
        }
        parse(&bytes).map(Some)
    })();
    result.map_err(|error| {
        io::Error::new(
            error.kind(),
            i18n::format("{0}: {1}", &[&path.display(), &error]),
        )
    })
}

fn language_path() -> Option<PathBuf> {
    profile_paths()
        .0
        .map(|config| config.with_file_name("language"))
}

pub(crate) fn preferred_language() -> Language {
    language_path()
        .and_then(|path| {
            load_at(&path, |bytes| {
                let code = std::str::from_utf8(bytes).map_err(invalid)?;
                Language::from_code(code.trim())
                    .ok_or_else(|| invalid(i18n::tr("unknown language code")))
            })
            .ok()
            .flatten()
        })
        .unwrap_or_else(Language::system)
}

pub(crate) fn save_language(language: Language) -> io::Result<()> {
    let path = language_path().ok_or_else(|| invalid(i18n::tr("Profile directory unavailable")))?;
    save_text(&path, &format!("{}\n", language.code()))
}

pub(crate) fn preference(name: &str) -> Option<String> {
    let path = profile_paths().1?.with_file_name(name);
    load_at(&path, |bytes| {
        std::str::from_utf8(bytes)
            .map(|s| s.trim().to_owned())
            .map_err(invalid)
    })
    .ok()
    .flatten()
}

pub(crate) fn save_preference(name: &str, value: &str) -> io::Result<()> {
    let path = profile_paths()
        .1
        .ok_or_else(|| invalid(i18n::tr("Profile directory unavailable")))?
        .with_file_name(name);
    save_text(&path, &format!("{value}\n"))
}

fn save_text(path: &Path, value: &str) -> io::Result<()> {
    let parent = path.parent().expect("profile file has a parent");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(value.as_bytes())?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub(crate) fn profile_paths() -> (Option<PathBuf>, Option<PathBuf>) {
    let override_dir = env::var_os("FARMA_HOME")
        .filter(|dir| !dir.is_empty())
        .and_then(|dir| std::path::absolute(dir).ok());
    if let Some(dir) = override_dir {
        return (Some(dir.join("config.toml")), Some(dir.join("state.json")));
    }
    let home = absolute_env("HOME");
    #[cfg(target_os = "macos")]
    {
        let dir = home.map(|home| home.join("Library/Application Support/Farma"));
        (
            dir.as_ref().map(|dir| dir.join("config.toml")),
            dir.map(|dir| dir.join("state.json")),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let config = absolute_env("XDG_CONFIG_HOME")
            .or_else(|| home.as_ref().map(|home| home.join(".config")));
        let state =
            absolute_env("XDG_STATE_HOME").or_else(|| home.map(|home| home.join(".local/state")));
        (
            config.map(|dir| dir.join("farma/config.toml")),
            state.map(|dir| dir.join("farma/state.json")),
        )
    }
}

fn absolute_env(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
}

fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn remapped_keys_reuse_the_command_and_release_the_old_binding() -> io::Result<()> {
        let settings =
            Settings::from_bytes(b"[panels]\ncopy = 'C'\nmove = 'F5'\n[editor]\nsave = 'Alt+S'\n")?;
        let key = |text| Chord::parse(text).unwrap().event();
        let keymap = settings.keymap;
        assert_eq!(keymap.resolve(Context::Panels, key("C")), Some(key("F5")));
        assert_eq!(keymap.resolve(Context::Panels, key("F5")), Some(key("F6")));
        assert_eq!(keymap.resolve(Context::Panels, key("F6")), None);
        assert_eq!(keymap.resolve(Context::Editor, key("F2")), None);
        assert_eq!(
            keymap.resolve(Context::Editor, key("Alt+S")),
            Some(key("F2"))
        );
        assert_eq!(keymap.resolve(Context::Editor, key("S")), Some(key("S")));
        let row = keymap
            .actions(Context::Panels)
            .find(|row| row.id == "copy")
            .unwrap();
        assert_eq!(row.label, "Copy");
        assert_eq!(row.keys, "C");
        assert_eq!(row.event, key("F5"));
        Ok(())
    }

    #[test]
    fn rejects_conflicts_and_reserved_or_bare_editor_bindings() {
        for source in [
            "[panels]\ncopy = 'Alt+H'",
            "[panels]\ncopy = 'Ctrl+C'",
            "[panels]\ncopy = 'F1'",
            "[panels]\ncopy = '?'",
            "[viewer]\nup = 'Esc'",
            "[editor]\nsave = 'X'",
            "[panels]\ncopy = 'F11'\nmove = 'F11'",
            "[panels]\nmissing = 'Alt+P'",
            "[macro_keys]\nPick = 'F8'",
            "[macro_keys]\nPick = 'X'",
            "[macro_keys]\nPick = 'Ctrl+Alt+K'\nSecond = 'Ctrl+Alt+K'",
        ] {
            assert!(Settings::from_bytes(source.as_bytes()).is_err(), "{source}");
        }
    }

    #[test]
    fn disabled_close_retains_escape() -> io::Result<()> {
        let settings = Settings::from_bytes(b"[viewer]\nclose = []")?;
        let map = settings.keymap;
        assert_eq!(
            map.resolve(Context::Viewer, Chord::parse("F3")?.event()),
            None
        );
        let escape = Chord::parse("Esc")?.event();
        assert_eq!(map.resolve(Context::Viewer, escape), Some(escape));
        Ok(())
    }

    #[test]
    fn missing_and_malformed_profiles_fall_back_and_session_bytes_round_trip() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let config = dir.path().join("config.toml");
        let state = dir.path().join("state.json");
        let profile = Profile::read(Some(&config), Some(state.clone()))?;
        assert!(profile.warning.is_none());
        assert!(!profile.settings.quick_view);
        assert!(!state.exists());

        fs::write(&config, b"broken configure!")?;
        let fallback = Profile::read(Some(&config), Some(state.clone()))?;
        assert!(fallback.warning.is_some());
        let left = dir.path().join(OsString::from_vec(b"left-\xff".to_vec()));
        let right = dir.path().join("right");
        fallback.save([left.clone(), right.clone()])?;
        assert_eq!(fs::metadata(&state)?.permissions().mode() & 0o777, 0o600);
        let reopened = Profile::read(None, Some(state.clone()))?;
        assert_eq!(reopened.state.panels, [Some(left), Some(right)]);

        fs::write(&config, b"remember_panels = false\nquick_view = true\n")?;
        let disabled = Profile::read(Some(&config), Some(state.clone()))?;
        assert!(disabled.settings.quick_view);
        assert_eq!(disabled.state.panels, [None, None]);
        let original = fs::read(&state)?;
        disabled.save([dir.path().to_owned(), dir.path().to_owned()])?;
        assert_eq!(fs::read(&state)?, original);
        Ok(())
    }
}

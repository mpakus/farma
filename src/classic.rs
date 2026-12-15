//! Character-cell layout and colours of the classic Far console.
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::i18n::{Language, tr};
use crate::settings::{Context, Keymap};

const BLACK: Color = Color::Rgb(0, 0, 0);
const BLUE: Color = Color::Rgb(0, 0, 128);
const TEAL: Color = Color::Rgb(0, 128, 128);
const CYAN: Color = Color::Rgb(0, 255, 255);
const WHITE: Color = Color::Rgb(255, 255, 255);
const YELLOW: Color = Color::Rgb(255, 255, 0);
pub(crate) const PANEL: Style = Style::new().fg(CYAN).bg(BLUE);
pub(crate) const FRAME: Style = PANEL;
pub(crate) const FILE: Style = PANEL;
pub(crate) const FOLDER: Style = PANEL.fg(WHITE);
pub(crate) const EXEC: Style = PANEL.fg(Color::Rgb(0, 255, 0));
pub(crate) const HEADER: Style = PANEL.fg(YELLOW);
pub(crate) const MARK: Style = HEADER;
pub(crate) const SELECT: Style = Style::new().fg(BLACK).bg(TEAL);
pub(crate) const COMMAND: Style = Style::new().fg(Color::Rgb(192, 192, 192)).bg(BLACK);
const MENU: Style = SELECT.fg(WHITE);
const FOCUS: Style = COMMAND.fg(WHITE);

pub(crate) fn local_time(time: SystemTime) -> Option<(String, String)> {
    let secs = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs()).ok()?,
        Err(error) => {
            let d = error.duration();
            -i64::try_from(d.as_secs()).ok()? - i64::from(d.subsec_nanos() != 0)
        }
    };
    let date = local_calendar(secs)?;
    Some((
        format!(
            "{:02}.{:02}.{:02}",
            date.tm_mday,
            date.tm_mon + 1,
            (date.tm_year + 1900).rem_euclid(100)
        ),
        format!("{:02}:{:02}", date.tm_hour, date.tm_min),
    ))
}

pub(crate) fn local_calendar(secs: i64) -> Option<libc::tm> {
    let mut result = std::mem::MaybeUninit::<libc::tm>::uninit();
    // Both target platforms use 64-bit time_t. localtime_r initializes the supplied tm on success.
    #[allow(unsafe_code)]
    unsafe {
        if libc::localtime_r(&raw const secs, result.as_mut_ptr()).is_null() {
            None
        } else {
            Some(result.assume_init())
        }
    }
}

pub(crate) const GROUPS: [&str; 5] = ["Left", "Files", "Commands", "Options", "Right"];
pub(crate) const USER: usize = GROUPS.len();
const HISTORY: usize = USER + 1;
const LANGUAGES: usize = HISTORY + 1;
const LEFT_VOLUMES: usize = LANGUAGES + 1;
const RIGHT_VOLUMES: usize = LEFT_VOLUMES + 1;
const SCREENS: usize = RIGHT_VOLUMES + 1;
const DOCUMENTS: usize = SCREENS + 1;
const ASSOCIATIONS: usize = DOCUMENTS + 1;
const COMPLETIONS: usize = ASSOCIATIONS + 1;
const ACTIONS: usize = COMPLETIONS + 1;
const SETS: usize = ACTIONS + 1;
pub(crate) const RULES: usize = SETS + 1;

fn initial_matches(label: &str, ch: char) -> bool {
    label
        .chars()
        .next()
        .is_some_and(|first| first.to_lowercase().eq(ch.to_lowercase()))
}

pub(crate) fn group_shortcut(ch: char) -> Option<usize> {
    GROUPS
        .iter()
        .position(|label| initial_matches(label, ch))
        .or_else(|| {
            let mut matches = GROUPS
                .iter()
                .enumerate()
                .filter(|(_, label)| initial_matches(tr(label), ch));
            let (group, _) = matches.next()?;
            matches.next().is_none().then_some(group)
        })
}

fn group_cells(area: Rect) -> impl Iterator<Item = Rect> {
    menu_cells(area, GROUPS.map(tr))
}

fn menu_cells(area: Rect, labels: [&str; 5]) -> impl Iterator<Item = Rect> {
    let indent = if area.width >= 60 { 2 } else { 0 };
    let padding = if area.width >= 60 { 4 } else { 2 };
    let available = area
        .width
        .saturating_sub(indent + if area.width >= 48 { 6 } else { 0 });
    let text = labels.map(|label| u16::try_from(label.width()).unwrap_or(u16::MAX));
    let space = available.saturating_sub(text.iter().sum::<u16>()) / 5;
    let mut widths = text.map(|w| w + padding.min(space));
    // Long translations on a narrow terminal share the available cells.
    while widths.iter().sum::<u16>() > available {
        *widths.iter_mut().max().expect("five groups") -= 1;
    }
    let mut x = area.x.saturating_add(indent);
    widths.into_iter().map(move |width| {
        let rect = Rect::new(x, area.y, width, area.height.min(1));
        x += width;
        rect
    })
}

pub(crate) fn group_at(area: Rect, x: u16) -> Option<usize> {
    group_cells(area).position(|rect| (rect.x..rect.right()).contains(&x))
}

pub(crate) fn top(frame: &mut Frame, area: Rect, selected: Option<usize>) {
    frame.render_widget(Block::new().style(SELECT), area);
    for (i, (label, rect)) in GROUPS.iter().zip(group_cells(area)).enumerate() {
        let style = if selected == Some(i) { FOCUS } else { SELECT };
        frame.render_widget(Paragraph::new(tr(label)).centered().style(style), rect);
    }
    if area.width >= 48
        && let Some((_, clock)) = local_time(SystemTime::now())
    {
        frame.render_widget(
            Paragraph::new(clock).right_aligned().style(SELECT),
            Rect::new(area.right() - 5, area.y, 5, area.height),
        );
    }
}

pub(crate) fn key_cells(area: Rect) -> impl Iterator<Item = Rect> {
    (0..10_u16).map(move |i| {
        let edge =
            |n: u16| u16::try_from(u32::from(area.width) * u32::from(n) / 10).unwrap_or(area.width);
        Rect::new(area.x + edge(i), area.y, edge(i + 1) - edge(i), area.height)
    })
}

pub(crate) struct KeyBar([String; 10]);

/// Keep each shortcut beside its label when a footer needs multiple rows.
pub(crate) fn action_hints(hints: &str, width: u16) -> ratatui::text::Text<'_> {
    use ratatui::text::{Line, Text};
    let mut text = Text::default();
    let mut line = Line::default();
    for action in hints.split("  ") {
        if !line.spans.is_empty() {
            if line.width() + 2 + action.width() > usize::from(width) {
                text.push_line(std::mem::take(&mut line));
            } else {
                line.push_span("  ");
            }
        }
        line.push_span(action);
    }
    text.push_line(line);
    text
}

// Keep long paths and diagnostics readable even when one word spans several rows.
pub(crate) fn wrapped_lines(text: &str, width: usize) -> Vec<ratatui::text::Line<'_>> {
    use ratatui::text::Line;
    use unicode_segmentation::UnicodeSegmentation;
    let mut rows = Vec::new();
    for line in text.lines() {
        let (mut start, mut used) = (0, 0);
        for (at, cluster) in line.grapheme_indices(true) {
            let cells = cluster.width();
            if used != 0 && used + cells > width.max(1) {
                rows.push(Line::from(&line[start..at]));
                start = at;
                used = 0;
            }
            used += cells;
        }
        rows.push(Line::from(&line[start..]));
    }
    rows
}

impl KeyBar {
    pub(crate) fn new(context: Context, map: &Keymap) -> Self {
        Self(std::array::from_fn(|index| {
            if index == 0 {
                return tr("Help").to_owned();
            }
            let event = KeyEvent::new(
                KeyCode::F(u8::try_from(index + 1).unwrap()),
                KeyModifiers::NONE,
            );
            let Some(key) = map.resolve(context, event) else {
                return String::new();
            };
            let Some(action) = map.actions(context).find(|b| b.event == key) else {
                return String::new();
            };
            tr(match action.id {
                "menu" => "ConfMn",
                "user_menu" => "UserMn",
                "move" => "RenMov",
                "mkdir" => "MkFold",
                "delete" => "Delete",
                "find_next" => "Next",
                "toggle_mode" => "Hex",
                _ => action.label,
            })
            .to_owned()
        }))
    }
    pub(crate) fn results(map: &Keymap) -> Self {
        let mut bar = Self::new(Context::Panels, map);
        for index in 1..10_u8 {
            let event = KeyEvent::from(KeyCode::F(index + 1));
            if map.resolve(Context::Panels, event).is_some_and(|k| {
                k.code == KeyCode::F(2)
                    && (k.modifiers.is_empty()
                        || k.modifiers == KeyModifiers::ALT | KeyModifiers::SHIFT)
            }) {
                tr("Save").clone_into(&mut bar.0[usize::from(index)]);
            } else if !map.resolve(Context::Panels, event).is_some_and(|k| {
                matches!(k.code, KeyCode::F(3..=5 | 9..=11)) || k.code == KeyCode::Esc
            }) {
                bar.0[usize::from(index)].clear();
            }
        }
        bar
    }

    pub(crate) fn draw(&self, frame: &mut Frame, area: Rect) {
        frame.render_widget(Block::new().style(COMMAND), area);
        for (i, rect) in key_cells(area).enumerate() {
            let number = (i + 1).to_string();
            let width = rect
                .width
                .min(u16::try_from(number.len()).expect("F1 to F10"));
            frame.render_widget(
                Paragraph::new(number).style(COMMAND),
                Rect::new(rect.x, rect.y, width, rect.height),
            );
            frame.render_widget(
                Paragraph::new(self.0[i].as_str()).style(SELECT),
                Rect::new(rect.x + width, rect.y, rect.width - width, rect.height),
            );
        }
    }
}

#[derive(Clone)]
pub(crate) enum Command {
    Binding(&'static str),
    Volume(usize, std::path::PathBuf),
    Help,
    Language,
    SetLanguage(Language),
    CheckUpdates,
    ToggleUpdates,
    Panel(crate::panels::View),
    Refresh,
    Shell,
    RunLine,
    User(usize),
    EditorAction(crate::editor_plugins::actions::Action),
    Sets(crate::working_sets::Action),
    Macro(String),
    Rules,
    Rule(usize),
    Recall(usize),
    Complete(usize, String),
    Screen(usize),
    Document(crate::history::Entry<crate::screens::DocumentEntry>),
    Association(std::path::PathBuf, String),
}

pub(crate) struct Menu {
    pub group: usize,
    pub row: usize,
    items: Vec<(String, String, Command)>,
}

const COMMANDS: &[(&str, Command)] = {
    use Command::{Binding, Refresh, RunLine, Shell};
    &[
        ("User menu", Binding("user_menu")),
        ("Swap panels", Binding("swap_panels")),
        ("Show or hide panels", Binding("console")),
        ("Reread panels", Refresh),
        ("Terminal shell", Shell),
        ("Run line in terminal", RunLine),
        ("Command history", Binding("history")),
        ("Document history", Binding("document_history")),
        ("Open screens", Binding("screens")),
        ("Find files", Binding("find_files")),
        ("Folder history", Binding("folder_history")),
        ("Folder shortcuts", Binding("folder_shortcuts")),
        ("Fast find", Binding("fast_find")),
        ("Compare folders", Binding("compare")),
        ("Plugins", Binding("plugins")),
        ("Insert active name", Binding("insert_name")),
        ("Insert passive name", Binding("insert_passive_name")),
        ("Insert marked names", Binding("insert_marked")),
        ("Insert active file path", Binding("insert_path")),
        ("Insert passive file path", Binding("insert_passive_path")),
        ("Insert active folder", Binding("insert_folder")),
        ("Insert passive folder", Binding("insert_passive_folder")),
        ("Complete command line", Binding("complete_command")),
        ("Reread", Binding("refresh")),
        ("Same folder", Binding("same_folder")),
        ("Toggle left panel", Binding("toggle_left")),
        ("Toggle right panel", Binding("toggle_right")),
        ("Toggle passive panel", Binding("toggle_passive")),
        ("Toggle key bar", Binding("toggle_keybar")),
        ("Divider left", Binding("divider_left")),
        ("Divider right", Binding("divider_right")),
        ("Reset width", Binding("reset_width")),
        ("Shorten panels", Binding("shorter")),
        ("Taller panels", Binding("taller")),
        ("Shorten active panel", Binding("shorter_active")),
        ("Taller active panel", Binding("taller_active")),
        ("Reset heights", Binding("reset_height")),
        ("Mark up", Binding("range_up")),
        ("Mark down", Binding("range_down")),
        ("Mark to start", Binding("range_home")),
        ("Mark to end", Binding("range_end")),
        ("Mark page up", Binding("range_page_up")),
        ("Mark page down", Binding("range_page_down")),
        ("File associations", Command::Rules),
    ]
};

impl Menu {
    fn volume_command(group: usize) -> Command {
        Command::Binding(if group == 0 {
            "left_volumes"
        } else {
            "right_volumes"
        })
    }

    pub(crate) fn new(
        group: usize,
        update_checks: bool,
        keys: &Keymap,
        users: &[crate::customize::Item],
        root: bool,
    ) -> Self {
        use Command::{Binding, Help, Panel, Refresh, User};
        let entries: &[(&str, Command)] = match group {
            0 | 4 => &[
                ("Full", Panel(crate::panels::View::Full)),
                ("Names only", Panel(crate::panels::View::Names)),
                ("Thumbnails", Panel(crate::panels::View::Thumbnails)),
                ("Quick view", Binding("preview")),
                ("Reread", Refresh),
                ("Sort by name", Binding("sort_name")),
                ("Sort by time", Binding("sort_time")),
                ("Sort by size", Binding("sort_size")),
                ("Show hidden", Binding("show_hidden")),
                ("Filter", Binding("filter")),
                ("Mark by mask", Binding("mark_mask")),
                ("Unmark by mask", Binding("unmark_mask")),
                ("Invert selection", Binding("invert_selection")),
                ("Restore selection", Binding("restore_selection")),
                ("Sort by extension", Binding("sort_extension")),
                ("Filesystem info", Binding("info_panel")),
                ("Directory tree", Binding("tree_panel")),
                ("Mounted volumes", Self::volume_command(group)),
            ],
            1 => &[
                ("View", Binding("view")),
                ("Edit", Binding("edit")),
                ("Open or create file", Binding("new_file")),
                ("Copy", Binding("copy")),
                ("Copy current item", Binding("copy_cursor")),
                ("Rename or move", Binding("move")),
                ("Rename in place", Binding("rename")),
                ("Make folder", Binding("mkdir")),
                ("Delete selection", Binding("delete")),
                ("Delete current item", Binding("delete_cursor")),
                ("Permanently delete", Binding("permanent_delete")),
                ("Create archive", Binding("create_zip")),
                ("Create links", Binding("create_links")),
                ("File attributes", Binding("attributes")),
                ("Apply command", Binding("apply_command")),
                ("Full-screen preview", Binding("gallery_fullscreen")),
                ("Compare two shots", Binding("gallery_compare")),
                ("Quit", Binding("quit")),
            ],
            2 => COMMANDS,
            3 => &[
                ("Language", Command::Language),
                ("Check for updates", Command::CheckUpdates),
                (
                    if update_checks {
                        "Disable automatic checks"
                    } else {
                        "Enable automatic checks"
                    },
                    Command::ToggleUpdates,
                ),
                ("Panel key bindings", Help),
                ("User menu", Binding("user_menu")),
            ],
            _ => &[],
        };
        let mut items: Vec<_> = entries
            .iter()
            .map(|(label, command)| {
                let key = match command {
                    Binding(id) => keys
                        .actions(Context::Panels)
                        .find(|b| b.id == *id)
                        .and_then(|b| b.keys.split(" / ").next())
                        .unwrap_or(""),
                    Help => "F1",
                    _ => "",
                };
                (tr(label).to_owned(), key.to_owned(), command.clone())
            })
            .collect();
        if group == USER {
            items.extend(
                users
                    .iter()
                    .enumerate()
                    .map(|(i, item)| (item.label(), item.key.clone(), User(i))),
            );
        }
        if group == USER && root {
            let shortcut = keys
                .actions(Context::Panels)
                .find(|b| b.id == "record_macro")
                .map(|b| b.keys.clone())
                .unwrap_or_default();
            items.push((tr("Record macro").into(), shortcut, Binding("record_macro")));
        }
        Self {
            group,
            row: 0,
            items,
        }
    }

    pub(crate) fn history<'a>(
        commands: impl Iterator<Item = &'a crate::history::Entry<String>>,
    ) -> Self {
        Self {
            group: HISTORY,
            row: 0,
            items: commands
                .enumerate()
                .map(|(i, text)| {
                    (
                        super::status_line(text.value()),
                        text.marker().into(),
                        Command::Recall(i),
                    )
                })
                .collect(),
        }
    }

    pub(crate) fn completions(start: usize, words: Vec<String>) -> Self {
        Self {
            group: COMPLETIONS,
            row: 0,
            items: words
                .into_iter()
                .map(|word| (word.clone(), String::new(), Command::Complete(start, word)))
                .collect(),
        }
    }

    pub(crate) fn add_macro(&mut self, name: String, shortcut: &str) {
        self.items.push((
            crate::i18n::format("Macro · {0}", &[&name]),
            shortcut.into(),
            Command::Macro(name),
        ));
    }

    pub(crate) fn editor_actions() -> Self {
        Self {
            group: ACTIONS,
            row: 0,
            items: crate::editor_plugins::actions::available()
                .map(|(action, label)| {
                    (
                        tr(label).to_owned(),
                        String::new(),
                        Command::EditorAction(action),
                    )
                })
                .collect(),
        }
    }

    pub(crate) fn working_sets(items: Vec<(String, String, Command)>) -> Self {
        Self {
            group: SETS,
            row: 0,
            items,
        }
    }

    pub(crate) fn is_modal_list(&self) -> bool {
        matches!(
            self.group,
            HISTORY
                | USER
                | RULES
                | SCREENS
                | DOCUMENTS
                | ASSOCIATIONS
                | COMPLETIONS
                | ACTIONS
                | SETS
        )
    }

    pub(crate) fn screens(rows: Vec<String>, active: usize) -> Self {
        Self {
            group: SCREENS,
            row: active,
            items: rows
                .into_iter()
                .enumerate()
                .map(|(i, s)| (s, String::new(), Command::Screen(i)))
                .collect(),
        }
    }

    pub(crate) fn associations(path: &std::path::Path, matches: Vec<(&str, &str)>) -> Self {
        Self {
            group: ASSOCIATIONS,
            row: 0,
            items: matches
                .into_iter()
                .map(|(label, command)| {
                    (
                        super::status_line(label),
                        String::new(),
                        Command::Association(path.to_owned(), command.to_owned()),
                    )
                })
                .collect(),
        }
    }

    pub(crate) fn document_history(
        rows: impl Iterator<Item = (String, crate::history::Entry<crate::screens::DocumentEntry>)>,
    ) -> Self {
        Self {
            group: DOCUMENTS,
            row: 0,
            items: rows
                .map(|(s, e)| (s, e.marker().into(), Command::Document(e)))
                .collect(),
        }
    }

    pub(crate) fn languages(active: Language) -> Self {
        Self {
            group: LANGUAGES,
            row: Language::ALL
                .iter()
                .position(|&lang| lang == active)
                .unwrap_or_default(),
            items: Language::ALL
                .iter()
                .map(|&lang| {
                    (
                        lang.name().to_owned(),
                        String::new(),
                        Command::SetLanguage(lang),
                    )
                })
                .collect(),
        }
    }

    pub(crate) fn volumes(
        side: usize,
        roots: Vec<std::path::PathBuf>,
        current: &std::path::Path,
    ) -> Self {
        let row = roots
            .iter()
            .enumerate()
            .filter(|(_, p)| current.starts_with(p))
            .max_by_key(|(_, p)| p.components().count())
            .map_or(0, |(i, _)| i);
        Self {
            group: if side == 0 {
                LEFT_VOLUMES
            } else {
                RIGHT_VOLUMES
            },
            row,
            items: roots
                .into_iter()
                .map(|p| {
                    (
                        crate::panels::display_path(&p),
                        String::new(),
                        Command::Volume(side, p),
                    )
                })
                .collect(),
        }
    }
    fn title(&self) -> &'static str {
        tr(match self.group {
            SETS => "Working sets",
            ACTIONS => "Editor actions",
            COMPLETIONS => "Command completions",
            SCREENS => "Open screens",
            DOCUMENTS => "Document history",
            ASSOCIATIONS | RULES => "File associations",
            USER => "User menu",
            LANGUAGES => "Language",
            LEFT_VOLUMES => "Left panel volumes",
            RIGHT_VOLUMES => "Right panel volumes",
            _ => "Command history",
        })
    }

    pub(crate) fn command(&self) -> Option<Command> {
        self.items.get(self.row).map(|i| i.2.clone())
    }
    pub(crate) fn select(&mut self, row: usize) {
        self.row = row.min(self.items.len().saturating_sub(1));
    }

    pub(crate) fn rules(rules: &[crate::associations::Association]) -> Self {
        Self {
            group: RULES,
            row: 0,
            items: rules
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    (
                        super::status_line(&format!("{}  {}", r.mask.source, r.description)),
                        String::new(),
                        Command::Rule(i),
                    )
                })
                .collect(),
        }
    }

    fn hint(&self) -> &'static str {
        match self.group {
            HISTORY | DOCUMENTS => tr("Ins Lock/unlock  Shift+Del Remove"),
            USER | RULES => tr("Ins Add  F4 Edit  Del Remove  Ctrl+↑↓ Move"),
            _ => "",
        }
    }

    pub(crate) fn is_history(&self) -> bool {
        matches!(self.group, HISTORY | DOCUMENTS)
    }

    pub(crate) fn last(&mut self) {
        self.row = self.items.len().saturating_sub(1);
    }

    pub(crate) fn jump(&mut self, ch: char) {
        let len = self.items.len();
        if let Some(i) = (1..=len)
            .map(|n| (self.row + n) % len)
            .find(|&i| initial_matches(&self.items[i].0, ch))
        {
            self.row = i;
        }
    }

    pub(crate) fn step(&mut self, forward: bool) {
        let n = self.items.len();
        if n > 0 {
            self.row = if forward {
                (self.row + 1) % n
            } else {
                (self.row + n - 1) % n
            };
        }
    }

    fn rect(&self, area: Rect) -> Rect {
        let preferred = self
            .items
            .iter()
            .map(|(name, key, _)| name.width() + key.width() + 6)
            .max()
            .unwrap_or(20)
            .max(if self.group >= USER {
                self.title().width().max(self.hint().width()) + 4
            } else {
                20
            });
        let width = area.width.min(u16::try_from(preferred).unwrap_or(u16::MAX));
        let height = area
            .height
            .saturating_sub(1)
            .min(u16::try_from(self.items.len().max(1) + 2).unwrap_or(u16::MAX));
        let x = group_cells(area)
            .nth(self.group)
            .map_or(area.x + (area.width - width) / 2, |r| {
                r.x.min(area.right() - width)
            });
        let y = if self.group >= USER {
            area.y + (area.height - height) / 2
        } else {
            area.y + area.height.min(1)
        };
        Rect::new(x, y, width, height)
    }

    fn first(&self, rect: Rect) -> usize {
        (self.row + 1).saturating_sub(usize::from(rect.height.saturating_sub(2)))
    }

    pub(crate) fn point(&mut self, area: Rect, x: u16, y: u16) -> bool {
        let rect = self.rect(area);
        if x <= rect.x
            || x >= rect.right().saturating_sub(1)
            || y <= rect.y
            || y >= rect.bottom().saturating_sub(1)
        {
            return false;
        }
        let index = self.first(rect) + usize::from(y - rect.y - 1);
        if index >= self.items.len() {
            return false;
        }
        self.row = index;
        true
    }

    pub(crate) fn draw(&self, frame: &mut Frame) {
        let rect = self.rect(frame.area());
        let mut block = Block::bordered()
            .border_type(BorderType::Double)
            .style(MENU);
        if self.group >= USER {
            block = block
                .title(format!(" {} ", self.title()))
                .title_alignment(Alignment::Center);
        }
        if !self.hint().is_empty() {
            block = block.title_bottom(self.hint());
        }
        let inner = block.inner(rect);
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        if self.items.is_empty() {
            frame.render_widget(
                Paragraph::new(format!(" {}", tr("(empty)"))).style(MENU),
                inner,
            );
            return;
        }
        for (y, (label, key, _)) in self
            .items
            .iter()
            .skip(self.first(rect))
            .take(inner.height.into())
            .enumerate()
        {
            let style = if self.row == self.first(rect) + y {
                FOCUS
            } else {
                MENU
            };
            let row = Rect::new(
                inner.x,
                inner.y + u16::try_from(y).expect("visible menu row"),
                inner.width,
                1,
            );
            let width = (u16::try_from(key.width())
                .unwrap_or(u16::MAX)
                .saturating_add(1))
            .min(row.width);
            frame.render_widget(Block::new().style(style), row);
            let label = if matches!(
                self.group,
                LEFT_VOLUMES | RIGHT_VOLUMES | SCREENS | DOCUMENTS | COMPLETIONS
            ) {
                crate::panels::tail(label, usize::from(row.width.saturating_sub(width + 1)))
            } else {
                std::borrow::Cow::Borrowed(label.as_str())
            };
            frame.render_widget(
                Paragraph::new(format!(" {label}")).style(style),
                Rect::new(row.x, row.y, row.width - width, 1),
            );
            frame.render_widget(
                Paragraph::new(key.as_str()).style(style),
                Rect::new(row.right() - width, row.y, width, 1),
            );
        }
    }
}

#[cfg(test)]
mod translation_tests {
    use super::*;

    #[test]
    fn group_cells_fit_all_translations_and_leave_room_for_the_clock() {
        for lang in Language::ALL {
            let labels = GROUPS.map(|label| lang.translate(label));
            for width in [26, 48, 60, 100] {
                let area = Rect::new(5, 3, width, 1);
                let rects: Vec<_> = menu_cells(area, labels).collect();
                assert!(rects.iter().all(|r| r.width > 0));
                assert!(rects.windows(2).all(|pair| pair[0].right() == pair[1].x));
                assert!(
                    rects.last().unwrap().right() <= area.right() - if width >= 48 { 5 } else { 0 }
                );
                if width == 100 {
                    for (rect, label) in rects.iter().zip(labels) {
                        assert_eq!(usize::from(rect.width), label.width() + 4);
                    }
                }
            }
            let menu = Menu::languages(lang);
            assert!(matches!(menu.command(), Some(Command::SetLanguage(l)) if l == lang));
        }
        assert!(initial_matches("Параметры", 'п'));
    }
}

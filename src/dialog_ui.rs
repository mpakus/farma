use crate::i18n;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const SILVER: Color = Color::Rgb(192, 192, 192);
const BLACK: Color = Color::Rgb(0, 0, 0);
const RED: Color = Color::Rgb(128, 0, 0);
pub(crate) const NORMAL: Style = Style::new().fg(BLACK).bg(SILVER);
pub(crate) const SELECTED: Style = crate::classic::SELECT;
const WARNING: Style = Style::new().fg(Color::Rgb(255, 255, 255)).bg(RED);
pub(crate) const LIST_CURSOR: Style = Style::new().fg(Color::Rgb(255, 255, 255)).bg(BLACK);

pub(crate) type Button = (&'static str, KeyCode);
pub(crate) const CANCEL: Button = ("Cancel", KeyCode::Esc);

#[derive(Clone, Copy)]
pub(crate) struct Controls {
    pub buttons: &'static [Button],
    pub field: bool,
    pub initial: usize,
}

#[derive(Default)]
pub(crate) struct State {
    focus: Option<usize>,
    cursor: Option<usize>,
    field_rect: Option<(Rect, usize)>,
    button_rects: Vec<Rect>,
}

impl State {
    pub(crate) fn focus(&self, controls: Controls) -> usize {
        self.focus.unwrap_or(controls.initial)
    }

    pub(crate) fn field_focused(&self) -> bool {
        self.focus.unwrap_or(0) == 0
    }

    pub(crate) fn key(&mut self, controls: Controls, key: KeyEvent) -> Option<KeyEvent> {
        let fields = usize::from(controls.field);
        let count = fields + controls.buttons.len();
        let at = self.focus(controls);
        let on_field = controls.field && at == 0;
        let backwards = match key.code {
            KeyCode::BackTab => true,
            KeyCode::Tab => key.modifiers.contains(KeyModifiers::SHIFT),
            KeyCode::Left if !on_field => true,
            KeyCode::Right if !on_field => false,
            KeyCode::Enter => {
                let choice = at.saturating_sub(fields);
                return Some(KeyEvent::from(controls.buttons[choice].1));
            }
            KeyCode::Char(' ') if !on_field => {
                return Some(KeyEvent::from(controls.buttons[at - fields].1));
            }
            _ => return Some(key),
        };
        self.focus = Some(if backwards {
            (at + count - 1) % count
        } else {
            (at + 1) % count
        });
        None
    }

    pub(crate) fn click(&mut self, point: Position, input: Option<&str>) -> bool {
        if let Some((area, start)) = self.field_rect
            && let Some(input) = input
            && area.contains(point)
        {
            let mut cells = usize::from(point.x - area.x);
            let mut at = start;
            for g in input[start..].graphemes(true) {
                if cells < g.width() {
                    break;
                }
                cells -= g.width();
                at += g.len();
            }
            self.cursor = Some(at);
            self.focus = Some(0);
        } else if let Some(index) = self.button_rects.iter().position(|r| r.contains(point)) {
            self.focus = Some(index + usize::from(input.is_some()));
            return true;
        }
        false
    }

    pub(crate) fn focus_field(&mut self) {
        self.focus = Some(0);
        self.cursor = None;
    }

    fn at(&self, value: &str) -> usize {
        self.cursor.unwrap_or(value.len()).min(value.len())
    }

    pub(crate) fn insert(&mut self, input: &mut String, text: &str, max: usize) {
        let mut at = self.at(input);
        for ch in text.chars().filter(|ch| !ch.is_control()) {
            if input.len() + ch.len_utf8() > max {
                break;
            }
            input.insert(at, ch);
            at += ch.len_utf8();
        }
        self.cursor = Some(at);
    }

    pub(crate) fn edit(&mut self, input: &mut String, key: KeyEvent, max: usize) {
        let at = self.at(input);
        match key.code {
            KeyCode::Left | KeyCode::Backspace => {
                let prev = input[..at]
                    .grapheme_indices(true)
                    .next_back()
                    .map_or(0, |(i, _)| i);
                if key.code == KeyCode::Backspace {
                    input.drain(prev..at);
                }
                self.cursor = Some(prev);
            }
            KeyCode::Right | KeyCode::Delete => {
                let next = at + input[at..].graphemes(true).next().map_or(0, str::len);
                if key.code == KeyCode::Delete {
                    input.drain(at..next);
                } else {
                    self.cursor = Some(next);
                }
            }
            KeyCode::Home => self.cursor = Some(0),
            KeyCode::End => self.cursor = None,
            KeyCode::Char(ch)
                if !key.modifiers.intersects(
                    KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER,
                ) =>
            {
                self.insert(input, ch.encode_utf8(&mut [0; 4]), max);
            }
            _ => {}
        }
    }

    pub(crate) fn draw_input(
        &mut self,
        frame: &mut Frame<'_>,
        input: &str,
        area: Rect,
        focused: bool,
    ) {
        if area.is_empty() {
            self.field_rect = None;
            return;
        }
        let at = self.at(input);
        let mut pos = input[..at].width();
        let mut start = 0;
        for (idx, grapheme) in input[..at].grapheme_indices(true) {
            if pos < usize::from(area.width) {
                break;
            }
            pos = pos.saturating_sub(grapheme.width());
            start = idx + grapheme.len();
        }
        // Neutralize control and directionality characters before sending editable paths to the terminal.
        let visible: String = input[start..].chars().map(|c| {
            if c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}') { '�' } else { c }
        }).collect();
        self.field_rect = Some((area, start));
        frame.render_widget(Paragraph::new(visible).style(SELECTED), area);
        if focused {
            frame.set_cursor_position((
                area.x + u16::try_from(pos).unwrap_or(0).min(area.width - 1),
                area.y,
            ));
        }
    }
}

// Far's DI_DOUBLEBOX sits three cells from each side of the dialog surface.
pub(crate) fn surface(
    frame: &mut Frame<'_>,
    title: &str,
    width: u16,
    height: u16,
    style: Style,
) -> Rect {
    let screen = frame.area();
    let width = screen.width.min(width);
    let height = screen.height.min(height);
    let area = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    );
    let shadow = Rect::new(
        area.x.saturating_add(2),
        area.y.saturating_add(1),
        width,
        height,
    )
    .intersection(screen);
    frame.render_widget(
        Block::default().style(Style::new().bg(Color::Black).fg(Color::DarkGray)),
        shadow,
    );
    frame.render_widget(Clear, area);
    frame.render_widget(Block::default().style(style), area);
    let horizontal = if width >= 24 { 3 } else { 0 };
    let vertical = u16::from(height >= 7);
    let border = Rect::new(
        area.x + horizontal,
        area.y + vertical,
        width.saturating_sub(2 * horizontal),
        height.saturating_sub(2 * vertical),
    );
    let block = Block::bordered()
        .border_type(BorderType::Double)
        .style(style)
        .title(Line::from(format!(" {title} ")).centered());
    let inner = block.inner(border);
    frame.render_widget(block, border);
    inner
}

pub(crate) fn draw(
    frame: &mut Frame<'_>,
    title: &str,
    body: &str,
    input: Option<&str>,
    warning: bool,
    controls: Controls,
    state: &mut State,
) {
    let width = frame.area().width.min(72);
    let inner_width = width.saturating_sub(if width >= 24 { 8 } else { 2 }).max(1);
    let wrap = usize::from(inner_width.saturating_sub(2).max(1));
    let rows: usize = body
        .lines()
        .map(|line| {
            let cells = line.width();
            cells.div_ceil(wrap).max(1) + usize::from(cells > wrap)
        })
        .sum();
    let body = Paragraph::new(body).wrap(Wrap { trim: false });
    let mut buttons = Vec::new();
    let (mut x, mut y): (u16, u16) = (0, 0);
    for (index, (label, _)) in controls.buttons.iter().enumerate() {
        let label = i18n::tr(label);
        let default = controls.initial.saturating_sub(usize::from(controls.field));
        let label = if index == default {
            format!("{{ {label} }}")
        } else {
            format!("[ {label} ]")
        };
        let w = u16::try_from(label.width())
            .unwrap_or(u16::MAX)
            .min(inner_width);
        if x != 0 && x + w > inner_width {
            y += 1;
            x = 0;
        }
        buttons.push((label, Rect::new(x, y, w, 1)));
        x += w + 1;
    }
    let button_rows = y + 1;
    let height = u16::try_from(rows)
        .unwrap_or(u16::MAX)
        .saturating_add(6 + u16::from(input.is_some()) + button_rows);
    state.field_rect = None;
    state.button_rects.clear();
    let normal = if warning { WARNING } else { NORMAL };
    let inner = surface(frame, title, width, height, normal);
    if inner.is_empty() {
        return;
    }
    let text_x = inner.x + u16::from(inner.width > 2);
    let text_w = inner.width.saturating_sub(2).max(1);
    let buttons_y = inner.bottom().saturating_sub(button_rows).max(inner.y);
    let divider_y = buttons_y.saturating_sub(1).max(inner.y);
    let body_height = divider_y.saturating_sub(inner.y + u16::from(input.is_some()));
    frame.render_widget(body, Rect::new(text_x, inner.y, text_w, body_height));
    let selected = state.focus(controls);
    if let Some(input) = input
        && divider_y > inner.y
    {
        state.draw_input(
            frame,
            input,
            Rect::new(text_x, divider_y - 1, text_w, 1),
            selected == 0,
        );
    }
    if divider_y != buttons_y {
        frame.render_widget(
            Paragraph::new("─".repeat(inner.width.into())),
            Rect::new(inner.x, divider_y, inner.width, 1),
        );
    }
    let active = if warning { NORMAL } else { SELECTED };
    for row in buttons.chunk_by(|(_, a), (_, b)| a.y == b.y) {
        let row_width = row.last().map_or(0, |(_, r)| r.right());
        let left = inner.x + inner.width.saturating_sub(row_width) / 2;
        for (label, rect) in row {
            let index = state.button_rects.len();
            let area =
                Rect::new(left + rect.x, buttons_y + rect.y, rect.width, 1).intersection(inner);
            state.button_rects.push(area);
            let style = if selected == index + usize::from(controls.field) {
                active
            } else {
                normal
            };
            frame.render_widget(Paragraph::new(label.as_str()).style(style), area);
        }
    }
}

fn trash_prompt(sources: &[crate::copy::RemovalTarget]) -> String {
    let selection = if sources.len() == 1 {
        crate::panels::display_path(&sources[0].path)
    } else {
        i18n::format("{0} selected items", &[&sources.len()])
    };
    let recovery = if cfg!(target_os = "macos") {
        i18n::tr("Recover items from Trash in Finder.")
    } else {
        i18n::tr("Recover items from Trash in your file manager.")
    };
    i18n::format("Move {0} to Trash?\n{1}", &[&selection, &recovery])
}

const UPLOAD_CHOICES: &[Button] = &[COPY_CHOICES[0], COPY_CHOICES[1], COPY_CHOICES[2], CANCEL];
const COPY_CHOICES: &[Button] = &[
    ("Overwrite", KeyCode::Char('o')),
    ("Skip", KeyCode::Char('s')),
    ("Rename", KeyCode::Char('r')),
    ("Append", KeyCode::Char('a')),
    ("M Remember", KeyCode::Char('m')),
    CANCEL,
];

fn conflict_body(target: &std::path::Path, regular: bool, remember: bool) -> String {
    let path = crate::display_path(target);
    if !regular {
        return i18n::format("Replace the existing destination?\n{0}", &[&path]);
    }
    let hint = if remember {
        i18n::tr("[x] All file conflicts in this job. R numbers copies.")
    } else {
        i18n::tr("[ ] This file only. R renames, A appends.")
    };
    format!("{path}\n{hint}")
}

const FILTER_KEYS: &[Button] = &[
    ("OK", KeyCode::Enter),
    ("F4 Edit filter", KeyCode::F(4)),
    ("F5 Named filter", KeyCode::F(5)),
    CANCEL,
];
const SAVE_FILTER: &[Button] = &[
    ("Save", KeyCode::Enter),
    ("Next field", KeyCode::F(6)),
    CANCEL,
];
const RECURSIVE_KEYS: &[Button] = &[("OK", KeyCode::Enter), ("F6 Scope", KeyCode::F(6)), CANCEL];

impl crate::Dialog {
    pub(crate) fn controls(&self) -> Controls {
        use crate::zip_write::Change;
        use crate::{Dialog, Operation};
        let (buttons, field, initial): (&'static [Button], _, _) = match self {
            Dialog::Upload(_) => (&[("Upload", KeyCode::Enter), CANCEL], false, 0),
            Dialog::UploadConflict { .. } => (UPLOAD_CHOICES, false, 1),
            Dialog::LocalCopy(copy) => return copy.controls(),
            Dialog::Filter(_) => (SAVE_FILTER, true, 0),
            Dialog::Mask { .. } => (FILTER_KEYS, true, 0),
            Dialog::Name {
                action: crate::NamedAction::Recursive(_),
                ..
            } => (RECURSIVE_KEYS, true, 0),
            Dialog::Attributes(_) => (
                &[
                    ("Apply", KeyCode::Enter),
                    ("Next field", KeyCode::F(6)),
                    CANCEL,
                ],
                true,
                0,
            ),
            Dialog::Name {
                action: crate::NamedAction::Link(_),
                ..
            } => (
                &[("OK", KeyCode::Enter), ("F6 Type", KeyCode::F(6)), CANCEL],
                true,
                0,
            ),
            Dialog::Update(_) => (
                &[
                    ("Update now", KeyCode::Enter),
                    ("Later", KeyCode::Esc),
                    ("Skip this version", KeyCode::F(12)),
                ],
                false,
                1,
            ),
            Dialog::Compare => (
                &[
                    ("Size and time", KeyCode::Enter),
                    ("Contents", KeyCode::Char('c')),
                    CANCEL,
                ],
                false,
                0,
            ),
            Dialog::Transfer {
                operation,
                sources,
                destination,
                ..
            } => {
                let buttons: &'static [Button] = match (operation, sources.len()) {
                    (Operation::Move, 1) => &[
                        ("Move", KeyCode::Enter),
                        ("Rename", KeyCode::Char('r')),
                        CANCEL,
                    ],
                    (Operation::Move, _) => &[("Move", KeyCode::Enter), CANCEL],
                    _ => &[("Copy", KeyCode::Enter), CANCEL],
                };
                let field = destination.to_str().is_some();
                (buttons, field, usize::from(field))
            }
            Dialog::Name {
                action: crate::NamedAction::CreateArchive { .. },
                ..
            } => (
                &[("OK", KeyCode::Enter), ("F6 Format", KeyCode::F(6)), CANCEL],
                true,
                0,
            ),
            Dialog::Name { .. } | Dialog::CommandParameter { .. } => {
                (&[("OK", KeyCode::Enter), CANCEL], true, 0)
            }
            Dialog::Trash(_) => (&[("Trash", KeyCode::Char('y')), CANCEL], false, 1),
            Dialog::Delete(_)
            | Dialog::Zip {
                change: Change::Delete { .. },
                ..
            } => (&[("Delete", KeyCode::Char('y')), CANCEL], false, 1),
            Dialog::Zip { .. } => (&[("Update", KeyCode::Enter), CANCEL], false, 0),
            Dialog::Collision { regular: true, .. } => (COPY_CHOICES, false, 1),
            Dialog::Collision { .. } => (
                &[
                    ("Overwrite", KeyCode::Char('o')),
                    ("Skip", KeyCode::Char('s')),
                    CANCEL,
                ],
                false,
                1,
            ),
        };
        Controls {
            buttons,
            field,
            initial,
        }
    }

    pub(crate) fn field(&self) -> Option<&str> {
        match self {
            Self::Filter(form) => Some(form.input()),
            Self::Attributes(form) => Some(form.input()),
            Self::LocalCopy(copy) => copy.field(),
            Self::Name { input, .. }
            | Self::Mask { input, .. }
            | Self::CommandParameter { input, .. } => Some(input),
            Self::Transfer {
                destination, draft, ..
            } => draft.as_deref().or_else(|| destination.to_str()),
            _ => None,
        }
    }

    pub(crate) fn edit(&mut self, state: &mut State, key: KeyEvent) {
        match self {
            Self::Filter(form) => {
                if key.code == KeyCode::Char('u') && key.modifiers == KeyModifiers::CONTROL {
                    form.input_mut().clear();
                    state.cursor = None;
                } else {
                    state.edit(form.input_mut(), key, 4096);
                }
            }
            Self::Attributes(form)
                if key.code == KeyCode::Char('u') && key.modifiers == KeyModifiers::CONTROL =>
            {
                form.input_mut().clear();
                state.cursor = None;
            }
            Self::Attributes(form) => state.edit(form.input_mut(), key, 64),
            Self::LocalCopy(copy) => copy.edit(state, key),
            Self::Mask { input, .. }
            | Self::CommandParameter { input, .. }
            | Self::Name {
                action:
                    crate::NamedAction::WorkingSet
                    | crate::NamedAction::Recursive(_)
                    | crate::NamedAction::ApplyCommand(_)
                    | crate::NamedAction::CopyName(_)
                    | crate::NamedAction::CopyCursor(_)
                    | crate::NamedAction::Link(_),
                input,
            } if key.code == KeyCode::Char('u') && key.modifiers == KeyModifiers::CONTROL => {
                input.clear();
                state.cursor = None;
            }
            Self::Mask { input, .. } | Self::CommandParameter { input, .. } => {
                state.edit(input, key, 4096);
            }
            Self::Name { input, .. } => state.edit(input, key, 1024),
            Self::Transfer {
                destination, draft, ..
            } => {
                if let Some(path) = destination.to_str() {
                    if key.code == KeyCode::Char('u') && key.modifiers == KeyModifiers::CONTROL {
                        *draft = Some(String::new());
                        state.focus_field();
                    } else {
                        state.edit(draft.get_or_insert_with(|| path.to_owned()), key, 4096);
                    }
                }
            }
            _ => {}
        }
    }

    pub(crate) fn paste(&mut self, state: &mut State, text: &str) {
        let controls = self.controls();
        if controls.field && state.focus(controls) == 0 {
            match self {
                Self::Filter(form) => state.insert(form.input_mut(), text, 4096),
                Self::Attributes(form) => state.insert(form.input_mut(), text, 64),
                Self::LocalCopy(copy) => copy.paste(state, text),
                Self::Mask { input, .. } | Self::CommandParameter { input, .. } => {
                    state.insert(input, text, 4096);
                }
                Self::Name { input, .. } => state.insert(input, text, 1024),
                Self::Transfer {
                    destination, draft, ..
                } => {
                    if let Some(path) = destination.to_str() {
                        state.insert(draft.get_or_insert_with(|| path.to_owned()), text, 4096);
                    }
                }
                _ => {}
            }
        }
    }

    pub(crate) fn draw(&self, frame: &mut Frame<'_>, state: &mut State) {
        use crate::zip_write::Change;
        use crate::{Dialog, Operation, display_path};
        let (title, body, field, warning) = match self {
            Dialog::Upload(plan)=>(i18n::tr("SFTP upload"),plan.prompt(),None,false),
            Dialog::UploadConflict{target,..}=>(i18n::tr("Destination exists"),conflict_body(target,false,false),None,true),
            Dialog::Filter(form) => (i18n::tr("Named filter"),form.body(),Some(form.input()),false),
            Dialog::Attributes(form) => (i18n::tr("File attributes"), form.body(), Some(form.input()), false),
            Dialog::LocalCopy(copy) => (i18n::tr("Copy selection"), copy.description(), copy.field(), false),
            Dialog::CommandParameter {title,input,..} => (i18n::tr("Command parameter"), title.clone(), Some(input.as_str()), false),
            Dialog::Update(offer) => (i18n::tr("Farma update"), offer.description(), None, false),
            Dialog::Compare => (
                i18n::tr("Compare folders"),
                i18n::tr("Size and time marks newer files and skips folders.\nContents compares file bytes.").into(),
                None,
                false,
            ),
            Dialog::Mask { action, input } => (
                i18n::tr(match action {
                    crate::MaskAction::Mark => "Mark by mask",
                    crate::MaskAction::Unmark => "Unmark by mask",
                    crate::MaskAction::Filter => "Filter",
                }),
                i18n::tr("File masks: *.rs,*.toml | test*").to_owned(),
                Some(input.as_str()),
                false,
            ),
            Dialog::Transfer {
                operation,
                sources,
                destination,
                ..
            } => {
                let (title, prompt) = if matches!(sources,crate::copy::TransferSources::Sftp(..)){
                    ("SFTP","Download {0} file(s) to")
                }else if matches!(operation, Operation::Move) {
                    ("Move selection", "Move {0} item(s) to")
                } else {
                    ("Copy selection", "Copy {0} item(s) to")
                };
                let mut message = i18n::format(prompt, &[&sources.len()]);
                let field = self.field();
                if field.is_none() {
                    message = format!("{message}\n{}", display_path(destination));
                }
                (
                    i18n::tr(title),
                    message,
                    field,
                    false,
                )
            }
            Dialog::Name { action, input } => (
                action.title(),
                action.body(),
                Some(input.as_str()),
                false,
            ),
            Dialog::Trash(sources) => (i18n::tr("Move to Trash"), trash_prompt(sources), None, false),
            Dialog::Delete(sources) => (
                i18n::tr("Permanently delete"),
                i18n::format("Delete {0} item(s), including directory contents?\n{1}", &[&sources.len(), &display_path(&sources[0].path)]),
                None,
                true,
            ),
            Dialog::Zip { archive, change } => match change {
                Change::Add {
                    sources, directory, ..
                } => (
                    i18n::tr("Update ZIP"),
                    i18n::format("Add {0} item(s) to {1}!/{2}?\nMatching files will be replaced.", &[&sources.len(), &display_path(archive.path()), &display_path(directory)]),
                    None,
                    false,
                ),
                Change::Delete { members, .. } => (
                    i18n::tr("Delete from ZIP"),
                    i18n::format("Permanently remove {0} item(s) from {1}?", &[&members.len(), &display_path(archive.path())]),
                    None,
                    true,
                ),
                Change::Create { .. } => return,
            },
            Dialog::Collision { regular, target, remember, .. } => (
                i18n::tr("Destination exists"),
                conflict_body(target, *regular, *remember),
                None,
                true,
            ),
        };
        draw(frame, title, &body, field, warning, self.controls(), state);
    }
}

impl crate::NamedAction {
    fn body(&self) -> String {
        use crate::{NamedAction, display_path};
        match self {
            NamedAction::Recursive(selected) => format!(
                "{}\n{}",
                i18n::tr(if *selected {
                    "Marked entries"
                } else {
                    "Both trees"
                }),
                i18n::tr("Max depth · 0 root only · blank unlimited")
            ),
            NamedAction::CreateArchive { format, .. } => {
                i18n::format("New name · {0}", &[&format.label()])
            }
            NamedAction::Macro(steps) => {
                let labels = steps
                    .iter()
                    .map(|id| crate::settings::panel_action_label(id))
                    .collect::<Vec<_>>();
                i18n::format("New name · {0}", &[&labels.join(" → ")])
            }
            NamedAction::ApplyCommand(paths) => i18n::format(
                "Run once per entry ({0}). Use !.! for the name.",
                &[&paths.len()],
            ),
            NamedAction::Link(plan) => plan.body(),
            NamedAction::Rename(source) => i18n::format(
                "New name · {0}",
                &[&crate::panels::display_name(
                    source.path.file_name().unwrap_or_default(),
                )],
            ),
            NamedAction::CopyCursor(source) => {
                i18n::format("Copy {0} to", &[&display_path(source)])
            }
            NamedAction::Shortcut(_) => i18n::tr("Enter an absolute folder path").to_owned(),
            _ => i18n::tr("New name").to_owned(),
        }
    }
    fn title(&self) -> &'static str {
        use crate::NamedAction;
        match self {
            NamedAction::Recursive(_) => i18n::tr("Recursive comparison"),
            NamedAction::ApplyCommand(_) => i18n::tr("Apply command"),
            NamedAction::CopyName(_) => i18n::tr("Rename"),
            NamedAction::WorkingSet => i18n::tr("Save working set"),
            NamedAction::Macro(_) => i18n::tr("Save macro"),
            NamedAction::Link(_) => i18n::tr("Create links"),
            NamedAction::EditFile(_) => i18n::tr("Open or create file"),
            NamedAction::CopyCursor(_) => i18n::tr("Copy current item"),
            NamedAction::Rename(_) => i18n::tr("Rename in place"),
            NamedAction::Shortcut(_) => i18n::tr("Edit folder shortcut"),
            NamedAction::Directory(_) => i18n::tr("Create directory"),
            NamedAction::CreateArchive { .. } => i18n::tr("Create archive"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_dialogs_have_translations_for_every_button() {
        for dialog in [
            crate::Dialog::Compare,
            crate::Dialog::Trash(Vec::new()),
            crate::Dialog::Delete(Vec::new()),
        ] {
            for (label, _) in dialog.controls().buttons {
                assert!(i18n::has_message(label), "missing dialog action {label}");
            }
        }
    }

    #[test]
    fn enter_activates_the_focused_button() {
        let controls = Controls {
            buttons: &[("Delete", KeyCode::Char('y')), CANCEL],
            field: false,
            initial: 1,
        };
        let mut state = State::default();
        assert_eq!(
            state.key(controls, KeyCode::Enter.into()).unwrap().code,
            KeyCode::Esc
        );
        assert!(state.key(controls, KeyCode::Left.into()).is_none());
        assert_eq!(
            state.key(controls, KeyCode::Enter.into()).unwrap().code,
            KeyCode::Char('y')
        );
    }

    #[test]
    fn warning_exposes_both_buttons_on_narrow_terminals() {
        use ratatui::{Terminal, backend::TestBackend};
        let controls = Controls {
            buttons: &[("Delete", KeyCode::Char('y')), CANCEL],
            field: false,
            initial: 1,
        };
        for width in [21, 28, 80] {
            let mut terminal = Terminal::new(TestBackend::new(width, 25)).unwrap();
            let mut state = State::default();
            terminal
                .draw(|frame| {
                    draw(
                        frame,
                        "Delete",
                        "Remove folder?",
                        None,
                        true,
                        controls,
                        &mut state,
                    );
                })
                .unwrap();
            let rect = state.button_rects[0];
            let point = (rect.x, rect.y).into();
            assert_eq!(terminal.backend().buffer()[point].symbol(), "[");
            assert!(state.click(point, None));
            assert_eq!(
                state.key(controls, KeyCode::Enter.into()).unwrap().code,
                KeyCode::Char('y')
            );
        }
    }

    #[test]
    fn fields_edit_whole_graphemes_at_the_caret() {
        let mut state = State::default();
        let mut value = String::from("a🤾🏽b");
        state.edit(&mut value, KeyCode::Left.into(), 40);
        state.edit(&mut value, KeyCode::Backspace.into(), 40);
        state.insert(&mut value, "界\n", 40);
        assert_eq!(value, "a界b");
    }
}

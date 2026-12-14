mod actions;
mod advanced;
use crate::i18n;
use advanced::{LineEnding, Query};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::io;
use std::ops::Range;
use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ropey::Rope;
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete, UnicodeSegmentation};
use unicode_width::UnicodeWidthStr;

use crate::classic::{KeyBar, PANEL, SELECT};
use crate::dialog_ui::{self, Button, CANCEL, Controls};
use crate::document::{Document, MAX_TEXT_BYTES, Overwrite};
use crate::editor_plugins::{Completion, EditorPlugins};
use crate::encoding::{Encoding, Picker};
use crate::panels::display_path;
use crate::syntax::Highlight;

mod columns;
pub(crate) use columns::clear_block_clipboard;

const HISTORY_BYTES: usize = 8 * 1024 * 1024;
const HISTORY_EDITS: usize = 512;
const PLUGIN_BYTES: usize = 2 * 1024 * 1024;
const COMPLETIONS: usize = 12;
const INPUT_BYTES: usize = 4096;

struct Edit {
    start: usize,
    removed: String,
    inserted: String,
    before: u64,
    after: u64,
    block_cursors: Option<(usize, usize)>,
    removed_bookmarks: Vec<(usize, usize)>,
}

impl Edit {
    fn bytes(&self) -> usize {
        self.removed.len() + self.inserted.len()
    }
}

enum Prompt {
    Search { replace: bool, regex: bool },
    Replace(Query),
    GoTo,
    Bookmark(bool),
    SaveAs,
    Overwrite(Overwrite),
    Unsaved,
}

impl Prompt {
    fn controls(&self) -> Controls {
        let (buttons, field, initial): (&'static [Button], _, _) = match self {
            Self::Search { .. } => (
                &[("Find", KeyCode::Enter), ("Regex", KeyCode::F(6)), CANCEL],
                true,
                0,
            ),
            Self::Bookmark(true) => (&[("Set bookmark", KeyCode::Enter), CANCEL], true, 0),
            Self::Bookmark(false) | Self::GoTo => (&[("Go to", KeyCode::Enter), CANCEL], true, 0),
            Self::Replace(_) => (
                &[
                    ("Replace", KeyCode::Enter),
                    ("Replace all", KeyCode::F(6)),
                    CANCEL,
                ],
                true,
                0,
            ),
            Self::SaveAs => (
                &[
                    ("Save", KeyCode::Enter),
                    ("Encoding", KeyCode::F(8)),
                    ("Line endings", KeyCode::F(6)),
                    CANCEL,
                ],
                true,
                0,
            ),
            Self::Unsaved => (
                &[
                    ("Save", KeyCode::Char('y')),
                    ("Discard", KeyCode::Char('n')),
                    CANCEL,
                ],
                false,
                0,
            ),
            Self::Overwrite(_) => (
                &[
                    ("Overwrite", KeyCode::Char('o')),
                    ("Save As", KeyCode::Char('a')),
                    ("Reload", KeyCode::Char('r')),
                    CANCEL,
                ],
                false,
                3,
            ),
        };
        Controls {
            buttons,
            field,
            initial,
        }
    }
}

pub(crate) struct Editor {
    document: Document,
    buffer: Rope,
    cursor: usize,
    bookmarks: [Option<usize>; 10],
    anchor: Option<usize>,
    block: Option<columns::Block>,
    top: usize,
    left: usize,
    rows: usize,
    column: Option<usize>,
    undo: VecDeque<Edit>,
    redo: Vec<Edit>,
    history_bytes: usize,
    typing: bool,
    revision: u64,
    state: u64,
    saved: u64,
    action: Option<actions::Pending>,
    prompt: Option<Prompt>,
    picker: Option<Picker>,
    save_encoding: Encoding,
    prompt_state: dialog_ui::State,
    input: String,
    search: Option<Query>,
    save_ending: LineEnding,
    status: String,
    plugins: EditorPlugins,
    plugin_text: Option<String>,
    completion_request: Option<(u64, usize)>,
    completions: Vec<Completion>,
    choice: usize,
    completion_area: Rect,
}

impl Editor {
    pub(crate) fn open(path: PathBuf) -> io::Result<Self> {
        Self::open_as(path, None)
    }

    pub(crate) fn open_as(path: PathBuf, selected: Option<Encoding>) -> io::Result<Self> {
        Ok(Self::from_document(Document::open_as(path, selected)?))
    }

    pub(crate) fn new_file(path: PathBuf) -> io::Result<Self> {
        Ok(Self::from_document(Document::new_file(path)?))
    }

    fn from_document(mut document: Document) -> Self {
        let buffer = Rope::from_str(&document.take_text());
        let plugins = EditorPlugins::new(document.path(), &buffer);
        Self {
            save_encoding: document.encoding,
            picker: None,
            document,
            buffer,
            cursor: 0,
            bookmarks: [None; 10],
            anchor: None,
            block: None,
            top: 0,
            left: 0,
            rows: 1,
            column: None,
            undo: VecDeque::new(),
            redo: Vec::new(),
            history_bytes: 0,
            typing: false,
            revision: 0,
            state: 0,
            saved: 0,
            action: None,
            prompt: None,
            prompt_state: dialog_ui::State::default(),
            input: String::new(),
            search: None,
            save_ending: LineEnding::Preserve,
            status: String::new(),
            plugins,
            plugin_text: None,
            completion_request: None,
            completions: Vec::new(),
            choice: 0,
            completion_area: Rect::default(),
        }
    }

    pub(crate) fn can_resume(&self, encoding: Option<Encoding>) -> bool {
        self.dirty() || !self.on_disk() || self.document.matches_source(encoding)
    }

    pub(crate) fn take_replaced_id(&mut self) -> Option<(u64, u64)> {
        self.document.take_replaced_id()
    }

    pub(crate) fn disk_id(&self) -> Option<(u64, u64)> {
        self.document.disk_id()
    }

    pub(crate) fn on_disk(&self) -> bool {
        !self.document.is_new()
    }

    pub(crate) fn seek_source_byte(&mut self, offset: u64) {
        let encoding = self.document.encoding;
        let mut remaining = offset.saturating_sub(encoding.bom().len() as u64);
        let mut byte = 0;
        for ch in self.buffer.chars() {
            let width = match encoding {
                Encoding::Utf8 | Encoding::Utf8Bom => ch.len_utf8(),
                Encoding::Windows1251 | Encoding::Cp866 | Encoding::Windows1252 => 1,
                _ => ch.len_utf16() * 2,
            } as u64;
            if remaining < width {
                break;
            }
            remaining -= width;
            byte += ch.len_utf8();
        }
        if byte > 0 && byte < self.buffer.len_bytes() {
            let previous = grapheme_boundary(&self.buffer, byte, false);
            if grapheme_boundary(&self.buffer, previous, true) > byte {
                byte = previous;
            }
        }
        self.move_to(byte, None);
    }

    pub(crate) fn path(&self) -> &std::path::Path {
        self.document.path()
    }

    pub(crate) fn dirty(&self) -> bool {
        self.state != self.saved
    }

    fn range(&self) -> Range<usize> {
        let anchor = self.anchor.unwrap_or(self.cursor);
        anchor.min(self.cursor)..anchor.max(self.cursor)
    }

    pub(crate) fn request_close(&mut self) -> bool {
        self.typing = false;
        self.cancel_completion();
        if self.dirty() {
            self.ask(Prompt::Unsaved);
            false
        } else {
            true
        }
    }

    pub(crate) fn has_prompt(&self) -> bool {
        self.action.is_some()
            || self.picker.is_some()
            || self.prompt.is_some()
            || !self.completions.is_empty()
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release {
            return true;
        }
        if self.action.is_some() {
            if key.code == KeyCode::Esc {
                self.action = None;
                self.status = i18n::tr("operation cancelled").into();
            }
            return true;
        }
        if let Some(mut picker) = self.picker.take() {
            match key.code {
                KeyCode::Esc => {}
                KeyCode::Enter if matches!(self.prompt, Some(Prompt::SaveAs)) => {
                    self.save_encoding = picker.selected();
                }
                KeyCode::Enter => {
                    match Self::open_as(self.document.path().to_owned(), Some(picker.selected())) {
                        Ok(editor) => *self = editor,
                        Err(error) => {
                            self.status = i18n::format("Reload failed: {0}", &[&error]);
                        }
                    }
                }
                code => {
                    picker.navigate(code);
                    self.picker = Some(picker);
                }
            }
            return true;
        }
        if self.prompt.is_some() {
            return self.prompt_key(key);
        }
        if self.completion_key(key.code) {
            return true;
        }
        if self.block_key(key) {
            return true;
        }
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        if let KeyCode::Char(ch) = key.code
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
            && !ch.is_control()
        {
            let mut encoded = [0; 4];
            self.edit(self.range(), ch.encode_utf8(&mut encoded), true);
            return true;
        }
        self.typing = false;
        match key.code {
            KeyCode::Char('b' | 'j') if key.modifiers == KeyModifiers::ALT => {
                self.ask(Prompt::Bookmark(key.code == KeyCode::Char('b')));
            }
            KeyCode::Char(c @ '0'..='9')
                if control && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.bookmark(usize::from(c as u8 - b'0'), shift);
            }
            KeyCode::F(2) if shift => self.ask(Prompt::SaveAs),
            KeyCode::F(2) => {
                self.save();
            }
            KeyCode::F(8) if key.modifiers.contains(KeyModifiers::ALT) => self.ask(Prompt::GoTo),
            KeyCode::Char('g' | 'G') if control => self.ask(Prompt::GoTo),
            KeyCode::F(8) if shift => {
                if self.dirty() {
                    self.status =
                        i18n::tr("Save changes before reopening with another encoding").into();
                } else {
                    self.picker = Some(Picker::new(self.document.encoding));
                }
            }
            KeyCode::F(7) => self.ask_search(false),
            KeyCode::F(3) => self.find_next(true),
            KeyCode::Esc => return !self.request_close(),
            KeyCode::Enter => self.edit(self.range(), self.document.newline(), false),
            KeyCode::Tab if !control => self.edit(self.range(), "\t", false),
            KeyCode::Backspace | KeyCode::Delete => self.remove(key.code),
            KeyCode::Char('z' | 'Z') if control && !shift => self.undo(),
            KeyCode::Char('y' | 'Y' | 'z' | 'Z') if control => self.redo(),
            KeyCode::Char('f' | 'F') if control => self.ask_search(false),
            KeyCode::Char('r' | 'R' | 'h' | 'H') if control => {
                self.ask_search(true);
            }
            KeyCode::Char('s' | 'S') if control && shift => self.ask(Prompt::SaveAs),
            KeyCode::Char('s' | 'S') if control => {
                self.save();
            }
            KeyCode::Char('n' | 'N' | ' ') if control => self.complete(),
            KeyCode::Char('a' | 'A') if control => self.move_to(self.buffer.len_bytes(), Some(0)),
            code => self.navigate(code, control, shift),
        }
        true
    }

    fn bookmark(&mut self, slot: usize, set: bool) {
        if set {
            // Undo may restore a deleted location, but never an explicitly reassigned slot.
            for edit in self.undo.iter_mut().chain(&mut self.redo) {
                edit.removed_bookmarks.retain(|&(id, _)| id != slot);
            }
            self.bookmarks[slot] = Some(self.cursor);
            self.status = i18n::format(
                "Bookmark {0} set on line {1}",
                &[&slot, &(self.buffer.byte_to_line(self.cursor) + 1)],
            );
        } else if let Some(pos) = self.bookmarks[slot] {
            let prev = grapheme_boundary(&self.buffer, pos, false);
            let at = if grapheme_boundary(&self.buffer, prev, true) > pos {
                prev
            } else {
                pos
            };
            self.move_to(at, None);
            self.status.clear();
        } else {
            self.status = i18n::format("Bookmark {0} is empty", &[&slot]);
        }
    }

    pub(crate) fn paste(&mut self, text: &str) {
        if self.action.is_some() || self.picker.is_some() {
            return;
        }
        self.typing = false;
        if self.prompt.as_ref().is_some_and(prompt_takes_text) {
            if self.prompt_state.field_focused() {
                self.prompt_state.insert(&mut self.input, text, INPUT_BYTES);
            }
        } else if self.prompt.is_none() {
            if let Some(block) = self.block {
                self.replace_block(block, text);
            } else {
                self.edit(self.range(), text, false);
            }
        }
    }

    fn remove(&mut self, key: KeyCode) {
        let mut range = self.range();
        if range.is_empty() {
            let forward = key == KeyCode::Delete;
            let next = grapheme_boundary(&self.buffer, self.cursor, forward);
            range = next.min(self.cursor)..next.max(self.cursor);
        }
        self.edit(range, "", false);
    }

    fn navigate(&mut self, code: KeyCode, control: bool, shift: bool) {
        let line = self.buffer.byte_to_line(self.cursor);
        let anchor = shift.then_some(self.anchor.unwrap_or(self.cursor));
        let next = match code {
            KeyCode::Left | KeyCode::Right => {
                let forward = code == KeyCode::Right;
                let selection = self.range();
                if !shift && !selection.is_empty() {
                    if forward {
                        selection.end
                    } else {
                        selection.start
                    }
                } else {
                    grapheme_boundary(&self.buffer, self.cursor, forward)
                }
            }
            KeyCode::Home => {
                if control {
                    0
                } else {
                    self.buffer.line_to_byte(line)
                }
            }
            KeyCode::End => {
                if control {
                    self.buffer.len_bytes()
                } else {
                    line_end(&self.buffer, line)
                }
            }
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                let last = self.buffer.len_lines() - 1;
                let to = match code {
                    KeyCode::Up => line.saturating_sub(1),
                    KeyCode::Down => (line + 1).min(last),
                    KeyCode::PageUp => line.saturating_sub(self.rows),
                    _ => (line + self.rows).min(last),
                };
                let current_char = self.buffer.byte_to_char(self.cursor);
                let column = self
                    .column
                    .unwrap_or(current_char - self.buffer.line_to_char(line));
                let at = self.buffer.char_to_byte(
                    (self.buffer.line_to_char(to) + column)
                        .min(self.buffer.byte_to_char(line_end(&self.buffer, to))),
                );
                let previous = grapheme_boundary(&self.buffer, at, false);
                let cursor = if grapheme_boundary(&self.buffer, previous, true) > at {
                    previous
                } else {
                    at
                };
                self.move_to(cursor, anchor);
                self.column = Some(column);
                return;
            }
            _ => return,
        };
        self.move_to(next, anchor);
    }

    fn move_to(&mut self, cursor: usize, anchor: Option<usize>) {
        self.cancel_completion();
        self.block = None;
        self.cursor = cursor;
        self.anchor = anchor;
        self.column = None;
    }

    fn edit(&mut self, range: Range<usize>, insert: &str, typed: bool) {
        if !insert.chars().all(editable_char) {
            self.status = i18n::tr("The edit contains unsupported control characters.").into();
            return;
        }
        if self.buffer.len_bytes() - range.len() + insert.len() > MAX_TEXT_BYTES {
            self.status = i18n::tr("Editor size limit reached.").into();
            return;
        }
        if range.is_empty() && insert.is_empty() {
            return;
        }
        let removed = self.buffer.byte_slice(range.clone()).to_string();
        if removed == insert {
            self.move_to(range.end, None);
            return;
        }
        self.history_bytes -= self.redo.iter().map(Edit::bytes).sum::<usize>();
        self.redo.clear();
        let start = range.start;
        let removed_bookmarks = self
            .bookmarks
            .iter()
            .enumerate()
            .filter_map(|(slot, &pos)| pos.filter(|at| range.contains(at)).map(|at| (slot, at)))
            .collect();
        self.apply(range, insert);
        let before = self.state;
        self.state = self.revision;
        if typed
            && self.typing
            && removed.is_empty()
            && let Some(previous) = self.undo.back_mut()
            && previous.start + previous.inserted.len() == start
        {
            previous.inserted.push_str(insert);
            previous.after = self.state;
            self.history_bytes += insert.len();
        } else {
            let edit = Edit {
                start,
                removed,
                inserted: insert.into(),
                before,
                after: self.state,
                block_cursors: None,
                removed_bookmarks,
            };
            self.history_bytes += edit.bytes();
            self.undo.push_back(edit);
        }
        while (self.history_bytes > HISTORY_BYTES && self.undo.len() > 1)
            || self.undo.len() > HISTORY_EDITS
        {
            if let Some(edit) = self.undo.pop_front() {
                self.history_bytes -= edit.bytes();
            }
        }
        self.typing = typed;
    }

    fn apply(&mut self, range: Range<usize>, insert: &str) {
        let row = self.buffer.byte_to_line(range.start);
        let start = self.buffer.byte_to_char(range.start);
        let end = self.buffer.byte_to_char(range.end);
        for pos in self.bookmarks.iter_mut().flatten() {
            if *pos >= range.end {
                *pos = *pos - range.len() + insert.len();
            } else if *pos >= range.start {
                *pos = range.start;
            }
        }
        self.buffer.remove(start..end);
        self.buffer.insert(start, insert);
        self.move_to(range.start + insert.len(), None);
        self.revision += 1;
        self.plugins.changed(&self.buffer, row);
        self.plugin_text = None;
        self.status.clear();
    }

    fn undo(&mut self) {
        if let Some(edit) = self.undo.pop_back() {
            self.apply(edit.start..edit.start + edit.inserted.len(), &edit.removed);
            for &(slot, pos) in &edit.removed_bookmarks {
                self.bookmarks[slot] = Some(pos);
            }
            if let Some((before, _)) = edit.block_cursors {
                self.move_to(before, None);
            }
            self.state = edit.before;
            self.redo.push(edit);
            self.status = i18n::tr("Undone").into();
        } else {
            self.status = i18n::tr("Nothing to undo").into();
        }
    }

    fn redo(&mut self) {
        if let Some(edit) = self.redo.pop() {
            self.apply(edit.start..edit.start + edit.removed.len(), &edit.inserted);
            if let Some((_, after)) = edit.block_cursors {
                self.move_to(after, None);
            }
            self.state = edit.after;
            self.undo.push_back(edit);
            self.status = i18n::tr("Redone").into();
        } else {
            self.status = i18n::tr("Nothing to redo").into();
        }
    }

    fn ask(&mut self, prompt: Prompt) {
        if matches!(prompt, Prompt::SaveAs) {
            self.save_encoding = self.document.encoding;
            self.save_ending = LineEnding::Preserve;
        }
        self.cancel_completion();
        self.input.clear();
        self.prompt_state = dialog_ui::State::default();
        self.prompt = Some(prompt);
    }

    fn prompt_key(&mut self, key: KeyEvent) -> bool {
        let Some(prompt) = self.prompt.take() else {
            return true;
        };
        let Some(key) = self.prompt_state.key(prompt.controls(), key) else {
            self.prompt = Some(prompt);
            return true;
        };
        if key.code == KeyCode::Esc {
            self.input.clear();
            return true;
        }
        match prompt {
            Prompt::Unsaved => match key.code {
                KeyCode::Char('n' | 'N') => return false,
                KeyCode::Char('y' | 'Y') | KeyCode::F(2) => return !self.save(),
                _ => self.prompt = Some(Prompt::Unsaved),
            },
            Prompt::SaveAs if key.code == KeyCode::F(8) => {
                self.picker = Some(Picker::new(self.save_encoding));
                self.prompt = Some(Prompt::SaveAs);
            }
            Prompt::SaveAs if key.code == KeyCode::F(6) => {
                self.save_ending = self.save_ending.next();
                self.prompt = Some(Prompt::SaveAs);
            }
            Prompt::Search { replace, regex } if key.code == KeyCode::F(6) => {
                self.prompt = Some(Prompt::Search {
                    replace,
                    regex: !regex,
                });
            }
            Prompt::Replace(query) if key.code == KeyCode::F(6) => {
                let replacement = std::mem::take(&mut self.input);
                self.replace_matches(query, &replacement, true);
            }
            Prompt::Overwrite(approval) => self.overwrite_key(approval, key.code),
            prompt if key.code == KeyCode::Enter => self.submit(prompt),
            prompt => {
                if self.prompt_state.field_focused() {
                    self.prompt_state.edit(&mut self.input, key, INPUT_BYTES);
                }
                self.prompt = Some(prompt);
            }
        }
        true
    }

    fn submit(&mut self, prompt: Prompt) {
        let value = std::mem::take(&mut self.input);
        match prompt {
            Prompt::Search { .. } if value.is_empty() => {
                self.status = i18n::tr("Enter text to find.").into();
            }
            Prompt::Search { replace, regex } => match Query::new(&value, regex) {
                Ok(query) if replace => self.ask(Prompt::Replace(query)),
                Ok(query) => {
                    self.search = Some(query);
                    self.find_next(false);
                }
                Err(error) => {
                    self.status = i18n::format("Invalid regular expression: {0}", &[&error]);
                }
            },
            Prompt::Replace(query) => self.replace_matches(query, &value, false),
            Prompt::Bookmark(set) => {
                if let [digit @ b'0'..=b'9'] = value.as_bytes() {
                    self.bookmark(usize::from(digit - b'0'), set);
                } else {
                    self.status = i18n::tr("Bookmark number (0–9)").into();
                }
            }
            Prompt::GoTo => self.go_to_line(&value),
            Prompt::SaveAs => self.save_as(PathBuf::from(value)),
            Prompt::Overwrite(_) | Prompt::Unsaved => {}
        }
    }

    fn save(&mut self) -> bool {
        self.typing = false;
        if !self.dirty() && !self.document.is_new() {
            self.saved();
            return true;
        }
        let text = self.buffer.to_string();
        match self.document.save(&text) {
            Ok(()) => {
                self.saved();
                true
            }
            Err(error) => {
                self.status = i18n::format("Save failed: {0}", &[&error]);
                if error.kind() == io::ErrorKind::AlreadyExists
                    && let Ok(approval) = self.document.prepare_overwrite()
                {
                    self.ask(Prompt::Overwrite(approval));
                }
                false
            }
        }
    }

    fn saved(&mut self) {
        self.saved = self.state;
        self.status = i18n::tr("Saved").into();
    }

    fn overwrite_key(&mut self, approval: Overwrite, key: KeyCode) {
        match key {
            KeyCode::Char('o' | 'O') => {
                let text = self.buffer.to_string();
                match self.document.overwrite(approval, &text) {
                    Ok(()) => self.saved(),
                    Err(error) => self.status = i18n::format("Save failed: {0}", &[&error]),
                }
            }
            KeyCode::Char('a' | 'A') => self.ask(Prompt::SaveAs),
            KeyCode::Char('r' | 'R') => {
                let path = self.document.path().to_owned();
                // A replacement from another program can have a new Unicode signature.
                match Self::open(path) {
                    Ok(editor) => *self = editor,
                    Err(error) => self.status = i18n::format("Reload failed: {0}", &[&error]),
                }
            }
            _ => self.prompt = Some(Prompt::Overwrite(approval)),
        }
    }

    fn ensure_plugin_text(&mut self) -> bool {
        if self.buffer.len_bytes() > PLUGIN_BYTES {
            return false;
        }
        self.plugin_text
            .get_or_insert_with(|| self.buffer.to_string());
        true
    }

    fn complete(&mut self) {
        self.cancel_completion();
        if !self.ensure_plugin_text() {
            self.status = i18n::tr("Completion is available in documents up to 2 MiB.").into();
            return;
        }
        if let Some(text) = &self.plugin_text {
            let items = self.plugins.complete(text, self.cursor, self.revision);
            self.completion_request = Some((self.revision, self.cursor));
            self.set_completions(items);
        }
        self.status = if self.plugins.has_completion_pending() {
            i18n::tr("Waiting for completion…").into()
        } else if self.completions.is_empty() {
            i18n::tr("No completions").into()
        } else {
            String::new()
        };
    }

    pub(crate) fn has_pending(&self) -> bool {
        self.action.is_some() || self.plugins.has_pending()
    }

    pub(crate) fn poll(&mut self) {
        self.poll_action();
        if let Some(reply) = self.plugins.poll()
            && self.completion_request == Some((reply.revision, reply.offset))
            && (self.revision, self.cursor) == (reply.revision, reply.offset)
        {
            if !reply.items.is_empty() {
                self.set_completions(reply.items);
            }
            if self.completions.is_empty() {
                self.status = i18n::tr("No completions").into();
            } else {
                self.status.clear();
            }
        }
    }

    fn set_completions(&mut self, items: Vec<Completion>) {
        self.completions = items
            .into_iter()
            .filter(|item| self.valid_edit(&item.range, &item.insert))
            .take(COMPLETIONS)
            .collect();
        self.choice = 0;
    }

    fn valid_edit(&self, range: &Range<usize>, insert: &str) -> bool {
        range.start <= self.cursor
            && self.cursor <= range.end
            && range.end <= self.buffer.len_bytes()
            && [range.start, range.end]
                .into_iter()
                .all(|byte| self.buffer.char_to_byte(self.buffer.byte_to_char(byte)) == byte)
            && insert.len() <= 16 * 1024
            && insert.chars().all(editable_char)
    }

    fn cancel_completion(&mut self) {
        if self.completion_request.take().is_some() {
            self.plugins.cancel();
        }
        self.completions.clear();
        self.choice = 0;
    }

    fn completion_key(&mut self, code: KeyCode) -> bool {
        if self.completion_request.is_none() {
            return false;
        }
        match code {
            KeyCode::Esc => {
                self.cancel_completion();
                self.status.clear();
            }
            KeyCode::Up if !self.completions.is_empty() => {
                self.choice = self.choice.saturating_sub(1);
            }
            KeyCode::Down if !self.completions.is_empty() => {
                self.choice = (self.choice + 1).min(self.completions.len() - 1);
            }
            KeyCode::Enter if !self.completions.is_empty() => {
                let accepted = self.completions.swap_remove(self.choice);
                self.edit(accepted.range, &accepted.insert, false);
                self.cancel_completion();
            }
            _ => {
                self.cancel_completion();
                return false;
            }
        }
        true
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame<'_>, keys: &KeyBar) {
        let [title, inside, status, help] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let marker = if self.dirty() { " *" } else { "" };
        let line = self.buffer.byte_to_line(self.cursor);
        self.scroll(inside, line);
        let bottom = (self.top + self.rows).min(self.buffer.len_lines());
        let selection = self.range();
        let highlights = self
            .plugins
            .highlight(&self.buffer, self.revision, self.top..bottom);
        let lines: Vec<_> = (self.top..bottom)
            .map(|row| {
                Self::render_row(
                    &self.buffer,
                    self.left,
                    &selection,
                    row,
                    usize::from(inside.width),
                    highlights,
                )
            })
            .collect();
        frame.render_widget(Paragraph::new(lines).style(PANEL), inside);
        if let Some(block) = self.block {
            block.highlight(frame, &self.buffer, inside, self.top, self.left);
        }
        let col = self.buffer.byte_to_char(self.cursor) - self.buffer.line_to_char(line);
        let location = format!(
            " {} ",
            i18n::format("Ln {0}, Col {1}", &[&(line + 1), &(col + 1)])
        );
        let [filename, position] = Layout::horizontal([
            Constraint::Min(0),
            Constraint::Length(u16::try_from(location.width()).unwrap_or(24)),
        ])
        .areas(title);
        let label = format!(" {}{marker}  ", i18n::tr("Editor"));
        let encoding = self.document.encoding.name();
        let path = display_path(self.document.path());
        let available =
            usize::from(filename.width).saturating_sub(label.width() + encoding.width() + 2);
        let path = crate::panels::tail(&path, available);
        frame.render_widget(
            Paragraph::new(format!("{label}{path}  {encoding}")).style(SELECT),
            filename,
        );
        frame.render_widget(Paragraph::new(location).style(SELECT), position);
        let language = self.plugins.syntax_name().map_or_else(String::new, |name| {
            format!("{} · ", i18n::format("{0} syntax", &[&name]))
        });
        frame.render_widget(
            Paragraph::new(format!(
                " {}  {language}{}",
                safe_text(&self.status),
                safe_text(self.plugins.status())
            ))
            .style(PANEL),
            status,
        );
        keys.draw(frame, help);
        if self.has_prompt() {
            if self.action.is_none() {
                self.draw_popup(frame);
            }
        } else if !inside.is_empty() {
            let visual_col = self.cursor_column(line).min(usize::from(inside.width - 1));
            frame.set_cursor_position(Position::new(
                inside.x + u16::try_from(visual_col).unwrap_or(0),
                inside.y + u16::try_from(line - self.top).unwrap_or(0),
            ));
        }
    }

    fn scroll(&mut self, inside: Rect, line: usize) {
        self.rows = usize::from(inside.height).max(1);
        self.top = self.top.min(line).max(line + 1 - (line + 1).min(self.rows));
        let col = self.buffer.byte_to_char(self.cursor) - self.buffer.line_to_char(line);
        let width = usize::from(inside.width).max(1);
        self.left = self.left.min(col).max(col.saturating_sub(width - 1));
        let actual = self.cursor_column(line);
        if actual >= width {
            self.left = (self.left + actual + 1 - width).min(col);
        }
    }

    fn cursor_column(&self, line: usize) -> usize {
        let start = self.buffer.line_to_char(line) + self.left;
        let end = self.buffer.byte_to_char(self.cursor);
        let text = self.buffer.slice(start..end).to_string();
        let origin = if text.contains('\t') {
            columns::row_origin(&self.buffer, line, self.left)
        } else {
            0
        };
        text.graphemes(true).fold(0, |width, grapheme| {
            width + piece(grapheme, origin + width).width()
        })
    }

    fn render_row(
        buffer: &Rope,
        left: usize,
        selection: &Range<usize>,
        line: usize,
        limit: usize,
        highlights: &[Highlight],
    ) -> Line<'static> {
        let end = buffer.byte_to_char(line_end(buffer, line));
        let first = (buffer.line_to_char(line) + left).min(end);
        let pos = buffer.char_to_byte(first);
        let text = buffer
            .slice(first..(first + 4 * limit).min(end))
            .to_string();
        let origin = if text.contains('\t') {
            columns::row_origin(buffer, line, left)
        } else {
            0
        };
        let mut column = 0;
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut highlight = highlights.partition_point(|span| span.range.end <= pos);
        for (index, grapheme) in text.grapheme_indices(true) {
            let byte = pos + index;
            while highlights
                .get(highlight)
                .is_some_and(|span| span.range.end <= byte)
            {
                highlight += 1;
            }
            let terminal = piece(grapheme, origin + column);
            column += terminal.width();
            if column > limit {
                break;
            }
            let color = highlights
                .get(highlight)
                .filter(|span| span.range.contains(&byte))
                .map(|span| span.kind.color());
            let mut style = Style::default();
            if let Some(color) = color {
                style = style.fg(color);
            }
            if byte < selection.end
                && byte + grapheme.len() > selection.start
                && !selection.is_empty()
            {
                style = SELECT;
            }
            if let Some(last) = spans.last_mut().filter(|last| last.style == style) {
                last.content.to_mut().push_str(&terminal);
            } else {
                spans.push(Span::styled(terminal.into_owned(), style));
            }
        }
        Line::from(spans)
    }

    pub(crate) fn click_prompt(&mut self, point: Position) -> bool {
        if let Some(picker) = &mut self.picker {
            if picker.click(point) {
                return self.key(KeyCode::Enter.into());
            }
            return true;
        }
        if let Some(prompt) = &self.prompt {
            if self
                .prompt_state
                .click(point, prompt.controls().field.then_some(&self.input))
            {
                return self.prompt_key(KeyCode::Enter.into());
            }
        } else if self.completion_area.contains(point) {
            let index = usize::from(point.y - self.completion_area.y);
            if index < self.completions.len() {
                self.choice = index;
                self.completion_key(KeyCode::Enter);
            }
        }
        true
    }

    fn draw_popup(&mut self, frame: &mut Frame<'_>) {
        if let Some(picker) = &mut self.picker {
            let title = if matches!(self.prompt, Some(Prompt::SaveAs)) {
                "Save encoding"
            } else {
                "Select source encoding"
            };
            picker.draw(frame, title);
            return;
        }
        if let Some(prompt) = &self.prompt {
            let (title, body) = match prompt {
                Prompt::Bookmark(set) => (
                    i18n::tr(if *set {
                        "Set bookmark"
                    } else {
                        "Go to bookmark"
                    }),
                    i18n::tr("Bookmark number (0–9)").into(),
                ),
                Prompt::GoTo => (
                    i18n::tr("Go to line"),
                    i18n::tr("Line or line:column (starting at 1)").into(),
                ),
                Prompt::Search { replace, regex } => (
                    if *replace {
                        i18n::tr("Replace text")
                    } else {
                        i18n::tr("Find text")
                    },
                    if *regex {
                        i18n::tr("Search for · F6: regular expression")
                    } else {
                        i18n::tr("Search for · F6: literal text")
                    }
                    .into(),
                ),
                Prompt::Replace(_) => (
                    i18n::tr("Replacement"),
                    i18n::tr("Replace with · Enter: one · F6: all").into(),
                ),
                Prompt::SaveAs => (
                    i18n::tr("Save As"),
                    i18n::format(
                        "New path (empty for current file) · F8 Encoding: {0} · F6 Line endings: {1}",
                        &[&self.save_encoding.name(), &self.save_ending.label()],
                    ),
                ),
                Prompt::Overwrite(_) => (
                    i18n::tr("Save conflict"),
                    format!(
                        "{}\n{}",
                        safe_text(&self.status),
                        i18n::tr("An overwrite can detach this pathname from its hard links.")
                    ),
                ),
                Prompt::Unsaved => (
                    i18n::tr("Unsaved changes"),
                    i18n::format(
                        "Save changes to {0}?",
                        &[&display_path(self.document.path())],
                    ),
                ),
            };
            let controls = prompt.controls();
            dialog_ui::draw(
                frame,
                title,
                &body,
                controls.field.then_some(&self.input),
                matches!(prompt, Prompt::Overwrite(_) | Prompt::Unsaved),
                controls,
                &mut self.prompt_state,
            );
        } else {
            let area = dialog_ui::surface(
                frame,
                i18n::tr("Completion"),
                60,
                u16::try_from(self.completions.len() + 4).unwrap_or(16),
                dialog_ui::NORMAL,
            );
            self.completion_area = area;
            let items = self
                .completions
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let style = if index == self.choice {
                        dialog_ui::LIST_CURSOR
                    } else {
                        dialog_ui::NORMAL
                    };
                    Line::styled(format!(" {}", safe_text(&item.label)), style)
                })
                .collect::<Vec<_>>();
            frame.render_widget(Paragraph::new(items), area);
        }
    }
}

fn piece(grapheme: &str, column: usize) -> Cow<'_, str> {
    if grapheme == "\t" {
        Cow::Borrowed(&"    "[..4 - column % 4])
    } else if grapheme.chars().any(unsafe_cell) {
        Cow::Borrowed("�")
    } else {
        Cow::Borrowed(grapheme)
    }
}

fn editable_char(ch: char) -> bool {
    !ch.is_control() || matches!(ch, '\t' | '\r' | '\n' | '\u{000c}')
}

fn unsafe_cell(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn safe_text(text: &str) -> String {
    text.chars()
        .map(|ch| if unsafe_cell(ch) { '�' } else { ch })
        .collect()
}

fn prompt_takes_text(prompt: &Prompt) -> bool {
    matches!(
        prompt,
        Prompt::Search { .. }
            | Prompt::Replace(_)
            | Prompt::GoTo
            | Prompt::Bookmark(_)
            | Prompt::SaveAs
    )
}

fn line_end(buffer: &Rope, line: usize) -> usize {
    let start = buffer.line_to_byte(line);
    let mut end = buffer.line_to_byte(line + 1);
    while end > start && matches!(buffer.byte(end - 1), b'\n' | b'\r') {
        end -= 1;
    }
    end
}

fn grapheme_boundary(buffer: &Rope, offset: usize, forward: bool) -> usize {
    let len = buffer.len_bytes();
    let mut cursor = GraphemeCursor::new(offset, len, true);
    let mut chunk_at = if forward {
        offset
    } else {
        offset.saturating_sub(1)
    };
    loop {
        let (chunk, start, _, _) = buffer.chunk_at_byte(chunk_at);
        let boundary = if forward {
            cursor.next_boundary(chunk, start)
        } else {
            cursor.prev_boundary(chunk, start)
        };
        match boundary {
            Ok(boundary) => return boundary.unwrap_or(offset),
            Err(GraphemeIncomplete::NextChunk) => chunk_at = start + chunk.len(),
            Err(GraphemeIncomplete::PrevChunk) => chunk_at = start.saturating_sub(1),
            Err(GraphemeIncomplete::PreContext(end)) => {
                let (context, start, _, _) = buffer.chunk_at_byte(end - 1);
                cursor.provide_context(&context[..end - start], start);
            }
            Err(GraphemeIncomplete::InvalidOffset) => return offset,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture(content: &[u8]) -> (tempfile::TempDir, Editor) {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("note.txt");
        fs::write(&path, content).unwrap();
        let editor = Editor::open(path).unwrap();
        (scratch, editor)
    }

    fn press(editor: &mut Editor, code: KeyCode, modifiers: KeyModifiers) -> bool {
        editor.key(KeyEvent::new(code, modifiers))
    }

    #[test]
    fn bookmark_tracks_unicode_edits_and_undo() {
        let (_dir, mut e) = fixture("a雪🦀z".as_bytes());
        let jump = |editor: &mut Editor| {
            press(editor, KeyCode::Char('3'), KeyModifiers::CONTROL);
            editor.cursor
        };
        e.go_to_line("1:3");
        press(
            &mut e,
            KeyCode::Char('3'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        e.edit(0..1, "привет", false);
        assert_eq!(jump(&mut e), "привет雪".len());
        e.undo();
        assert_eq!(jump(&mut e), "a雪".len());
        e.redo();
        assert_eq!(jump(&mut e), "привет雪".len());
        e.edit(0..e.buffer.len_bytes(), "x", false);
        assert_eq!(jump(&mut e), 0);
        e.undo();
        assert_eq!(jump(&mut e), "привет雪".len());
        e.redo();
        e.move_to(1, None);
        e.bookmark(3, true);
        e.undo();
        assert_eq!(jump(&mut e), e.buffer.len_bytes());
    }

    fn type_text(editor: &mut Editor, text: &str) {
        for ch in text.chars() {
            assert!(press(editor, KeyCode::Char(ch), KeyModifiers::NONE));
        }
    }

    fn colored_row(editor: &mut Editor, row: usize) -> Line<'static> {
        use std::time::{Duration, Instant};
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let selection = editor.range();
            let colors = editor
                .plugins
                .highlight(&editor.buffer, editor.revision, row..row + 1);
            let line = Editor::render_row(&editor.buffer, 0, &selection, row, 80, colors);
            if !editor.has_pending() {
                return line;
            }
            assert!(Instant::now() < deadline, "editor highlighter timed out");
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    #[test]
    fn syntax_follows_multiline_edits_undo_and_selection_beyond_a_checkpoint() {
        use crate::syntax::HighlightKind;
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("module.py");
        let filler = format!("#{}\n", "a".repeat(512)).repeat(36);
        let source = format!("# heading\n# text\n{filler}return \"café\"\n");
        fs::write(&path, &source).unwrap();
        let mut editor = Editor::open(path).unwrap();
        let row = editor.buffer.len_lines() - 2;
        // Leave an earlier viewport in flight before asking for the line under test.
        editor
            .plugins
            .highlight(&editor.buffer, editor.revision, 0..1);
        let keyword = colored_row(&mut editor, row).spans[0].style.fg;
        assert_eq!(keyword, Some(HighlightKind::Keyword.color()));
        let start = editor.buffer.line_to_byte(1);
        editor
            .plugins
            .highlight(&editor.buffer, editor.revision, row - 1..row);
        editor.edit(start..start + 6, "s = \"\"\"", false);
        assert_eq!(
            colored_row(&mut editor, row).spans[0].style.fg,
            Some(HighlightKind::String.color())
        );
        editor.undo();
        assert_eq!(colored_row(&mut editor, row).spans[0].style.fg, keyword);
        let selected = editor.buffer.line_to_byte(row);
        editor.move_to(selected + 6, Some(selected));
        assert_eq!(colored_row(&mut editor, row).spans[0].style, SELECT);
    }

    #[test]
    fn shebang_and_large_documents_use_syntax_without_a_text_snapshot() {
        use crate::syntax::HighlightKind;
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("run");
        let text = format!(
            "#!/usr/bin/env python3\n{}\nreturn 23\n",
            "x".repeat(PLUGIN_BYTES)
        );
        fs::write(&path, text).unwrap();
        let mut editor = Editor::open(path).unwrap();
        assert_eq!(
            colored_row(&mut editor, 2).spans[0].style.fg,
            Some(HighlightKind::Keyword.color())
        );
        assert!(editor.plugin_text.is_none());
        editor.edit(0..editor.buffer.line_to_byte(1), "# plain text\n", false);
        assert!(editor.plugins.syntax_name().is_none());
        assert!(colored_row(&mut editor, 2).spans[0].style.fg.is_none());
    }

    #[test]
    fn editor_action_rejects_stale_reversed_and_split_ranges_even_after_undo() {
        use crate::editor_plugins::actions::Proposal;
        let (_scratch, mut editor) = fixture("雪\r\n".as_bytes());
        let original = editor.revision;
        type_text(&mut editor, "x");
        press(&mut editor, KeyCode::Char('z'), KeyModifiers::CONTROL);
        let current = editor.revision;
        assert_ne!(original, current);
        for (revision, start_byte, end_byte) in [
            (original, 0, 3),
            (current, 3, 0),
            (current, 1, 3),
            (current, 0, 4),
            (current, 3, usize::MAX),
        ] {
            editor.apply_proposal(Proposal {
                revision,
                start_byte,
                end_byte,
                replacement: Some("oops".into()),
            });
            assert_eq!(editor.buffer, "雪\r\n");
            assert_eq!(editor.revision, current);
            assert!(!editor.dirty());
        }
        press(&mut editor, KeyCode::Char('y'), KeyModifiers::CONTROL);
        assert_eq!(editor.buffer, "x雪\r\n");
    }

    #[test]
    fn nested_brackets_and_unicode_word_actions_work_in_both_directions() {
        use crate::editor_plugins::actions::Action;
        let (_scratch, mut editor) = fixture("((x < y) Straße)".as_bytes());
        editor.run_action(Action::Match);
        assert_eq!(editor.cursor, editor.buffer.len_bytes() - 1);
        editor.run_action(Action::Match);
        assert_eq!(editor.cursor, 0);
        editor.move_to(9, None);
        editor.run_action(Action::Upper);
        assert_eq!(editor.buffer, "((x < y) STRASSE)");
        press(&mut editor, KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(editor.buffer, "((x < y) Straße)");
    }

    #[test]
    fn typed_run_undo_redo_and_save_preserve_existing_line_endings() {
        let (_scratch, mut editor) = fixture(b"a\r\nb\n");
        press(&mut editor, KeyCode::End, KeyModifiers::CONTROL);
        type_text(&mut editor, "café");
        assert!(editor.dirty());
        press(&mut editor, KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(editor.buffer, "a\r\nb\n");
        assert!(!editor.dirty());
        press(&mut editor, KeyCode::Char('y'), KeyModifiers::CONTROL);
        assert_eq!(editor.buffer, "a\r\nb\ncafé");
        press(&mut editor, KeyCode::Enter, KeyModifiers::NONE);
        press(&mut editor, KeyCode::F(2), KeyModifiers::NONE);
        assert_eq!(
            fs::read(editor.document.path()).unwrap(),
            "a\r\nb\ncafé\r\n".as_bytes()
        );
        assert!(!editor.dirty());
    }

    #[test]
    fn find_and_replace_select_exact_bytes_and_undo_as_one_edit() {
        let (_scratch, mut editor) = fixture("é word word".as_bytes());
        press(&mut editor, KeyCode::Char('f'), KeyModifiers::CONTROL);
        type_text(&mut editor, "word");
        press(&mut editor, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(editor.range(), 3..7);
        press(&mut editor, KeyCode::F(3), KeyModifiers::NONE);
        assert_eq!(editor.range(), 8..12);
        press(&mut editor, KeyCode::Char('r'), KeyModifiers::CONTROL);
        type_text(&mut editor, "word");
        press(&mut editor, KeyCode::Enter, KeyModifiers::NONE);
        type_text(&mut editor, "text");
        press(&mut editor, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(editor.buffer, "é word text");
        press(&mut editor, KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(editor.buffer, "é word word");
    }

    #[test]
    fn completion_replaces_the_selected_word_and_conflict_keeps_buffer() {
        let (_scratch, mut editor) = fixture(b"prefix\npre");
        press(&mut editor, KeyCode::End, KeyModifiers::CONTROL);
        press(&mut editor, KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert_eq!(editor.completions[0].label, "prefix");
        press(&mut editor, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(editor.buffer, "prefix\nprefix");
        fs::write(editor.document.path(), b"external contents").unwrap();
        assert!(!editor.request_close());
        assert!(press(&mut editor, KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(matches!(editor.prompt, Some(Prompt::Overwrite(_))));
        assert!(editor.dirty());
        assert_eq!(editor.buffer, "prefix\nprefix");
        assert_eq!(
            fs::read(editor.document.path()).unwrap(),
            b"external contents"
        );
    }

    #[test]
    fn escape_keeps_dirty_text_until_the_user_confirms_close() {
        let (_scratch, mut editor) = fixture(b"original");
        assert!(!press(&mut editor, KeyCode::Esc, KeyModifiers::NONE));
        type_text(&mut editor, "new ");
        assert!(press(&mut editor, KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(editor.prompt, Some(Prompt::Unsaved)));
        assert!(press(&mut editor, KeyCode::Esc, KeyModifiers::NONE));
        assert!(editor.dirty());
        assert_eq!(editor.buffer, "new original");
    }

    #[test]
    fn backspace_removes_a_grapheme_and_navigates_across_rope_chunks() {
        let previous_bytes = "x".repeat(1020);
        let text = format!("{previous_bytes}e\u{301}\r\n");
        let (_scratch, mut editor) = fixture(text.as_bytes());
        press(&mut editor, KeyCode::End, KeyModifiers::NONE);
        press(&mut editor, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(editor.buffer, format!("{previous_bytes}\r\n").as_str());
        press(&mut editor, KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(editor.cursor, editor.buffer.len_bytes());
    }
}

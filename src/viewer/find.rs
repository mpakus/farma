use crate::i18n;
use std::mem;
use std::ops::Range;

use ratatui::style::{Color, Style};
use unicode_width::UnicodeWidthStr;

use super::{
    Encoding, Frame, HEX_ROW, KeyCode, KeyEvent, KeyModifiers, Line, Mode, Span, TEXT_WINDOW,
    Viewer, detect_format, io, read_at, safe_text, search,
};
use crate::dialog_ui::{self, Controls, State};

#[derive(Clone, Copy)]
enum Input {
    Find,
    FindBackward,
    Offset,
    Bookmark(bool),
}

pub(super) struct Prompt {
    kind: Input,
    regex: bool,
    hex: bool,
    value: String,
    state: State,
    error: Option<&'static str>,
}

impl Prompt {
    fn controls(&self) -> Controls {
        Controls {
            buttons: match self.kind {
                Input::Find => &[
                    ("Find", KeyCode::Enter),
                    ("Find backward", KeyCode::F(7)),
                    ("Text / hex", KeyCode::F(4)),
                    ("Regex", KeyCode::F(6)),
                    dialog_ui::CANCEL,
                ],
                Input::FindBackward => &[
                    ("Find backward", KeyCode::F(7)),
                    ("Find", KeyCode::Enter),
                    ("Text / hex", KeyCode::F(4)),
                    ("Regex", KeyCode::F(6)),
                    dialog_ui::CANCEL,
                ],
                Input::Offset | Input::Bookmark(false) => {
                    &[("Go to", KeyCode::Enter), dialog_ui::CANCEL]
                }
                Input::Bookmark(true) => &[("Set bookmark", KeyCode::Enter), dialog_ui::CANCEL],
            },
            field: true,
            initial: 0,
        }
    }

    pub(super) fn draw(&mut self, frame: &mut Frame<'_>) {
        let (title, hint) = match self.kind {
            Input::Bookmark(set) => (
                i18n::tr(if set {
                    "Set bookmark"
                } else {
                    "Go to bookmark"
                }),
                i18n::tr("Bookmark number (0–9)"),
            ),
            Input::Find | Input::FindBackward if self.regex => (
                i18n::tr("Find text"),
                i18n::tr("Search for · F6: regular expression"),
            ),
            Input::Find | Input::FindBackward if self.hex => (
                i18n::tr("Find bytes"),
                i18n::tr("Enter pairs of hexadecimal digits"),
            ),
            Input::Find | Input::FindBackward => (
                i18n::tr("Find text"),
                i18n::tr("Case-sensitive text · F6: regex"),
            ),
            Input::Offset => (
                i18n::tr("Go to byte"),
                i18n::tr("Zero-based byte offset in decimal or 0x hexadecimal"),
            ),
        };
        dialog_ui::draw(
            frame,
            title,
            self.error.unwrap_or(hint),
            Some(&self.value),
            false,
            self.controls(),
            &mut self.state,
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Location {
    Cursor,
    GoTo,
    Match,
}

#[derive(Clone, Copy)]
struct Target {
    offset: u64,
    kind: Location,
}

#[derive(Default)]
pub(super) struct Find {
    query: String,
    encoded_len: usize,
    regex: bool,
    hex: bool,
    target: Option<Target>,
    job: Option<search::Job>,
    pub(super) prompt: Option<Prompt>,
    message: Option<String>,
}

impl Find {
    pub(super) fn target_byte(&self) -> Option<u64> {
        self.target.map(|t| t.offset)
    }

    pub(super) fn clear_location(&mut self) {
        self.job = None;
        self.target = None;
        self.message = None;
    }

    pub(super) fn file_changed(&mut self) {
        let searching = self.job.is_some();
        self.clear_location();
        if searching {
            self.message = Some(i18n::tr("File changed during search").into());
        }
    }

    pub(super) fn status(&self, offset: u64, length: u64) -> String {
        if self.job.is_some() {
            return i18n::tr("Searching…  Esc Stop").into();
        }
        if let Some(text) = &self.message {
            return text.clone();
        }
        match self.target {
            Some(Target {
                offset,
                kind: Location::Match,
            }) => i18n::format("Match at byte {0} of {1}", &[&offset, &length]),
            target => i18n::format(
                "Byte {0} of {1}",
                &[&target.map_or(offset, |t| t.offset), &length],
            ),
        }
    }

    fn open(&mut self, kind: Input) {
        self.job = None;
        self.prompt = Some(Prompt {
            kind,
            regex: self.regex,
            hex: self.hex,
            value: match kind {
                Input::Find | Input::FindBackward => self.query.clone(),
                Input::Offset | Input::Bookmark(_) => String::new(),
            },
            state: State::default(),
            error: None,
        });
    }

    fn marked_bytes(&self, offset: u64, length: usize) -> Option<Range<usize>> {
        let target = self.target?;
        let size = match target.kind {
            Location::Cursor => return None,
            Location::GoTo => 1,
            Location::Match => self.encoded_len as u64,
        };
        let start = target.offset.max(offset);
        let end = (target.offset + size).min(offset + length as u64);
        (start < end).then(|| {
            usize::try_from(start - offset).expect("in row")
                ..usize::try_from(end - offset).expect("in row")
        })
    }

    pub(super) fn mark_text(
        &self,
        line: &mut Line<'static>,
        raw: &[u8],
        offset: u64,
        encoding: Encoding,
    ) {
        let bytes = encoding.body(raw, offset);
        let offset = offset + (raw.len() - bytes.len()) as u64;
        let Some(mark) = self.marked_bytes(offset, bytes.len()) else {
            return;
        };
        let start = encoding.boundary_before(bytes, mark.start);
        let end = encoding.boundary_after(bytes, mark.end);
        // The BOM was already stripped above. Decode slices as interior fragments.
        let left = safe_text(&encoding.display(&bytes[..start], 1)).len();
        let width = safe_text(&encoding.display(&bytes[start..end], 1)).len();
        mark_line(line, left..left + width);
    }

    // Reserve a cell per source unit. Never pass raw control bytes to the terminal.
    pub(super) fn dump_line(
        &self,
        enc: Encoding,
        offset: u64,
        raw: &[u8],
        width: usize,
    ) -> Line<'static> {
        let unit = enc.unit_width();
        let mut text = String::new();
        let mark = self.marked_bytes(offset, raw.len().min(width));
        let mut highlight = None;
        let mut start = 0;
        while start < raw.len().min(width) {
            let end = enc.boundary_after(raw, (start + unit).min(raw.len()));
            let cells = (end.min(width) - start).div_ceil(unit);
            let bytes = &raw[start..end];
            let decoded = enc.display(bytes, 1);
            let from = text.len();
            let used = decoded.width();
            if used == 0
                || used > cells
                || decoded
                    .chars()
                    .any(|ch| ch.is_control() || super::bidi_or_unicode_break(ch) || ch == '�')
            {
                text.extend(std::iter::repeat_n('·', cells));
            } else {
                text.push_str(&decoded);
                text.extend(std::iter::repeat_n('›', cells - used));
            }
            if mark
                .as_ref()
                .is_some_and(|m| start < m.end && m.start < end)
            {
                highlight.get_or_insert(from..text.len()).end = text.len();
            }
            start = end;
        }
        let mut line = Line::raw(text);
        if let Some(range) = highlight {
            mark_line(&mut line, range);
        }
        line
    }

    pub(super) fn mark_hex(&self, line: &mut Line<'static>, offset: u64, length: usize) {
        if let Some(mark) = self.marked_bytes(offset, length) {
            let first = format!("{offset:08X}  ").len();
            mark_line(line, first + mark.start * 3..first + mark.end * 3 - 1);
        }
    }
}

fn mark_line(line: &mut Line<'static>, mark: Range<usize>) {
    let mut pos = 0;
    for span in mem::take(&mut line.spans) {
        let len = span.content.len();
        let start = mark.start.saturating_sub(pos);
        let end = mark.end.saturating_sub(pos).min(len);
        pos += len;
        if start >= end {
            line.spans.push(span);
            continue;
        }
        for (range, style) in [
            (0..start, span.style),
            (
                start..end,
                Style::default().fg(Color::Black).bg(Color::Yellow),
            ),
            (end..len, span.style),
        ] {
            if let Some(part) = span.content.get(range).filter(|s| !s.is_empty()) {
                line.spans.push(Span::styled(part.to_owned(), style));
            }
        }
    }
}

impl Viewer {
    pub(crate) fn has_prompt(&self) -> bool {
        self.picker.is_some() || self.find.prompt.is_some()
    }

    pub(crate) fn has_pending(&self) -> bool {
        self.find.job.is_some()
    }

    pub(crate) fn paste(&mut self, text: &str) {
        if let Some(prompt) = &mut self.find.prompt
            && prompt.state.field_focused()
        {
            prompt
                .state
                .insert(&mut prompt.value, text, search::INPUT_LIMIT);
        }
    }

    pub(crate) fn click_prompt(&mut self, point: ratatui::layout::Position) {
        if let Some(picker) = &mut self.picker {
            if picker.click(point) {
                self.key(KeyCode::Enter);
            }
            return;
        }
        if let Some(prompt) = &mut self.find.prompt
            && prompt.state.click(point, Some(&prompt.value))
        {
            self.prompt_key(KeyCode::Enter.into());
        }
    }

    pub(super) fn prompt_key(&mut self, key: KeyEvent) {
        let prompt = self.find.prompt.as_mut().expect("open viewer prompt");
        let Some(key) = prompt.state.key(prompt.controls(), key) else {
            return;
        };
        match key.code {
            KeyCode::Esc | KeyCode::F(10) => self.find.prompt = None,
            KeyCode::F(4) if matches!(prompt.kind, Input::Find | Input::FindBackward) => {
                prompt.hex = !prompt.hex;
                prompt.regex = false;
                prompt.error = None;
            }
            KeyCode::F(6) if matches!(prompt.kind, Input::Find | Input::FindBackward) => {
                prompt.regex = !prompt.regex;
                prompt.hex = false;
                prompt.error = None;
            }
            KeyCode::Enter | KeyCode::F(7)
                if key.code == KeyCode::Enter
                    || matches!(prompt.kind, Input::Find | Input::FindBackward) =>
            {
                match prompt.kind {
                    Input::Bookmark(set) => {
                        let [digit @ b'0'..=b'9'] = prompt.value.as_bytes() else {
                            prompt.error = Some(i18n::tr("Bookmark number (0–9)"));
                            return;
                        };
                        let slot = usize::from(digit - b'0');
                        self.use_bookmark(slot, set);
                    }
                    Input::Find | Input::FindBackward
                        if prompt.hex
                            && crate::search_matcher::parse_hex(&prompt.value).is_err() =>
                    {
                        prompt.error = Some(i18n::tr("Enter pairs of hexadecimal digits"));
                        return;
                    }
                    Input::Find | Input::FindBackward if prompt.value.is_empty() => {
                        prompt.error = Some(i18n::tr("Enter text to find"));
                        return;
                    }
                    Input::Find | Input::FindBackward => {
                        self.find.hex = prompt.hex;
                        self.find.regex = prompt.regex;
                        self.find.query = mem::take(&mut prompt.value);
                        let at = self.find.target.map_or(self.offset, |t| t.offset);
                        let backwards = key.code == KeyCode::F(7);
                        self.find.target = None;
                        self.start_find(at.saturating_add(u64::from(backwards)), backwards);
                    }
                    Input::Offset => {
                        let Some(offset) = parse_offset(&prompt.value)
                            .filter(|&at| at <= self.source.length.saturating_sub(1))
                        else {
                            prompt.error = Some(i18n::tr("Enter a byte offset within this file"));
                            return;
                        };
                        self.error = self
                            .seek_to(Target {
                                offset,
                                kind: Location::GoTo,
                            })
                            .err()
                            .map(|e| e.to_string());
                    }
                }
                self.find.prompt = None;
            }
            KeyCode::Char('u') if key.modifiers == KeyModifiers::CONTROL => {
                prompt.value.clear();
                prompt.state = State::default();
                prompt.error = None;
            }
            _ if prompt.state.field_focused() => {
                prompt.error = None;
                prompt
                    .state
                    .edit(&mut prompt.value, key, search::INPUT_LIMIT);
            }
            _ => {}
        }
    }

    fn copy_match(&self) -> io::Result<&'static str> {
        let Some(Target {
            offset,
            kind: Location::Match,
        }) = self.find.target
        else {
            return Ok(i18n::tr("No match"));
        };
        let mut bytes = vec![0; self.find.encoded_len];
        if read_at(&self.source.file, &mut bytes, offset)? != bytes.len() {
            return Ok(i18n::tr("File changed during search"));
        }
        let text = self.source.encoding.display(&bytes, offset);
        Ok(crate::clipboard::copy(&text).unwrap_or_else(std::convert::identity))
    }

    pub(super) fn find_key(&mut self, key: KeyEvent) -> bool {
        match (key.code, key.modifiers) {
            (KeyCode::Insert, KeyModifiers::CONTROL) => match self.copy_match() {
                Ok(message) => self.set_notice(message.into()),
                Err(error) => self.error = Some(error.to_string()),
            },
            (KeyCode::Esc, _) if self.has_pending() => {
                self.find.job = None;
                self.find.message = Some(i18n::tr("Search stopped").into());
            }
            (KeyCode::F(7), KeyModifiers::NONE) | (KeyCode::Char('f'), KeyModifiers::CONTROL) => {
                self.find.open(Input::Find);
            }
            (KeyCode::Char('g'), KeyModifiers::CONTROL) => self.find.open(Input::Offset),
            (KeyCode::F(7), KeyModifiers::SHIFT | KeyModifiers::ALT) => {
                let backwards = key.modifiers == KeyModifiers::ALT;
                if self.find.query.is_empty() {
                    self.find.open(if backwards {
                        Input::FindBackward
                    } else {
                        Input::Find
                    });
                } else {
                    let at = self.find.target.map_or(self.offset, |t| t.offset);
                    let matched = self.find.target.is_some_and(|t| t.kind == Location::Match);
                    // The split is inclusive for forward searches and exclusive for reverse ones.
                    let skip = if backwards { !matched } else { matched };
                    let start = at.saturating_add(u64::from(skip));
                    self.start_find(start, backwards);
                }
            }
            _ => return false,
        }
        true
    }

    fn start_find(&mut self, start: u64, backwards: bool) {
        self.find.job = None;
        self.find.message = None;
        self.error = None;
        let encoding = self.source.encoding;
        let pattern = if self.find.regex {
            search::Pattern::Regex(self.find.query.clone(), encoding)
        } else {
            let bytes = if self.find.hex {
                crate::search_matcher::parse_hex(&self.find.query)
            } else {
                encoding
                    .encode(&self.find.query)
                    .map(std::borrow::Cow::into_owned)
            };
            let needle = match bytes {
                Ok(bytes) => bytes,
                Err(error) => {
                    self.find.message = Some(error.to_string());
                    return;
                }
            };
            search::Pattern::Literal(needle, !self.find.hex && encoding.utf16())
        };
        match search::Job::start(
            &self.source.file,
            self.source.length,
            pattern,
            start,
            backwards,
        ) {
            Ok(job) => self.find.job = Some(job),
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    pub(crate) fn poll(&mut self) {
        if let Some(result) = self.find.job.as_ref().and_then(search::Job::poll) {
            self.find.job = None;
            match result {
                Ok(Some((offset, size))) => {
                    self.find.encoded_len = size;
                    self.error = self
                        .seek_to(Target {
                            offset,
                            kind: Location::Match,
                        })
                        .err()
                        .map(|e| e.to_string());
                }
                Ok(None) => {
                    self.find.message = Some(
                        i18n::tr(if self.find.hex {
                            "Bytes not found"
                        } else {
                            "Text not found"
                        })
                        .into(),
                    );
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
    }

    pub(super) fn select_encoding(&mut self, encoding: Encoding) -> io::Result<()> {
        let at = self.find.target.map_or(self.offset, |target| target.offset);
        self.source.syntax = detect_format(
            &self.source.file,
            &self.source.title,
            self.source.length,
            Some(encoding),
        )?
        .2;
        self.source.encoding = encoding;
        self.source.explicit_encoding = true;
        self.source.mode = if self.source.mode == Mode::Dump {
            Mode::Dump
        } else {
            Mode::Text
        };
        self.dump = self.source.mode == Mode::Dump;
        self.checkpoints.clear();
        self.find.clear_location();
        self.seek_to(Target {
            offset: at.min(self.source.length.saturating_sub(1)),
            kind: Location::GoTo,
        })
    }

    pub(super) fn toggle_mode(&mut self) -> io::Result<()> {
        self.show_mode(match self.source.mode {
            Mode::Text | Mode::Dump => Mode::Hex,
            Mode::Hex if self.dump => Mode::Dump,
            Mode::Hex => Mode::Text,
        })
    }

    pub(super) fn show_mode(&mut self, mode: Mode) -> io::Result<()> {
        let target = self.find.target.unwrap_or(Target {
            offset: self.edit_position().0,
            kind: Location::Cursor,
        });
        self.source.mode = mode;
        self.seek_to(target)
    }

    pub(crate) fn set_notice(&mut self, message: String) {
        self.error = None;
        self.find.message = Some(message);
    }

    pub(super) fn restore_byte(&mut self, byte: u64) -> io::Result<()> {
        self.seek_to(self.find.target.unwrap_or(Target {
            offset: byte,
            kind: Location::Cursor,
        }))
    }

    pub(super) fn bookmark_key(&mut self, key: KeyEvent) -> bool {
        match (key.code, key.modifiers) {
            (KeyCode::Char('b' | 'j'), KeyModifiers::ALT) => {
                self.find
                    .open(Input::Bookmark(key.code == KeyCode::Char('b')));
            }
            (KeyCode::Char(c @ '0'..='9'), mods)
                if mods == KeyModifiers::CONTROL
                    || mods == KeyModifiers::CONTROL | KeyModifiers::SHIFT =>
            {
                self.use_bookmark(
                    usize::from(c as u8 - b'0'),
                    mods.contains(KeyModifiers::SHIFT),
                );
            }
            _ => return false,
        }
        true
    }

    fn use_bookmark(&mut self, slot: usize, set: bool) {
        if set {
            let byte = self.edit_position().0;
            self.bookmarks[slot] = Some(byte);
            self.set_notice(i18n::format(
                "Bookmark {0} set at byte {1}",
                &[&slot, &byte],
            ));
        } else if let Some(byte) = self.bookmarks[slot] {
            self.find.clear_location();
            self.error = self
                .seek_to(Target {
                    offset: byte.min(self.source.length.saturating_sub(1)),
                    kind: Location::GoTo,
                })
                .err()
                .map(|e| e.to_string());
        } else {
            self.set_notice(i18n::format("Bookmark {0} is empty", &[&slot]));
        }
    }

    fn seek_to(&mut self, target: Target) -> io::Result<()> {
        let at = target.offset;
        self.columns = 0;
        match self.source.mode {
            Mode::Dump => self.offset = at - at % self.dump_width(),
            Mode::Hex => {
                self.offset = at - at % HEX_ROW;
                let cell = format!("{:08X}  ", self.offset).len()
                    + 3 * usize::try_from(at % HEX_ROW).expect("one hex row");
                if cell + 2 > usize::from(self.view_width) {
                    self.columns = u16::try_from(cell).expect("one hex row");
                }
            }
            Mode::Text if self.wrapping() => self.offset = self.wrapped_row_at(at)?,
            Mode::Text => {
                self.offset =
                    self.previous_text_offset(at.saturating_add(1).min(self.source.length))?;
                let len = usize::try_from(at - self.offset).expect("bounded text row");
                let mut bytes = [0; TEXT_WINDOW];
                let count = read_at(&self.source.file, &mut bytes, self.offset)?;
                if count <= len && self.source.length > 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        i18n::tr("File changed during seek"),
                    ));
                }
                let encoding = self.source.encoding;
                let begin = encoding.boundary_before(&bytes[..count], len);
                let before = safe_text(&encoding.display(&bytes[..begin], self.offset)).width();
                if before >= usize::from(self.view_width).saturating_sub(8) {
                    // Start the page at a distant hit so horizontal scroll cannot hide the following rows.
                    self.offset += begin as u64;
                }
            }
        }
        self.find.message = None;
        self.find.target = Some(target);
        Ok(())
    }
}

fn parse_offset(input: &str) -> Option<u64> {
    let value = input.trim();
    if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).ok()
    } else {
        value.parse().ok()
    }
}

use crate::i18n;
use std::mem;
use std::ops::Range;

use ratatui::style::{Color, Style};
use unicode_width::UnicodeWidthStr;

use super::{
    Frame, HEX_ROW, KeyCode, KeyEvent, KeyModifiers, Line, Mode, Span, TEXT_WINDOW, Viewer, io,
    is_utf8_tail, read_at, safe_text, search, source_line,
};
use crate::dialog_ui::{self, Controls, State};

#[derive(Clone, Copy)]
enum Input {
    Find,
    FindBackward,
    Offset,
}

pub(super) struct Prompt {
    kind: Input,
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
                    dialog_ui::CANCEL,
                ],
                Input::FindBackward => &[
                    ("Find backward", KeyCode::F(7)),
                    ("Find", KeyCode::Enter),
                    dialog_ui::CANCEL,
                ],
                Input::Offset => &[("Go to", KeyCode::Enter), dialog_ui::CANCEL],
            },
            field: true,
            initial: 0,
        }
    }

    pub(super) fn draw(&mut self, frame: &mut Frame<'_>) {
        let (title, hint) = match self.kind {
            Input::Find | Input::FindBackward => {
                (i18n::tr("Find text"), i18n::tr("Case-sensitive text"))
            }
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

#[derive(Clone, Copy)]
struct Target {
    offset: u64,
    matched: bool,
}

#[derive(Default)]
pub(super) struct Find {
    query: String,
    target: Option<Target>,
    job: Option<search::Job>,
    pub(super) prompt: Option<Prompt>,
    message: Option<String>,
}

impl Find {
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
                matched: true,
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
            value: match kind {
                Input::Find | Input::FindBackward => self.query.clone(),
                Input::Offset => String::new(),
            },
            state: State::default(),
            error: None,
        });
    }

    fn marked_bytes(&self, offset: u64, length: usize) -> Option<Range<usize>> {
        let target = self.target?;
        let size = if target.matched {
            self.query.len() as u64
        } else {
            1
        };
        let start = target.offset.max(offset);
        let end = (target.offset + size).min(offset + length as u64);
        (start < end).then(|| {
            usize::try_from(start - offset).expect("in row")
                ..usize::try_from(end - offset).expect("in row")
        })
    }

    pub(super) fn mark_text(&self, line: &mut Line<'static>, raw: &[u8], offset: u64) {
        if self.target.is_none() {
            return;
        }
        let bytes = if offset == 0 {
            raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw)
        } else {
            raw
        };
        let offset = offset + (raw.len() - bytes.len()) as u64;
        let content = bytes
            .strip_suffix(b"\r\n")
            .or_else(|| bytes.strip_suffix(b"\n"))
            .unwrap_or(bytes);
        let Some(mut mark) = self.marked_bytes(offset, content.len()) else {
            return;
        };
        while mark.start > 0 && is_utf8_tail(content[mark.start]) {
            mark.start -= 1;
        }
        while mark.end < content.len() && is_utf8_tail(content[mark.end]) {
            mark.end += 1;
        }
        let left = safe_text(&String::from_utf8_lossy(&content[..mark.start])).len();
        let width = safe_text(&String::from_utf8_lossy(&content[mark])).len();
        mark_line(line, left..left + width);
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
        self.find.prompt.is_some()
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
            KeyCode::Enter | KeyCode::F(7)
                if key.code == KeyCode::Enter || !matches!(prompt.kind, Input::Offset) =>
            {
                match prompt.kind {
                    Input::Find | Input::FindBackward if prompt.value.is_empty() => {
                        prompt.error = Some(i18n::tr("Enter text to find"));
                        return;
                    }
                    Input::Find | Input::FindBackward => {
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
                                matched: false,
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

    pub(super) fn find_key(&mut self, key: KeyEvent) -> bool {
        match (key.code, key.modifiers) {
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
                    let matched = self.find.target.is_some_and(|t| t.matched);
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
        match search::Job::start(
            &self.source.file,
            self.source.length,
            self.find.query.clone(),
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
                Ok(Some(offset)) => {
                    self.error = self
                        .seek_to(Target {
                            offset,
                            matched: true,
                        })
                        .err()
                        .map(|e| e.to_string());
                }
                Ok(None) => self.find.message = Some(i18n::tr("Text not found").into()),
                Err(e) => self.error = Some(e.to_string()),
            }
        }
    }

    pub(super) fn restore_target(&mut self) -> io::Result<()> {
        if let Some(target) = self.find.target {
            self.seek_to(target)?;
        }
        Ok(())
    }

    fn seek_to(&mut self, target: Target) -> io::Result<()> {
        let at = target.offset;
        self.columns = 0;
        match self.source.mode {
            Mode::Hex => {
                self.offset = at - at % HEX_ROW;
                let cell = format!("{:08X}  ", self.offset).len()
                    + 3 * usize::try_from(at % HEX_ROW).expect("one hex row");
                if cell + 2 > usize::from(self.view_width) {
                    self.columns = u16::try_from(cell).expect("one hex row");
                }
            }
            Mode::Text => {
                self.offset =
                    self.previous_text_offset(at.saturating_add(1).min(self.source.length))?;
                let len = usize::try_from(at - self.offset).expect("bounded text row");
                let mut bytes = [0; TEXT_WINDOW];
                let count = read_at(&self.source.file, &mut bytes[..=len], self.offset)?;
                if count <= len && self.source.length > 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        i18n::tr("File changed during seek"),
                    ));
                }
                let before = safe_text(&source_line(&bytes[..len], self.offset)).width();
                if before >= usize::from(self.view_width).saturating_sub(8) {
                    // Start the page at a distant hit so horizontal scroll cannot hide the following rows.
                    let mut begin = len;
                    while begin > 0 && is_utf8_tail(bytes[begin]) {
                        begin -= 1;
                    }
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

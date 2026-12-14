use crate::i18n;
mod find;
mod search;
mod wrap;

use crate::encoding::{Encoding, Picker};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Paragraph};

use crate::folders::Location;
use crate::syntax::{Highlight, LineState, MAX_LINE_BYTES, Syntax};

const HEX_ROW: u64 = 16;
const TEXT_ROW: usize = 1024;
const TEXT_WINDOW: usize = TEXT_ROW + 4;
const MAX_ROWS: usize = 256;
const HORIZONTAL_STEP: u16 = 8;
const CONTEXT_ROWS: usize = 128;
const MAX_CHECKPOINTS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Text,
    Hex,
    Dump,
}

pub(crate) struct ViewerFile {
    archive_stamp: Option<crate::archive::Stamp>,
    location: Location,
    file: File,
    title: String,
    length: u64,
    modified: Option<SystemTime>,
    mode: Mode,
    encoding: Encoding,
    explicit_encoding: bool,
    syntax: Option<Syntax>,
}

pub(crate) struct Viewer {
    source: ViewerFile,
    offset: u64,
    columns: u16,
    dump: bool,
    wrap: bool,
    word_wrap: bool,
    bookmarks: [Option<u64>; 10],
    view_width: u16,
    rows: usize,
    checkpoints: VecDeque<(u64, ViewerSyntax)>,
    error: Option<String>,
    find: find::Find,
    picker: Option<Picker>,
}

impl ViewerFile {
    pub(crate) fn open(path: PathBuf) -> io::Result<Self> {
        require_file(&fs::metadata(&path)?)?;
        let location = Location::new(&path, None);
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)?;
        Self::from_file(file, location)
    }

    pub(crate) fn from_archive(
        archive: &crate::archive::Archive,
        member: &Path,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> io::Result<Self> {
        let location = Location::new(archive.path(), Some(member));
        let mut source = Self::from_file(archive.read(member, cancel)?, location)?;
        source.archive_stamp = Some(archive.stamp());
        Ok(source)
    }

    pub(crate) fn from_file(file: File, location: Location) -> io::Result<Self> {
        let title = location.label();
        let metadata = file.metadata()?;
        require_file(&metadata)?;
        let (encoding, mode, syntax) = detect_format(&file, &title, metadata.len(), None)?;
        let title = if title
            .chars()
            .any(|character| character.is_control() || bidi_or_unicode_break(character))
        {
            safe_text(&title)
        } else {
            title
        };
        Ok(Self {
            archive_stamp: None,
            file,
            location,
            title,
            length: metadata.len(),
            mode,
            encoding,
            explicit_encoding: false,
            syntax,
            modified: metadata.modified().ok(),
        })
    }
}

impl Viewer {
    pub(crate) fn editor_encoding(&self) -> Option<Encoding> {
        self.source
            .explicit_encoding
            .then_some(self.source.encoding)
    }

    pub(crate) fn archive_stamp(&self) -> Option<crate::archive::Stamp> {
        self.source.archive_stamp
    }

    /// An editor's atomic save replaces the directory entry while our read handle
    /// still refers to the old inode. Keep archive members pinned to their snapshot.
    pub(crate) fn resume_file(&mut self) {
        let result = (|| -> io::Result<()> {
            let (path, member) = self.location().parts();
            if member.is_some() {
                return Ok(());
            }
            let metadata = fs::metadata(path)?;
            let old = self.source.file.metadata()?;
            if (old.dev(), old.ino()) == (metadata.dev(), metadata.ino()) {
                return Ok(());
            }
            let (byte, encoding) = self.edit_position();
            let mut source = ViewerFile::open(path.into())?;
            if source.mode == Mode::Hex && self.source.explicit_encoding {
                source.explicit_encoding = true;
                (source.encoding, source.mode, source.syntax) =
                    detect_format(&source.file, &source.title, source.length, Some(encoding))?;
            }
            if self.source.mode != Mode::Text {
                source.mode = self.source.mode;
            }
            self.source = source;
            self.checkpoints.clear();
            self.find.clear_location();
            self.restore_byte(byte.min(self.source.length.saturating_sub(1)))
        })();
        self.error = result.err().map(|e| e.to_string());
    }

    pub(crate) fn location(&self) -> &Location {
        &self.source.location
    }
    pub(crate) fn new(source: ViewerFile) -> Self {
        Self {
            source,
            offset: 0,
            columns: 0,
            dump: false,
            wrap: false,
            word_wrap: false,
            bookmarks: [None; 10],
            view_width: 80,
            rows: 1,
            checkpoints: VecDeque::new(),
            error: None,
            find: find::Find::default(),
            picker: None,
        }
    }

    pub(crate) fn key(&mut self, key: impl Into<KeyEvent>) -> bool {
        let key = key.into();
        if let Some(mut picker) = self.picker.take() {
            match key.code {
                KeyCode::Enter => {
                    self.error = self
                        .select_encoding(picker.selected())
                        .err()
                        .map(|e| e.to_string());
                }
                KeyCode::Esc | KeyCode::F(10) => {}
                code => {
                    picker.navigate(code);
                    self.picker = Some(picker);
                }
            }
            return true;
        }
        if self.has_prompt() {
            self.prompt_key(key);
            return true;
        }
        if key == KeyEvent::new(KeyCode::F(8), KeyModifiers::SHIFT) {
            self.picker = Some(Picker::new(self.source.encoding));
            return true;
        }
        if self.find_key(key) || self.wrap_key(key) || self.bookmark_key(key) {
            return true;
        }
        let code = key.code;
        let result = match code {
            KeyCode::Esc | KeyCode::F(3) | KeyCode::Char('q' | 'Q') => return false,
            KeyCode::F(2) if self.source.mode != Mode::Text => {
                self.dump = self.source.mode == Mode::Hex && !self.dump;
                self.error = self
                    .show_mode(if self.dump { Mode::Dump } else { Mode::Text })
                    .err()
                    .map(|e| e.to_string());
                return true;
            }
            KeyCode::F(4) if key.modifiers == KeyModifiers::SHIFT => {
                self.dump = self.source.mode != Mode::Dump;
                self.error = self
                    .show_mode(if self.dump { Mode::Dump } else { Mode::Text })
                    .err()
                    .map(|e| e.to_string());
                return true;
            }
            KeyCode::Up => self.advance(1, true),
            KeyCode::Down => self.advance(1, false),
            KeyCode::PageUp => self.advance(self.rows, true),
            KeyCode::PageDown => self.advance(self.rows, false),
            KeyCode::Home => {
                self.offset = 0;
                self.columns = 0;
                Ok(())
            }
            KeyCode::End => self.go_to_end(),
            KeyCode::Left | KeyCode::Right if self.wrapping() || self.source.mode == Mode::Dump => {
                return true;
            }
            KeyCode::Left => {
                self.columns = self.columns.saturating_sub(HORIZONTAL_STEP);
                Ok(())
            }
            KeyCode::Right => {
                self.columns = self
                    .columns
                    .saturating_add(HORIZONTAL_STEP)
                    .min(4 * u16::try_from(TEXT_WINDOW).expect("small text window"));
                Ok(())
            }
            KeyCode::F(4) | KeyCode::Char('x' | 'X') => {
                self.error = self.toggle_mode().err().map(|e| e.to_string());
                return true;
            }
            _ => return true,
        };
        self.find.clear_location();
        self.error = result.err().map(|error| error.to_string());
        true
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame<'_>, keys: &crate::classic::KeyBar) {
        let [body, status, help] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let mode = match self.source.mode {
            Mode::Text => i18n::tr("Text viewer"),
            Mode::Hex => i18n::tr("Hex viewer"),
            Mode::Dump => i18n::tr("Dump viewer"),
        };
        let block = Block::bordered()
            .border_type(ratatui::widgets::BorderType::Double)
            .style(crate::classic::PANEL)
            .title(format!(
                " {mode}  {}  {} ",
                self.source.title,
                self.source.encoding.name()
            ));
        let inner = block.inner(body);
        self.rows = usize::from(inner.height).clamp(1, MAX_ROWS);
        let resized = self.view_width != inner.width;
        self.view_width = inner.width;
        if resized && (self.wrapping() || self.source.mode == Mode::Dump) {
            self.reflow();
        }

        let page = self.page();
        let text = match page {
            Ok(text) => text,
            Err(error) => {
                self.error = Some(error.to_string());
                Text::default()
            }
        };
        frame.render_widget(
            Paragraph::new(text).scroll((0, self.columns)).block(block),
            body,
        );
        let mut status_text = self.error.as_ref().map_or_else(
            || self.find.status(self.offset, self.source.length),
            |error| i18n::format("Read failed: {0}", &[&safe_text(error)]),
        );
        if self.wrapping() {
            status_text.push_str("  ");
            status_text.push_str(i18n::tr(if self.word_wrap {
                "Word wrap"
            } else {
                "Wrap text"
            }));
        }
        frame.render_widget(
            Paragraph::new(status_text).style(crate::classic::SELECT),
            status,
        );
        keys.draw(frame, help);
        if let Some(prompt) = &mut self.find.prompt {
            prompt.draw(frame);
        }
        if let Some(picker) = &mut self.picker {
            picker.draw(frame, "Select source encoding");
        }
    }

    fn dump_width(&self) -> u64 {
        u64::from(self.view_width.clamp(1, 1024)) * self.source.encoding.unit_width() as u64
    }

    fn advance(&mut self, count: usize, backwards: bool) -> io::Result<()> {
        for _ in 0..count {
            let next = if backwards {
                match self.source.mode {
                    Mode::Hex => self.offset.saturating_sub(HEX_ROW),
                    Mode::Dump => self.offset.saturating_sub(self.dump_width()),
                    Mode::Text => self.previous_text_offset(self.offset)?,
                }
            } else {
                match self.source.mode {
                    Mode::Hex => self.offset + HEX_ROW,
                    Mode::Dump => self.offset + self.dump_width(),
                    Mode::Text => {
                        self.offset + self.text_row(self.offset, &mut [0; TEXT_WINDOW])? as u64
                    }
                }
            };
            if next >= self.source.length || next == self.offset {
                break;
            }
            self.offset = next;
        }
        Ok(())
    }

    fn go_to_end(&mut self) -> io::Result<()> {
        self.offset = match self.source.mode {
            Mode::Hex | Mode::Dump => {
                let width = if self.source.mode == Mode::Hex {
                    HEX_ROW
                } else {
                    self.dump_width()
                };
                (self.source.length.saturating_sub(1) / width * width)
                    .saturating_sub((self.rows.saturating_sub(1) as u64) * width)
            }
            Mode::Text => {
                let mut offset = self.source.length;
                for _ in 0..self.rows {
                    offset = self.previous_text_offset(offset)?;
                    if offset == 0 {
                        break;
                    }
                }
                offset
            }
        };
        Ok(())
    }

    fn page(&mut self) -> io::Result<Text<'static>> {
        let metadata = self.source.file.metadata()?;
        let modified = metadata.modified().ok();
        if self.source.modified != modified || self.source.length != metadata.len() {
            self.source.syntax = detect_format(
                &self.source.file,
                &self.source.title,
                metadata.len(),
                Some(self.source.encoding),
            )?
            .2;
            self.checkpoints.clear();
            self.find.file_changed();
            self.source.modified = modified;
            self.source.length = metadata.len();
        }
        if self.offset >= self.source.length {
            self.go_to_end()?;
        }
        let mut state = match (self.source.mode, self.source.syntax) {
            (Mode::Text, Some(syntax)) => {
                let state = self.state_at_offset(syntax)?;
                self.checkpoint(self.offset, state.clone());
                Some(state)
            }
            _ => None,
        };
        let mut rows = Vec::with_capacity(self.rows);
        let mut offset = self.offset;
        let mut bytes = [0; TEXT_WINDOW];
        for _ in 0..self.rows {
            if offset >= self.source.length {
                break;
            }
            match self.source.mode {
                Mode::Text => {
                    let consumed = self.text_row(offset, &mut bytes)?;
                    if consumed == 0 {
                        break;
                    }
                    let raw = self.source.encoding.display(&bytes[..consumed], offset);
                    let spans = if let Some(state) = &mut state {
                        state.row(&self.source, &bytes[..consumed], offset)?
                    } else {
                        Vec::new()
                    };
                    let mut line = colored_line(&raw, &spans);
                    self.find.mark_text(
                        &mut line,
                        &bytes[..consumed],
                        offset,
                        self.source.encoding,
                    );
                    rows.push(line);
                    offset += consumed as u64;
                }
                Mode::Dump => {
                    let width = usize::try_from(self.dump_width()).expect("bounded dump row");
                    let mut buf = [0; 2052];
                    let n = read_at(&self.source.file, &mut buf[..width + 4], offset)?;
                    rows.push(
                        self.find
                            .dump_line(self.source.encoding, offset, &buf[..n], width),
                    );
                    offset += width as u64;
                }
                Mode::Hex => {
                    let length = read_at(
                        &self.source.file,
                        &mut bytes[..usize::try_from(HEX_ROW).expect("small hex row")],
                        offset,
                    )?;
                    if length == 0 {
                        break;
                    }
                    let mut text = String::new();
                    format_hex_row(&mut text, offset, &bytes[..length]);
                    let mut line = Line::raw(text);
                    self.find.mark_hex(&mut line, offset, length);
                    rows.push(line);
                    offset += length as u64;
                }
            }
        }
        if let Some(state) = state {
            self.checkpoint(offset, state);
        }
        Ok(Text::from(rows))
    }

    fn checkpoint(&mut self, offset: u64, state: ViewerSyntax) {
        if self.checkpoints.iter().any(|(at, _)| *at == offset) {
            return;
        }
        if self.checkpoints.len() == MAX_CHECKPOINTS {
            self.checkpoints.pop_front();
        }
        self.checkpoints.push_back((offset, state));
    }

    fn state_at_offset(&self, syntax: Syntax) -> io::Result<ViewerSyntax> {
        // A distant seek must never parse a multi-gigabyte file from the beginning.
        let mut offset = self.offset;
        let mut remaining = CONTEXT_ROWS;
        let mut state = loop {
            if let Some((_, state)) = self.checkpoints.iter().find(|(at, _)| *at == offset) {
                break state.clone();
            }
            if offset == 0 || remaining == 0 {
                let partial = !self.at_line_start(offset)?;
                break ViewerSyntax {
                    syntax,
                    parser: syntax.state(),
                    continuation: partial.then_some(Continuation::Plain),
                };
            }
            offset = self.previous_text_offset(offset)?;
            remaining -= 1;
        };
        let mut bytes = [0; TEXT_WINDOW];
        while offset < self.offset {
            let consumed = self.text_row(offset, &mut bytes)?;
            let consumed =
                consumed.min(usize::try_from(self.offset - offset).unwrap_or(usize::MAX));
            if consumed == 0 {
                break;
            }
            state.row(&self.source, &bytes[..consumed], offset)?;
            offset += consumed as u64;
        }
        Ok(state)
    }

    fn text_row(&self, offset: u64, window: &mut [u8; TEXT_WINDOW]) -> io::Result<usize> {
        let length = read_at(&self.source.file, window, offset)?;
        let bytes = &window[..length];
        let encoding = self.source.encoding;
        let size = encoding
            .newline_end(bytes, false)
            .unwrap_or_else(|| encoding.boundary_after(bytes, length.min(TEXT_ROW)));
        if self.wrapping() {
            self.wrapped_row(offset, &bytes[..size])
        } else {
            Ok(size)
        }
    }

    fn at_line_start(&self, offset: u64) -> io::Result<bool> {
        if offset == 0 {
            return Ok(true);
        }
        let encoding = self.source.encoding;
        let width = encoding.unit_width();
        if !offset.is_multiple_of(width as u64) {
            return Ok(false);
        }
        let mut buf = [0; 4];
        let count = read_at(
            &self.source.file,
            &mut buf[..2 * width],
            offset - width as u64,
        )?;
        Ok(encoding.newline_end(&buf[..count], false) == Some(width))
    }

    fn previous_text_offset(&self, end: u64) -> io::Result<u64> {
        if self.wrapping() {
            return self.wrapped_row_at(end.saturating_sub(1));
        }
        let encoding = self.source.encoding;
        let width = encoding.unit_width();
        let start = end
            .saturating_sub(TEXT_WINDOW as u64)
            .next_multiple_of(width as u64);
        let mut window = [0; TEXT_WINDOW];
        let length = usize::try_from(end - start).expect("bounded window");
        let count = read_at(&self.source.file, &mut window[..length], start)?;
        let bytes = &window[..count];
        if let Some(after) = encoding.line_start_at(bytes, length.saturating_sub(1)) {
            return Ok(start + after as u64);
        }
        if start == 0 {
            return Ok(0);
        }
        let boundary = encoding.boundary_before(bytes, count.saturating_sub(TEXT_ROW));
        Ok(start + boundary as u64)
    }
}

impl Encoding {
    fn unit_width(self) -> usize {
        if self.utf16() { 2 } else { 1 }
    }

    fn unit_at(self, bytes: &[u8], at: usize) -> Option<u16> {
        if self.utf16() {
            Some(self.unit([*bytes.get(at)?, *bytes.get(at + 1)?]))
        } else {
            bytes.get(at).copied().map(u16::from)
        }
    }

    // A search or jump can land inside CRLF. Both units belong to the previous line.
    fn line_start_at(self, bytes: &[u8], at: usize) -> Option<usize> {
        let width = self.unit_width();
        let mut end = at.min(bytes.len()) / width * width;
        if end >= width
            && self.unit_at(bytes, end - width) == Some(13)
            && self.unit_at(bytes, end) == Some(10)
        {
            end -= width;
        }
        self.newline_end(&bytes[..end], true)
    }

    fn newline_end(self, bytes: &[u8], backwards: bool) -> Option<usize> {
        let width = self.unit_width();
        let pos = if self.utf16() {
            let mut units = bytes.chunks_exact(2);
            let newline = |pair: &[u8]| matches!(self.unit([pair[0], pair[1]]), 10 | 13);
            if backwards {
                units.rposition(newline)
            } else {
                units.position(newline)
            }? * width
        } else if backwards {
            memchr::memrchr2(b'\r', b'\n', bytes)?
        } else {
            memchr::memchr2(b'\r', b'\n', bytes)?
        };
        let end = pos + width;
        if !backwards && self.unit_at(bytes, pos) == Some(13) {
            if self.unit_at(bytes, end) == Some(10) {
                return Some(end + width);
            }
            // Let the next row inspect a possible LF just beyond the read window.
            if end == TEXT_WINDOW && bytes.len() == TEXT_WINDOW {
                return None;
            }
        }
        Some(end)
    }

    fn boundary_before(self, bytes: &[u8], mut at: usize) -> usize {
        if at == bytes.len() {
            return at;
        }
        if self.utf16() {
            at -= at % 2;
            if at >= 2
                && at + 1 < bytes.len()
                && (0xdc00..=0xdfff).contains(&self.unit([bytes[at], bytes[at + 1]]))
                && (0xd800..=0xdbff).contains(&self.unit([bytes[at - 2], bytes[at - 1]]))
            {
                at -= 2;
            }
        } else if matches!(self, Self::Utf8 | Self::Utf8Bom) && is_utf8_tail(bytes[at]) {
            let mut first = at;
            while first > at.saturating_sub(3) && is_utf8_tail(bytes[first]) {
                first -= 1;
            }
            let width = match bytes[first] {
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => 0,
            };
            if at < first + width
                && bytes
                    .get(first..first + width)
                    .is_some_and(|ch| std::str::from_utf8(ch).is_ok())
            {
                at = first;
            }
        }
        at
    }

    fn boundary_after(self, bytes: &[u8], at: usize) -> usize {
        if self.boundary_before(bytes, at) == at {
            return at;
        }
        let mut end = at + 1;
        while end < bytes.len() && self.boundary_before(bytes, end) < at {
            end += 1;
        }
        end
    }
}

fn detect_format(
    file: &File,
    title: &str,
    length: u64,
    selected: Option<Encoding>,
) -> io::Result<(Encoding, Mode, Option<Syntax>)> {
    let mut sample = [0; TEXT_WINDOW];
    let count = read_at(file, &mut sample, 0)?;
    let bytes = &sample[..count];
    let encoding = selected.unwrap_or_else(|| Encoding::detect(bytes));
    if selected.is_none() && !encoding.utf16() && !looks_like_text(bytes, (count as u64) < length) {
        return Ok((encoding, Mode::Hex, None));
    }
    let text = encoding.display(bytes, 0);
    let first = text.lines().next().unwrap_or_default();
    Ok((
        encoding,
        Mode::Text,
        Syntax::detect(Path::new(title), first),
    ))
}

#[derive(Clone)]
struct ViewerSyntax {
    syntax: Syntax,
    parser: LineState,
    continuation: Option<Continuation>,
}

#[derive(Clone)]
enum Continuation {
    Colored {
        position: usize,
        spans: Rc<[Highlight]>,
    },
    Plain,
}

impl ViewerSyntax {
    fn row(
        &mut self,
        source: &ViewerFile,
        bytes: &[u8],
        offset: u64,
    ) -> io::Result<Vec<Highlight>> {
        let end = offset + bytes.len() as u64;
        let encoding = source.encoding;
        let complete =
            encoding.newline_end(bytes, true) == Some(bytes.len()) || end >= source.length;
        if self.continuation.is_none() {
            if complete {
                return Ok(self.parser.highlight_line(&encoding.display(bytes, offset)));
            }
            // Highlight one bounded decoded source line. Clip its spans in decoded UTF-8
            // coordinates even when the file itself uses a different encoding.
            let mut buffer = vec![0; MAX_LINE_BYTES * encoding.unit_width() + 4];
            let count = read_at(&source.file, &mut buffer, offset)?;
            let newline = encoding.newline_end(&buffer[..count], false);
            let length = newline.unwrap_or(count);
            let line = encoding.display(&buffer[..length], offset);
            self.continuation = Some(
                if (newline.is_some() || offset + count as u64 >= source.length)
                    && line.len() <= MAX_LINE_BYTES
                {
                    Continuation::Colored {
                        position: 0,
                        spans: self.parser.highlight_line(&line).into(),
                    }
                } else {
                    self.parser = self.syntax.state();
                    Continuation::Plain
                },
            );
        }
        let mut result = Vec::new();
        if let Some(Continuation::Colored { position, spans }) = &mut self.continuation {
            let first = *position;
            let last = first + encoding.display(bytes, offset).len();
            *position = last;
            let from = spans.partition_point(|span| span.range.end <= first);
            for span in spans[from..]
                .iter()
                .take_while(|span| span.range.start < last)
            {
                result.push(Highlight {
                    range: span.range.start.saturating_sub(first)
                        ..(span.range.end.min(last) - first),
                    kind: span.kind,
                });
            }
        }
        if complete {
            self.continuation = None;
        }
        Ok(result)
    }
}

fn colored_line(raw: &str, highlights: &[Highlight]) -> Line<'static> {
    let content = raw
        .strip_suffix("\r\n")
        .or_else(|| raw.strip_suffix(['\n', '\r']))
        .unwrap_or(raw);
    if highlights.is_empty() {
        return Line::raw(safe_text(content));
    }
    let mut spans = Vec::new();
    let mut end = 0;
    for highlight in highlights {
        let start = highlight.range.start.min(content.len());
        let next = highlight.range.end.min(content.len());
        if !content.is_char_boundary(start) || !content.is_char_boundary(next) {
            continue;
        }
        if start > end {
            spans.push(Span::raw(safe_text(&content[end..start])));
        }
        if start < next {
            spans.push(Span::styled(
                safe_text(&content[start..next]),
                highlight.kind.color(),
            ));
        }
        end = next;
    }
    if end < content.len() {
        spans.push(Span::raw(safe_text(&content[end..])));
    }
    Line::from(spans)
}

fn require_file(metadata: &fs::Metadata) -> io::Result<()> {
    if metadata.is_file() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            i18n::tr("F3 requires a regular file"),
        ))
    }
}

fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read_at(&mut buffer[filled..], offset + filled as u64) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

fn looks_like_text(bytes: &[u8], prefix_only: bool) -> bool {
    if let Err(error) = std::str::from_utf8(bytes)
        && (error.error_len().is_some() || !prefix_only)
    {
        return false;
    }
    !bytes
        .iter()
        .any(|&byte| byte.is_ascii_control() && !matches!(byte, b'\n' | b'\r' | b'\t'))
}

fn is_utf8_tail(byte: u8) -> bool {
    byte & 0xc0 == 0x80
}

fn bidi_or_unicode_break(character: char) -> bool {
    matches!(character, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn safe_text(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\t' => result.push_str("    "),
            character if bidi_or_unicode_break(character) => {
                result.extend(character.escape_unicode());
            }
            character if character.is_control() => result.extend(character.escape_debug()),
            character => result.push(character),
        }
    }
    result
}

fn format_hex_row(text: &mut String, offset: u64, bytes: &[u8]) {
    let _ = write!(text, "{offset:08X}  ");
    for byte in bytes {
        let _ = write!(text, "{byte:02X} ");
    }
    for _ in (bytes.len() as u64)..HEX_ROW {
        text.push_str("   ");
    }
    text.push_str(" |");
    for &byte in bytes {
        text.push(if byte.is_ascii_graphic() || byte == b' ' {
            char::from(byte)
        } else {
            '.'
        });
    }
    text.push('|');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(bytes: &[u8]) -> io::Result<Viewer> {
        named_fixture("fixture", bytes)
    }

    fn await_find(viewer: &mut Viewer) {
        let start = std::time::Instant::now();
        while viewer.has_pending() {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(5),
                "viewer search timed out"
            );
            viewer.poll();
            std::thread::yield_now();
        }
    }

    #[test]
    fn dump_keeps_unit_offsets_and_neutralizes_controls() -> io::Result<()> {
        for encoding in [Encoding::Utf8, Encoding::Utf16LeRaw, Encoding::Utf16BeRaw] {
            let mut viewer = fixture(&encoding.encode("a\nb\tc\u{1b}de雪12")?)?;
            viewer.select_encoding(encoding)?;
            viewer.view_width = 8;
            viewer.rows = 2;
            viewer.key(KeyEvent::new(KeyCode::F(4), KeyModifiers::SHIFT));
            assert_eq!(viewer.page()?.lines[0].to_string(), "a·b·c·de");
            viewer.key(KeyCode::Down);
            let pos = 8 * encoding.unit_width() as u64;
            assert_eq!(viewer.offset, pos);
            viewer.key(KeyCode::F(4));
            assert_eq!(viewer.edit_position().0, pos);
            viewer.key(KeyCode::F(4));
            assert_eq!(viewer.source.mode, Mode::Dump);
            assert_eq!(viewer.edit_position().0, pos);
            viewer.key(KeyCode::F(2));
            assert_eq!(viewer.source.mode, Mode::Text);
        }
        Ok(())
    }

    #[test]
    fn wrap_tracks_cells_raw_offsets_and_reverse_navigation() -> io::Result<()> {
        for encoding in [Encoding::Utf8, Encoding::Utf16Be, Encoding::Windows1251] {
            let unit = if encoding == Encoding::Windows1251 {
                "Ж"
            } else {
                "雪"
            };
            let line = format!("ab {unit}{unit} {}\r\n", "w ".repeat(930));
            let mut raw = encoding.bom().to_owned();
            raw.extend_from_slice(&encoding.encode(&line)?);
            let mut viewer = fixture(&raw)?;
            viewer.select_encoding(encoding)?;
            viewer.view_width = 19;
            viewer.key(KeyEvent::new(KeyCode::F(2), KeyModifiers::SHIFT));
            let mut offsets = vec![0];
            loop {
                let before = viewer.offset;
                let page = viewer.page()?;
                assert!(page.lines[0].width() <= usize::from(viewer.view_width));
                viewer.key(KeyCode::Down);
                if before == viewer.offset {
                    break;
                }
                offsets.push(viewer.offset);
            }
            for &offset in offsets.iter().rev().skip(1) {
                viewer.key(KeyCode::Up);
                assert_eq!(viewer.offset, offset, "{encoding:?}");
            }
            assert_eq!(viewer.offset, 0);
        }
        Ok(())
    }

    #[test]
    fn raw_find_accepts_unaligned_utf16_bytes_and_bookmarks_exact_target() -> io::Result<()> {
        let mut viewer = fixture(b"\xff\xfeA\x00B\x00C\x00")?;
        viewer.key(KeyCode::F(7));
        viewer.key(KeyCode::F(4));
        viewer.paste("00 4");
        viewer.key(KeyCode::Enter);
        assert!(viewer.has_prompt());
        viewer.paste("2");
        viewer.key(KeyCode::Enter);
        await_find(&mut viewer);
        assert_eq!(viewer.edit_position(), (3, Encoding::Utf16Le));
        viewer.key(KeyEvent::new(
            KeyCode::Char('3'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        viewer.key(KeyCode::End);
        viewer.key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::CONTROL));
        assert_eq!(viewer.edit_position().0, 3);
        viewer.key(KeyCode::F(4));
        assert_eq!(marked_text(&mut viewer)?, "00");
        Ok(())
    }

    #[test]
    fn suspended_viewer_reopens_replaced_local_file_and_retains_bookmarks() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("file.txt");
        fs::write(&path, "one\ntwo\nthree")?;
        let mut viewer = Viewer::new(ViewerFile::open(path.clone())?);
        viewer.key(KeyCode::Down);
        viewer.key(KeyEvent::new(
            KeyCode::Char('1'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        let next = temp.path().join("replacement");
        fs::write(&next, "one\nnew contents")?;
        fs::rename(next, &path)?;
        viewer.resume_file();
        assert_eq!(viewer.page()?.to_string(), "new contents");
        assert_eq!(viewer.edit_position().0, 4);
        viewer.key(KeyCode::Home);
        viewer.key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::CONTROL));
        assert_eq!(viewer.edit_position().0, 4);
        fs::remove_file(path)?;
        viewer.resume_file();
        assert!(viewer.error.is_some());
        assert_eq!(viewer.page()?.to_string(), "new contents");
        Ok(())
    }

    #[test]
    fn viewer_repeats_overlapping_hits_and_marks_exact_text_or_hex() -> io::Result<()> {
        let mut viewer = fixture("一\taaa snow".as_bytes())?;
        viewer.key(KeyCode::F(7));
        viewer.paste("aa");
        viewer.key(KeyCode::Enter);
        await_find(&mut viewer);
        let check = |viewer: &mut Viewer, offset, shown: &str| -> io::Result<()> {
            assert!(
                viewer
                    .find
                    .status(viewer.offset, viewer.source.length)
                    .starts_with(&format!("Match at byte {offset} "))
            );
            let page = viewer.page()?;
            let mark = page.lines[0]
                .spans
                .iter()
                .find(|span| span.style.bg == Some(ratatui::style::Color::Yellow))
                .unwrap();
            assert_eq!(mark.content, shown);
            Ok(())
        };
        check(&mut viewer, 4, "aa")?;
        viewer.key(KeyEvent::new(KeyCode::F(7), KeyModifiers::SHIFT));
        await_find(&mut viewer);
        check(&mut viewer, 5, "aa")?;
        viewer.key(KeyEvent::new(KeyCode::F(7), KeyModifiers::ALT));
        await_find(&mut viewer);
        check(&mut viewer, 4, "aa")?;
        viewer.key(KeyCode::F(4));
        check(&mut viewer, 4, "61 61")?;
        viewer.key(KeyCode::F(4));
        check(&mut viewer, 4, "aa")?;
        Ok(())
    }

    fn marked_text(viewer: &mut Viewer) -> io::Result<String> {
        Ok(viewer
            .page()?
            .lines
            .iter()
            .flat_map(|line| &line.spans)
            .filter(|span| span.style.bg == Some(ratatui::style::Color::Yellow))
            .map(|span| span.content.as_ref())
            .collect())
    }

    #[test]
    fn legacy_archive_member_switches_encoding_without_changing_bytes() -> io::Result<()> {
        let raw = Encoding::Cp866.encode("/* Жук */\nint x;")?;
        let mut viewer = named_fixture("bundle.zip!/source.c", &raw)?;
        assert_eq!(viewer.source.mode, Mode::Hex);
        let picker = KeyEvent::new(KeyCode::F(8), KeyModifiers::SHIFT);
        viewer.key(picker);
        viewer.key(KeyCode::Down);
        viewer.key(KeyCode::Esc);
        assert_eq!(viewer.source.mode, Mode::Hex);

        viewer.key(picker);
        for _ in 0..5 {
            viewer.key(KeyCode::Down);
        }
        viewer.key(KeyCode::Enter);
        assert_eq!(viewer.source.encoding, Encoding::Cp866);
        let line = viewer.page()?;
        assert_eq!(line.to_string(), "/* Жук */");
        let comment = Some(crate::syntax::HighlightKind::Comment.color());
        assert!(line.lines[0].spans.iter().any(|s| s.style.fg == comment));

        viewer.key(KeyCode::F(7));
        viewer.paste("Жук");
        viewer.key(KeyCode::Enter);
        await_find(&mut viewer);
        assert_eq!(marked_text(&mut viewer)?, "Жук");
        assert!(
            viewer
                .find
                .status(viewer.offset, viewer.source.length)
                .starts_with("Match at byte 3 ")
        );
        viewer.key(KeyCode::F(4));
        assert_eq!(marked_text(&mut viewer)?, "86 E3 AA");
        viewer.key(picker);
        viewer.key(KeyCode::Up);
        viewer.key(KeyCode::Enter);
        assert_eq!(viewer.source.encoding, Encoding::Windows1251);
        assert!(
            viewer
                .find
                .status(viewer.offset, viewer.source.length)
                .starts_with("Byte 3 ")
        );
        let mut observed = vec![0; raw.len()];
        read_at(&viewer.source.file, &mut observed, 0)?;
        assert_eq!(observed, raw.as_ref());
        Ok(())
    }

    #[test]
    fn utf16_uses_aligned_lines_search_spans_and_byte_targets() -> io::Result<()> {
        for enc in [Encoding::Utf16Le, Encoding::Utf16Be] {
            // U+0A41 contains a newline byte. A false UTF-16 "A" occurs between units
            // in either endian representation of U+4100 followed by U+0000.
            let text = "👋ੁu\r\n䄀\0αA🦀B\n";
            let mut raw = enc.bom().to_vec();
            raw.extend_from_slice(&enc.encode(text)?);
            let mut viewer = fixture(&raw)?;
            viewer.rows = 2;
            assert_eq!(viewer.source.encoding, enc);
            assert_eq!(viewer.page()?.to_string(), "👋ੁu\n䄀\\0αA🦀B");
            viewer.key(KeyCode::Down);
            let second = 2 + enc.encode("👋ੁu\r\n")?.len() as u64;
            assert_eq!(viewer.offset, second);
            viewer.key(KeyCode::F(4));
            assert!(
                viewer
                    .find
                    .status(viewer.offset, viewer.source.length)
                    .starts_with(&format!("Byte {second} "))
            );
            viewer.key(KeyCode::F(4));
            assert_eq!(viewer.offset, second);
            viewer.key(KeyCode::Up);
            assert_eq!(viewer.offset, 0);

            viewer.key(KeyCode::F(7));
            viewer.paste("A");
            viewer.key(KeyCode::Enter);
            await_find(&mut viewer);
            let actual = second + 6;
            assert!(
                viewer
                    .find
                    .status(viewer.offset, viewer.source.length)
                    .starts_with(&format!("Match at byte {actual} "))
            );
            assert_eq!(marked_text(&mut viewer)?, "A");
            viewer.key(KeyEvent::new(KeyCode::F(7), KeyModifiers::ALT));
            await_find(&mut viewer);
            assert_eq!(marked_text(&mut viewer)?, "A");
            viewer.key(KeyCode::F(4));
            assert_eq!(
                marked_text(&mut viewer)?,
                if enc == Encoding::Utf16Le {
                    "41 00"
                } else {
                    "00 41"
                }
            );
            viewer.key(KeyCode::F(4));
            viewer.key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL));
            viewer.paste(&(actual + 5).to_string()); // Last byte of the crab's low surrogate.
            viewer.key(KeyCode::Enter);
            assert_eq!(marked_text(&mut viewer)?, "🦀");
        }
        Ok(())
    }

    #[test]
    fn utf16_display_row_keeps_surrogate_pairs_and_color_continuations() -> io::Result<()> {
        let text = format!("/*{}🦀 still a comment */\n", "д".repeat(TEXT_ROW / 2 - 4));
        let enc = Encoding::Utf16Be;
        let mut raw = enc.bom().to_vec();
        raw.extend_from_slice(&enc.encode(&text)?);
        let mut viewer = named_fixture("long.c", &raw)?;
        let first = viewer.page()?;
        assert!(first.to_string().ends_with("🦀"));
        viewer.key(KeyCode::Down);
        let next = viewer.page()?;
        assert_eq!(next.to_string(), " still a comment */");
        assert!(
            next.lines[0]
                .spans
                .iter()
                .all(|s| s.style.fg == Some(crate::syntax::HighlightKind::Comment.color()))
        );
        Ok(())
    }

    #[test]
    fn seeks_beyond_four_gib_and_validates_offsets_without_moving() -> io::Result<()> {
        let file = tempfile::tempfile()?;
        let at = (1u64 << 32) + 999;
        file.write_all_at(&vec![b'a'; TEXT_WINDOW], 0)?;
        file.write_all_at("🦀marker end".as_bytes(), at)?;
        let mut viewer = Viewer::new(ViewerFile::from_file(
            file,
            Location::new(Path::new("big.log"), None),
        )?);
        let goto = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
        viewer.key(goto);
        viewer.paste("0xFFFFffffFFFFffff");
        viewer.key(KeyCode::Enter);
        assert!(viewer.has_prompt());
        assert_eq!(viewer.offset, 0);
        viewer.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        viewer.paste(&format!("0x{at:x}"));
        viewer.key(KeyCode::Enter);
        assert_eq!(viewer.offset, at);
        assert_eq!(viewer.page()?.to_string(), "🦀marker end");
        viewer.key(KeyCode::F(7));
        viewer.paste("marker");
        viewer.key(KeyCode::Enter);
        await_find(&mut viewer);
        assert!(
            viewer
                .find
                .status(viewer.offset, viewer.source.length)
                .starts_with(&format!("Match at byte {} ", at + 4))
        );
        viewer.key(KeyCode::Home);
        viewer.key(KeyEvent::new(KeyCode::F(7), KeyModifiers::SHIFT));
        assert!(viewer.has_pending());
        assert!(viewer.key(KeyCode::Esc));
        assert!(!viewer.has_pending());
        assert_eq!(viewer.offset, 0);
        Ok(())
    }

    fn named_fixture(title: &str, bytes: &[u8]) -> io::Result<Viewer> {
        let file = tempfile::tempfile()?;
        file.write_all_at(bytes, 0)?;
        ViewerFile::from_file(file, Location::new(Path::new(title), None)).map(Viewer::new)
    }

    #[test]
    fn mixed_line_endings_scroll_both_ways_in_text_and_wrap_modes() -> io::Result<()> {
        for enc in [Encoding::Utf8, Encoding::Utf16Le, Encoding::Utf16Be] {
            let mut data = enc.bom().to_vec();
            data.extend_from_slice(&enc.encode("one\rtwo\r\n三\nfour\r")?);
            for wrap in [false, true] {
                let mut viewer = fixture(&data)?;
                viewer.rows = 2;
                viewer.wrap = wrap;
                assert_eq!(viewer.page()?.to_string(), "one\ntwo");
                viewer.key(KeyCode::PageDown);
                assert_eq!(viewer.page()?.to_string(), "三\nfour");
                viewer.key(KeyCode::PageUp);
                assert_eq!(viewer.page()?.to_string(), "one\ntwo");
                viewer.key(KeyCode::End);
                assert_eq!(viewer.page()?.to_string(), "三\nfour");
            }
        }
        Ok(())
    }

    #[test]
    fn text_scrolls_by_lines_and_to_a_final_page() -> io::Result<()> {
        let mut viewer = fixture("one\r\ntwo\n三\nfour\n".as_bytes())?;
        viewer.rows = 2;
        assert_eq!(viewer.source.mode, Mode::Text);
        assert_eq!(viewer.page()?.to_string(), "one\ntwo");
        viewer.key(KeyCode::PageDown);
        assert_eq!(viewer.page()?.to_string(), "三\nfour");
        viewer.key(KeyCode::PageUp);
        assert_eq!(viewer.page()?.to_string(), "one\ntwo");
        viewer.key(KeyCode::End);
        assert_eq!(viewer.page()?.to_string(), "三\nfour");
        Ok(())
    }

    #[test]
    fn binary_mode_toggles_and_forced_text_escapes_controls() -> io::Result<()> {
        let mut viewer = named_fixture("binary.py", b"\0\x1b\xffA")?;
        assert_eq!(viewer.source.mode, Mode::Hex);
        assert!(viewer.source.syntax.is_none());
        assert!(viewer.page()?.to_string().contains("00000000  00 1B FF 41"));
        viewer.key(KeyCode::F(4));
        assert_eq!(viewer.page()?.to_string(), "\\0\\u{1b}�A");
        assert!(!viewer.key(KeyCode::F(3)));
        Ok(())
    }

    #[test]
    fn long_lines_keep_complete_utf8_characters() -> io::Result<()> {
        let input = format!("{}🦀end\n", "a".repeat(TEXT_ROW - 1));
        let mut viewer = fixture(input.as_bytes())?;
        assert!(viewer.page()?.to_string().ends_with("🦀"));
        viewer.key(KeyCode::Down);
        assert_eq!(viewer.page()?.to_string(), "end");
        viewer.key(KeyCode::Up);
        assert_eq!(viewer.offset, 0);

        let at_boundary = format!("{}\r\nend\n", "a".repeat(TEXT_ROW));
        let mut viewer = fixture(at_boundary.as_bytes())?;
        viewer.key(KeyCode::Down);
        assert_eq!(viewer.page()?.to_string(), "end");
        Ok(())
    }

    #[test]
    fn sparse_file_seeks_to_the_end_without_reading_the_middle() -> io::Result<()> {
        let length = 4 * 1024 * 1024 * 1024;
        let file = tempfile::tempfile()?;
        file.set_len(length)?;
        file.write_all_at(b"END", length - 3)?;
        let mut viewer = Viewer::new(ViewerFile::from_file(
            file,
            Location::new(Path::new("sparse"), None),
        )?);
        viewer.key(KeyCode::End);
        assert_eq!(viewer.offset, length - HEX_ROW);
        assert!(viewer.page()?.to_string().contains("|.............END|"));
        Ok(())
    }

    #[test]
    fn archive_source_colors_survive_scrolling_hex_toggle_and_safe_display() -> io::Result<()> {
        let source = "\u{feff}/* hello\r\n\tα\u{202e}\r\nend */\r\nint value;\r\n";
        let mut viewer = named_fixture("backup.zip!/src/input.c", source.as_bytes())?;
        viewer.key(KeyCode::Down);
        let text = viewer.page()?;
        assert_eq!(text.to_string(), "    α\\u{202e}");
        assert!(
            text.lines[0].spans.iter().all(|span| {
                span.style.fg == Some(crate::syntax::HighlightKind::Comment.color())
            })
        );
        viewer.key(KeyCode::End);
        let text = viewer.page()?;
        assert!(
            text.lines[0]
                .spans
                .iter()
                .any(|span| span.style.fg.is_some())
        );
        viewer.key(KeyCode::F(4));
        let hex = viewer.page()?;
        assert!(
            hex.lines[0]
                .spans
                .iter()
                .all(|span| span.style.fg.is_none())
        );
        viewer.key(KeyCode::F(4));
        viewer.key(KeyCode::Home);
        viewer.key(KeyCode::Down);
        assert_eq!(
            viewer.page()?.lines[0].spans[0].style.fg,
            Some(crate::syntax::HighlightKind::Comment.color())
        );
        Ok(())
    }

    #[test]
    fn distant_text_seek_colors_the_last_page_of_a_sparse_source() -> io::Result<()> {
        let file = tempfile::tempfile()?;
        let length = 4 * 1024 * 1024 * 1024;
        file.set_len(length)?;
        file.write_all_at(&vec![b' '; TEXT_WINDOW], 0)?;
        let tail = format!("{}return 5;\n", "\n".repeat(CONTEXT_ROWS + 1));
        file.write_all_at(tail.as_bytes(), length - tail.len() as u64)?;
        let mut viewer = Viewer::new(ViewerFile::from_file(
            file,
            Location::new(Path::new("source.js"), None),
        )?);
        viewer.key(KeyCode::End);
        let text = viewer.page()?;
        assert_eq!(text.to_string(), "return 5;");
        assert!(
            text.lines[0]
                .spans
                .iter()
                .any(|span| span.style.fg.is_some())
        );
        Ok(())
    }

    #[test]
    fn comment_delimiter_split_across_display_rows_keeps_its_source_color() -> io::Result<()> {
        let source = format!(
            "\u{feff}{}/* held open \ncontinued */\n",
            " ".repeat(TEXT_ROW - 4)
        );
        let mut viewer = named_fixture("split.c", source.as_bytes())?;
        let comment = Some(crate::syntax::HighlightKind::Comment.color());
        let first = viewer.page()?;
        assert_eq!(first.lines[0].spans.last().unwrap().content, "/");
        assert_eq!(first.lines[0].spans.last().unwrap().style.fg, comment);
        viewer.key(KeyCode::Down);
        let second = viewer.page()?;
        assert_eq!(second.to_string(), "* held open ");
        assert!(
            second.lines[0]
                .spans
                .iter()
                .all(|span| span.style.fg == comment)
        );
        viewer.key(KeyCode::Down);
        let third = viewer.page()?;
        assert_eq!(third.to_string(), "continued */");
        assert!(
            third.lines[0]
                .spans
                .iter()
                .all(|span| span.style.fg == comment)
        );
        Ok(())
    }

    #[test]
    fn oversized_source_lines_stay_plain_through_the_final_fragment() -> io::Result<()> {
        let source = format!(
            "/* open\n{}\nint value;\n",
            "x".repeat(MAX_LINE_BYTES + TEXT_ROW)
        );
        let mut viewer = named_fixture("large.c", source.as_bytes())?;
        viewer.key(KeyCode::Down);
        for _ in 0..9 {
            let page = viewer.page()?;
            assert!(
                page.lines[0]
                    .spans
                    .iter()
                    .all(|span| span.style.fg.is_none())
            );
            viewer.key(KeyCode::Down);
        }
        let next = viewer.page()?;
        assert_eq!(next.to_string(), "int value;");
        assert!(
            next.lines[0]
                .spans
                .iter()
                .any(|span| span.style.fg.is_some())
        );
        Ok(())
    }

    #[test]
    fn changes_to_an_open_file_invalidate_earlier_multiline_state() -> io::Result<()> {
        let mut viewer = named_fixture("input.c", b"/* start\nint value;\n")?;
        viewer.key(KeyCode::Down);
        let before = viewer.page()?;
        let comment = Some(crate::syntax::HighlightKind::Comment.color());
        assert_eq!(before.lines[0].spans[0].style.fg, comment);
        viewer.source.file.write_all_at(b"// start\n", 0)?;
        viewer
            .source
            .file
            .write_all_at(b"\n", viewer.source.length)?;
        let after = viewer.page()?;
        assert_eq!(after.to_string(), before.to_string());
        assert_ne!(after.lines[0].spans[0].style.fg, comment);
        Ok(())
    }

    #[test]
    fn non_regular_files_are_rejected() {
        let error = ViewerFile::open(PathBuf::from("/dev/null")).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}

use crate::i18n;
mod find;
mod search;

use std::borrow::Cow;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Paragraph};

use crate::panels::display_path;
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
}

pub(crate) struct ViewerFile {
    file: File,
    title: String,
    length: u64,
    modified: Option<SystemTime>,
    mode: Mode,
    syntax: Option<Syntax>,
}

pub(crate) struct Viewer {
    source: ViewerFile,
    offset: u64,
    columns: u16,
    view_width: u16,
    rows: usize,
    checkpoints: VecDeque<(u64, ViewerSyntax)>,
    error: Option<String>,
    find: find::Find,
}

impl ViewerFile {
    pub(crate) fn open(path: PathBuf) -> io::Result<Self> {
        require_file(&fs::metadata(&path)?)?;
        let title = display_path(&path);
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)?;
        Self::from_file(file, title)
    }

    pub(crate) fn from_file(file: File, title: String) -> io::Result<Self> {
        let metadata = file.metadata()?;
        require_file(&metadata)?;
        let (mode, syntax) = detect_format(&file, &title, metadata.len())?;
        let title = if title
            .chars()
            .any(|character| character.is_control() || bidi_or_unicode_break(character))
        {
            safe_text(&title)
        } else {
            title
        };
        Ok(Self {
            file,
            title,
            length: metadata.len(),
            mode,
            syntax,
            modified: metadata.modified().ok(),
        })
    }
}

impl Viewer {
    pub(crate) fn new(source: ViewerFile) -> Self {
        Self {
            source,
            offset: 0,
            columns: 0,
            view_width: 80,
            rows: 1,
            checkpoints: VecDeque::new(),
            error: None,
            find: find::Find::default(),
        }
    }

    pub(crate) fn key(&mut self, key: impl Into<KeyEvent>) -> bool {
        let key = key.into();
        if self.has_prompt() {
            self.prompt_key(key);
            return true;
        }
        if self.find_key(key) {
            return true;
        }
        let code = key.code;
        let result = match code {
            KeyCode::Esc | KeyCode::F(3) | KeyCode::Char('q' | 'Q') => return false,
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
                self.error = self
                    .toggle()
                    .and_then(|()| self.restore_target())
                    .err()
                    .map(|e| e.to_string());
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
        };
        let block = Block::bordered()
            .border_type(ratatui::widgets::BorderType::Double)
            .style(crate::classic::PANEL)
            .title(format!(" {mode}  {} ", self.source.title));
        let inner = block.inner(body);
        self.rows = usize::from(inner.height).clamp(1, MAX_ROWS);
        self.view_width = inner.width;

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
        let status_text = self.error.as_ref().map_or_else(
            || self.find.status(self.offset, self.source.length),
            |error| i18n::format("Read failed: {0}", &[&safe_text(error)]),
        );
        frame.render_widget(
            Paragraph::new(status_text).style(crate::classic::SELECT),
            status,
        );
        keys.draw(frame, help);
        if let Some(prompt) = &mut self.find.prompt {
            prompt.draw(frame);
        }
    }

    fn toggle(&mut self) -> io::Result<()> {
        self.columns = 0;
        match self.source.mode {
            Mode::Text => {
                self.source.mode = Mode::Hex;
                self.offset -= self.offset % HEX_ROW;
            }
            Mode::Hex => {
                self.source.mode = Mode::Text;
                let mut bytes = [0; 1];
                if self.offset != 0
                    && (read_at(&self.source.file, &mut bytes, self.offset - 1)? == 0
                        || bytes[0] != b'\n')
                {
                    self.offset = self.previous_text_offset(self.offset)?;
                }
            }
        }
        Ok(())
    }

    fn advance(&mut self, count: usize, backwards: bool) -> io::Result<()> {
        for _ in 0..count {
            let next = if backwards {
                match self.source.mode {
                    Mode::Hex => self.offset.saturating_sub(HEX_ROW),
                    Mode::Text => self.previous_text_offset(self.offset)?,
                }
            } else {
                match self.source.mode {
                    Mode::Hex => self.offset + HEX_ROW,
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
            Mode::Hex => (self.source.length.saturating_sub(1) / HEX_ROW * HEX_ROW)
                .saturating_sub((self.rows.saturating_sub(1) as u64) * HEX_ROW),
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
            self.source.syntax =
                detect_format(&self.source.file, &self.source.title, metadata.len())?.1;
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
                    let raw = source_line(&bytes[..consumed], offset);
                    let spans = if let Some(state) = &mut state {
                        state.row(&self.source, &bytes[..consumed], offset)?
                    } else {
                        Vec::new()
                    };
                    let mut line = colored_line(&raw, &spans);
                    self.find.mark_text(&mut line, &bytes[..consumed], offset);
                    rows.push(line);
                    offset += consumed as u64;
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
                let mut previous = [0];
                let partial = offset > 0
                    && read_at(&self.source.file, &mut previous, offset - 1)? == 1
                    && previous[0] != b'\n';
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
        if let Some(newline) = window[..length].iter().position(|&byte| byte == b'\n') {
            return Ok(newline + 1);
        }
        let mut end = TEXT_ROW.min(length);
        while end < length && is_utf8_tail(window[end]) {
            end += 1;
        }
        Ok(end)
    }

    fn previous_text_offset(&self, end: u64) -> io::Result<u64> {
        let start = end.saturating_sub(TEXT_WINDOW as u64);
        let mut window = [0; TEXT_WINDOW];
        let length = usize::try_from(end - start).expect("bounded window");
        let count = read_at(&self.source.file, &mut window[..length], start)?;
        let bytes = &window[..count];
        let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        if let Some(newline) = bytes.iter().rposition(|&byte| byte == b'\n') {
            return Ok(start + (newline + 1) as u64);
        }
        if start == 0 {
            return Ok(0);
        }
        let mut boundary = count.saturating_sub(TEXT_ROW);
        while boundary > 0 && is_utf8_tail(window[boundary]) {
            boundary -= 1;
        }
        Ok(start + boundary as u64)
    }
}

fn detect_format(file: &File, title: &str, length: u64) -> io::Result<(Mode, Option<Syntax>)> {
    let mut sample = [0; TEXT_WINDOW];
    let count = read_at(file, &mut sample, 0)?;
    if !looks_like_text(&sample[..count], (count as u64) < length) {
        return Ok((Mode::Hex, None));
    }
    let text = source_line(&sample[..count], 0);
    let first = text.lines().next().unwrap_or_default();
    Ok((Mode::Text, Syntax::detect(Path::new(title), first)))
}

fn source_line(raw: &[u8], offset: u64) -> Cow<'_, str> {
    let raw = if offset == 0 {
        raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw)
    } else {
        raw
    };
    String::from_utf8_lossy(raw)
}

#[derive(Clone)]
struct ViewerSyntax {
    syntax: Syntax,
    parser: LineState,
    continuation: Option<Continuation>,
}

#[derive(Clone)]
enum Continuation {
    Colored { start: u64, spans: Rc<[Highlight]> },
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
        let complete = bytes.ends_with(b"\n") || end >= source.length;
        if self.continuation.is_none() {
            if complete {
                return Ok(self.parser.highlight_line(&source_line(bytes, offset)));
            }
            // Tokens can cross display rows. Parse one whole source line, then clip its
            // spans for each displayed fragment. Allow for a stripped UTF-8 BOM.
            let mut buffer = [0; MAX_LINE_BYTES + 4];
            let count = read_at(&source.file, &mut buffer, offset)?;
            let length = buffer[..count]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(count, |i| i + 1);
            let line = source_line(&buffer[..length], offset);
            self.continuation = Some(
                if let Cow::Borrowed(line) = line
                    && line.len() <= MAX_LINE_BYTES
                {
                    Continuation::Colored {
                        start: offset + (length - line.len()) as u64,
                        spans: self.parser.highlight_line(line).into(),
                    }
                } else {
                    self.parser = self.syntax.state();
                    Continuation::Plain
                },
            );
        }
        let mut result = Vec::new();
        if let Some(Continuation::Colored { start, spans }) = &self.continuation {
            let first =
                usize::try_from(offset.saturating_sub(*start)).expect("bounded source line");
            let last = usize::try_from(end - start).expect("bounded source line");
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
        .or_else(|| raw.strip_suffix('\n'))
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

    #[test]
    fn seeks_beyond_four_gib_and_validates_offsets_without_moving() -> io::Result<()> {
        let file = tempfile::tempfile()?;
        let at = (1u64 << 32) + 999;
        file.write_all_at(&vec![b'a'; TEXT_WINDOW], 0)?;
        file.write_all_at("🦀marker end".as_bytes(), at)?;
        let mut viewer = Viewer::new(ViewerFile::from_file(file, "big.log".into())?);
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
        ViewerFile::from_file(file, title.into()).map(Viewer::new)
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
        let mut viewer = Viewer::new(ViewerFile::from_file(file, "sparse".into())?);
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
        let mut viewer = Viewer::new(ViewerFile::from_file(file, "source.js".into())?);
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

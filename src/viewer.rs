use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::PathBuf;

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::widgets::{Block, Paragraph};

use crate::panels::display_path;

const HEX_ROW: u64 = 16;
const TEXT_ROW: usize = 1024;
const TEXT_WINDOW: usize = TEXT_ROW + 4;
const MAX_ROWS: usize = 256;
const HORIZONTAL_STEP: u16 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Text,
    Hex,
}

pub(crate) struct Viewer {
    file: File,
    title: String,
    length: u64,
    offset: u64,
    columns: u16,
    rows: usize,
    mode: Mode,
    error: Option<String>,
}

impl Viewer {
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
        let mut sample = [0; TEXT_WINDOW];
        let count = read_at(&file, &mut sample, 0)?;
        let mode = if looks_like_text(&sample[..count], (count as u64) < metadata.len()) {
            Mode::Text
        } else {
            Mode::Hex
        };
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
            offset: 0,
            columns: 0,
            rows: 1,
            mode,
            error: None,
        })
    }

    pub(crate) fn key(&mut self, code: KeyCode) -> bool {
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
            KeyCode::F(4) | KeyCode::Char('x' | 'X') => self.toggle(),
            _ => return true,
        };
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
        let mode = match self.mode {
            Mode::Text => "Text",
            Mode::Hex => "Hex",
        };
        let block = Block::bordered()
            .border_type(ratatui::widgets::BorderType::Double)
            .style(crate::classic::PANEL)
            .title(format!(" {mode} viewer  {} ", self.title));
        self.rows = usize::from(block.inner(body).height).clamp(1, MAX_ROWS);

        let page = self.page();
        let text = match page {
            Ok(text) => text,
            Err(error) => {
                self.error = Some(error.to_string());
                String::new()
            }
        };
        frame.render_widget(
            Paragraph::new(text).scroll((0, self.columns)).block(block),
            body,
        );
        let status_text = self.error.as_ref().map_or_else(
            || format!("Byte {} of {}", self.offset, self.length),
            |error| format!("Read failed: {}", safe_text(error)),
        );
        frame.render_widget(
            Paragraph::new(status_text).style(crate::classic::SELECT),
            status,
        );
        keys.draw(frame, help);
    }

    fn toggle(&mut self) -> io::Result<()> {
        self.columns = 0;
        match self.mode {
            Mode::Text => {
                self.mode = Mode::Hex;
                self.offset -= self.offset % HEX_ROW;
            }
            Mode::Hex => {
                self.mode = Mode::Text;
                let mut bytes = [0; 1];
                if self.offset != 0
                    && (read_at(&self.file, &mut bytes, self.offset - 1)? == 0 || bytes[0] != b'\n')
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
                match self.mode {
                    Mode::Hex => self.offset.saturating_sub(HEX_ROW),
                    Mode::Text => self.previous_text_offset(self.offset)?,
                }
            } else {
                match self.mode {
                    Mode::Hex => self.offset + HEX_ROW,
                    Mode::Text => {
                        self.offset + self.text_row(self.offset, &mut [0; TEXT_WINDOW])?.1
                    }
                }
            };
            if next >= self.length || next == self.offset {
                break;
            }
            self.offset = next;
        }
        Ok(())
    }

    fn go_to_end(&mut self) -> io::Result<()> {
        self.offset = match self.mode {
            Mode::Hex => (self.length.saturating_sub(1) / HEX_ROW * HEX_ROW)
                .saturating_sub((self.rows.saturating_sub(1) as u64) * HEX_ROW),
            Mode::Text => {
                let mut offset = self.length;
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

    fn page(&mut self) -> io::Result<String> {
        self.length = self.file.metadata()?.len();
        if self.offset >= self.length {
            self.go_to_end()?;
        }
        let mut text = String::new();
        let mut offset = self.offset;
        let mut bytes = [0; TEXT_WINDOW];
        for _ in 0..self.rows {
            if offset >= self.length {
                break;
            }
            match self.mode {
                Mode::Text => {
                    let (length, consumed) = self.text_row(offset, &mut bytes)?;
                    if consumed == 0 {
                        break;
                    }
                    let raw = &bytes[..length];
                    let raw = if offset == 0 {
                        raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw)
                    } else {
                        raw
                    };
                    text.push_str(&safe_text(&String::from_utf8_lossy(raw)));
                    offset += consumed;
                }
                Mode::Hex => {
                    let length = read_at(
                        &self.file,
                        &mut bytes[..usize::try_from(HEX_ROW).expect("small hex row")],
                        offset,
                    )?;
                    if length == 0 {
                        break;
                    }
                    format_hex_row(&mut text, offset, &bytes[..length]);
                    offset += length as u64;
                }
            }
            text.push('\n');
        }
        Ok(text)
    }

    fn text_row(&self, offset: u64, window: &mut [u8; TEXT_WINDOW]) -> io::Result<(usize, u64)> {
        let length = read_at(&self.file, window, offset)?;
        if let Some(newline) = window[..length].iter().position(|&byte| byte == b'\n') {
            let content = if newline > 0 && window[newline - 1] == b'\r' {
                newline - 1
            } else {
                newline
            };
            return Ok((content, (newline + 1) as u64));
        }
        let mut end = TEXT_ROW.min(length);
        while end < length && is_utf8_tail(window[end]) {
            end += 1;
        }
        Ok((end, end as u64))
    }

    fn previous_text_offset(&self, end: u64) -> io::Result<u64> {
        let start = end.saturating_sub(TEXT_WINDOW as u64);
        let mut window = [0; TEXT_WINDOW];
        let length = usize::try_from(end - start).expect("bounded window");
        let count = read_at(&self.file, &mut window[..length], start)?;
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

fn require_file(metadata: &fs::Metadata) -> io::Result<()> {
    if metadata.is_file() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "F3 requires a regular file",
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
        let file = tempfile::tempfile()?;
        file.write_all_at(bytes, 0)?;
        Viewer::from_file(file, "fixture".into())
    }

    #[test]
    fn text_scrolls_by_lines_and_to_a_final_page() -> io::Result<()> {
        let mut viewer = fixture("one\r\ntwo\n三\nfour\n".as_bytes())?;
        viewer.rows = 2;
        assert_eq!(viewer.mode, Mode::Text);
        assert_eq!(viewer.page()?, "one\ntwo\n");
        viewer.key(KeyCode::PageDown);
        assert_eq!(viewer.page()?, "三\nfour\n");
        viewer.key(KeyCode::PageUp);
        assert_eq!(viewer.page()?, "one\ntwo\n");
        viewer.key(KeyCode::End);
        assert_eq!(viewer.page()?, "三\nfour\n");
        Ok(())
    }

    #[test]
    fn binary_mode_toggles_and_forced_text_escapes_controls() -> io::Result<()> {
        let mut viewer = fixture(b"\0\x1b\xffA")?;
        assert_eq!(viewer.mode, Mode::Hex);
        assert!(viewer.page()?.contains("00000000  00 1B FF 41"));
        viewer.key(KeyCode::F(4));
        assert_eq!(viewer.page()?, "\\0\\u{1b}�A\n");
        assert!(!viewer.key(KeyCode::F(3)));
        Ok(())
    }

    #[test]
    fn long_lines_keep_complete_utf8_characters() -> io::Result<()> {
        let input = format!("{}🦀end\n", "a".repeat(TEXT_ROW - 1));
        let mut viewer = fixture(input.as_bytes())?;
        assert!(viewer.page()?.ends_with("🦀\n"));
        viewer.key(KeyCode::Down);
        assert_eq!(viewer.page()?, "end\n");
        viewer.key(KeyCode::Up);
        assert_eq!(viewer.offset, 0);

        let at_boundary = format!("{}\r\nend\n", "a".repeat(TEXT_ROW));
        let mut viewer = fixture(at_boundary.as_bytes())?;
        viewer.key(KeyCode::Down);
        assert_eq!(viewer.page()?, "end\n");
        Ok(())
    }

    #[test]
    fn sparse_file_seeks_to_the_end_without_reading_the_middle() -> io::Result<()> {
        let length = 4 * 1024 * 1024 * 1024;
        let file = tempfile::tempfile()?;
        file.set_len(length)?;
        file.write_all_at(b"END", length - 3)?;
        let mut viewer = Viewer::from_file(file, "sparse".into())?;
        viewer.key(KeyCode::End);
        assert_eq!(viewer.offset, length - HEX_ROW);
        assert!(viewer.page()?.contains("|.............END|"));
        Ok(())
    }

    #[test]
    fn non_regular_files_are_rejected() {
        let error = Viewer::open(PathBuf::from("/dev/null")).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}

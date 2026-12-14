use std::{borrow::Cow, io};

use crossterm::event::KeyCode;
use ratatui::{
    Frame,
    layout::{Position, Rect},
    widgets::Paragraph,
};

use crate::{dialog_ui, i18n};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Windows1251,
    Cp866,
    Utf16LeRaw,
    Utf16BeRaw,
    Windows1252,
}

impl Encoding {
    const ALL: [Self; 9] = [
        Self::Utf8,
        Self::Utf8Bom,
        Self::Utf16Le,
        Self::Utf16Be,
        Self::Windows1251,
        Self::Cp866,
        Self::Utf16LeRaw,
        Self::Utf16BeRaw,
        Self::Windows1252,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 + BOM",
            Self::Utf16Le => "UTF-16LE + BOM",
            Self::Utf16Be => "UTF-16BE + BOM",
            Self::Utf16LeRaw => "UTF-16LE",
            Self::Utf16BeRaw => "UTF-16BE",
            Self::Windows1251 => "Windows-1251",
            Self::Cp866 => "CP866",
            Self::Windows1252 => "Windows-1252",
        }
    }

    pub(crate) fn detect(bytes: &[u8]) -> Self {
        [Self::Utf8Bom, Self::Utf16Le, Self::Utf16Be]
            .into_iter()
            .find(|e| bytes.starts_with(e.bom()))
            .unwrap_or(Self::Utf8)
    }

    pub(crate) fn guess_utf16(bytes: &[u8]) -> Option<Self> {
        let sample = &bytes[..bytes.len().min(64 * 1024)];
        if bytes.len().is_multiple_of(2) && sample.iter().any(|b| matches!(b, 0 | 4)) {
            // ASCII and Cyrillic have high bytes 00 and 04 in UTF-16. Require
            // evidence on one side of the pairs, not just a stray NUL.
            let mut high = [0usize; 2];
            for pair in sample.chunks_exact(2) {
                for i in 0..2 {
                    if matches!(pair[i], 0 | 4) && !matches!(pair[1 - i], 0 | 4) {
                        high[i] += 1;
                    }
                }
            }
            let required = (sample.len() / 2).div_ceil(3).max(2);
            if high[1] >= required && high[1] > high[0] * 2 {
                return Some(Self::Utf16LeRaw);
            }
            if high[0] >= required && high[0] > high[1] * 2 {
                return Some(Self::Utf16BeRaw);
            }
        }
        None
    }

    // F4 checks the file and Quick View checks a bounded prefix. F3 retains its hex fallback.
    pub(crate) fn guess_without_bom(bytes: &[u8]) -> Self {
        // A lone high byte could be a truncated Unicode signature.
        if bytes.len() < 2 {
            return Self::Utf8;
        }
        if let Some(encoding) = Self::guess_utf16(bytes) {
            return encoding;
        }
        let Err(error) = std::str::from_utf8(bytes) else {
            return Self::Utf8;
        };
        // Skip an arbitrarily long ASCII preamble without missing the first
        // non-UTF-8 line. The chosen decoder must still accept the entire file.
        let start = error.valid_up_to().saturating_sub(1024);
        let end = bytes.len().min(start + 64 * 1024);
        let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
        detector.feed(&bytes[start..end], end == bytes.len());
        let candidate = detector.guess(None, chardetng::Utf8Detection::Deny);
        if candidate == encoding_rs::IBM866 {
            Self::Cp866
        } else if candidate == encoding_rs::WINDOWS_1251 {
            Self::Windows1251
        } else {
            Self::Windows1252
        }
    }

    pub(crate) fn bom(self) -> &'static [u8] {
        match self {
            Self::Utf8Bom => b"\xef\xbb\xbf",
            Self::Utf16Le => b"\xff\xfe",
            Self::Utf16Be => b"\xfe\xff",
            _ => b"",
        }
    }

    pub(crate) fn utf16(self) -> bool {
        matches!(
            self,
            Self::Utf16Le | Self::Utf16Be | Self::Utf16LeRaw | Self::Utf16BeRaw
        )
    }

    pub(crate) fn unit(self, bytes: [u8; 2]) -> u16 {
        if matches!(self, Self::Utf16Be | Self::Utf16BeRaw) {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        }
    }

    fn codec(self) -> &'static encoding_rs::Encoding {
        match self {
            Self::Utf8 | Self::Utf8Bom => encoding_rs::UTF_8,
            Self::Utf16Le | Self::Utf16LeRaw => encoding_rs::UTF_16LE,
            Self::Utf16Be | Self::Utf16BeRaw => encoding_rs::UTF_16BE,
            Self::Windows1251 => encoding_rs::WINDOWS_1251,
            Self::Cp866 => encoding_rs::IBM866,
            Self::Windows1252 => encoding_rs::WINDOWS_1252,
        }
    }

    pub(crate) fn body(self, bytes: &[u8], offset: u64) -> &[u8] {
        if offset == 0 {
            bytes.strip_prefix(self.bom()).unwrap_or(bytes)
        } else {
            bytes
        }
    }

    pub(crate) fn display(self, bytes: &[u8], offset: u64) -> Cow<'_, str> {
        self.codec()
            .decode_without_bom_handling(self.body(bytes, offset))
            .0
    }

    pub(crate) fn strict(self, bytes: &[u8]) -> Option<Cow<'_, str>> {
        self.codec()
            .decode_without_bom_handling_and_without_replacement(self.body(bytes, 0))
    }

    pub(crate) fn encode(self, text: &str) -> io::Result<Cow<'_, [u8]>> {
        if self.utf16() {
            let big = matches!(self, Self::Utf16Be | Self::Utf16BeRaw);
            return Ok(text
                .encode_utf16()
                .flat_map(|u| {
                    if big {
                        u.to_be_bytes()
                    } else {
                        u.to_le_bytes()
                    }
                })
                .collect::<Vec<_>>()
                .into());
        }
        let (bytes, _, replaced) = self.codec().encode(text);
        if replaced {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                i18n::format(
                    "Some characters cannot be represented in {0}",
                    &[&self.name()],
                ),
            ));
        }
        Ok(bytes)
    }
}

pub(crate) struct Picker {
    index: usize,
    area: Rect,
    first: usize,
}

impl Picker {
    pub(crate) fn new(current: Encoding) -> Self {
        Self {
            index: Encoding::ALL
                .iter()
                .position(|e| *e == current)
                .unwrap_or(0),
            area: Rect::default(),
            first: 0,
        }
    }
    pub(crate) fn selected(&self) -> Encoding {
        Encoding::ALL[self.index]
    }
    pub(crate) fn navigate(&mut self, key: KeyCode) {
        let last = Encoding::ALL.len() - 1;
        self.index = match key {
            KeyCode::Up => self.index.saturating_sub(1),
            KeyCode::Down => (self.index + 1).min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            _ => self.index,
        };
    }
    pub(crate) fn click(&mut self, point: Position) -> bool {
        if self.area.contains(point) {
            let at = self.first + usize::from(point.y - self.area.y);
            if at < Encoding::ALL.len() {
                self.index = at;
                return true;
            }
        }
        false
    }
    pub(crate) fn draw(&mut self, frame: &mut Frame, title: &'static str) {
        self.area = dialog_ui::surface(frame, i18n::tr(title), 46, 13, dialog_ui::NORMAL);
        self.first = (self.index + 1).saturating_sub(usize::from(self.area.height));
        for (row, enc) in Encoding::ALL
            .iter()
            .skip(self.first)
            .take(usize::from(self.area.height))
            .enumerate()
        {
            let rect = Rect::new(
                self.area.x,
                self.area.y + u16::try_from(row).unwrap_or(0),
                self.area.width,
                1,
            );
            let style = if self.first + row == self.index {
                dialog_ui::LIST_CURSOR
            } else {
                dialog_ui::NORMAL
            };
            frame.render_widget(Paragraph::new(enc.name()).style(style), rect);
        }
    }
}

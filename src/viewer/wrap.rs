//! Wrap in display cells while keeping file positions in source bytes.
use std::io;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{
    Encoding, KeyCode, KeyEvent, KeyModifiers, Mode, TEXT_ROW, TEXT_WINDOW, Viewer, read_at,
    safe_text,
};

impl Viewer {
    pub(super) fn wrapping(&self) -> bool {
        self.wrap && self.source.mode == Mode::Text
    }

    pub(super) fn wrap_key(&mut self, key: KeyEvent) -> bool {
        if key.code != KeyCode::F(2) || self.source.mode != Mode::Text {
            return false;
        }
        match key.modifiers {
            KeyModifiers::NONE => self.wrap = !self.wrap,
            KeyModifiers::SHIFT => {
                self.word_wrap = !self.word_wrap;
                self.wrap = true;
            }
            _ => return false,
        }
        self.reflow();
        true
    }

    pub(super) fn reflow(&mut self) {
        let at = self.edit_position().0;
        self.columns = 0;
        self.checkpoints.clear();
        self.error = self.restore_byte(at).err().map(|e| e.to_string());
    }

    // A physical line can span gigabytes. Add a deterministic row boundary every
    // KiB within such lines so reverse scrolling and random seeks stay bounded.
    // Ordinary lines that straddle an aligned offset keep their normal wrapping.
    fn long_line_boundary(&self, block: u64) -> io::Result<Option<u64>> {
        if block == 0 {
            return Ok(Some(0));
        }
        let mut buf = [0; TEXT_WINDOW];
        let count = read_at(&self.source.file, &mut buf, block - TEXT_ROW as u64)?;
        if count < TEXT_ROW
            || self
                .source
                .encoding
                .newline_end(&buf[..TEXT_ROW], false)
                .is_some()
        {
            return Ok(None);
        }
        let end = self.source.encoding.boundary_after(&buf[..count], TEXT_ROW);
        Ok(Some(block + (end - TEXT_ROW) as u64))
    }

    pub(super) fn wrapped_row(&self, offset: u64, bytes: &[u8]) -> io::Result<usize> {
        let mut size = fit(
            self.source.encoding,
            bytes,
            offset,
            self.view_width,
            self.word_wrap,
        );
        let step = TEXT_ROW as u64;
        // A UTF-8 scalar or UTF-16 pair can extend three bytes past the nominal boundary.
        let first = offset.saturating_sub(3).next_multiple_of(step);
        for block in (first..offset + size as u64).step_by(TEXT_ROW) {
            if let Some(at) = self.long_line_boundary(block)?
                && at > offset
                && at < offset + size as u64
            {
                size = usize::try_from(at - offset).expect("one text window");
                break;
            }
        }
        Ok(size)
    }

    pub(super) fn wrapped_row_at(&self, byte: u64) -> io::Result<u64> {
        let step = TEXT_ROW as u64;
        let block = byte / step * step;
        let start = block.saturating_sub(2 * step);
        let mut buf = [0; TEXT_ROW * 3 + TEXT_WINDOW];
        let len = usize::try_from(byte - start).expect("bounded lookback");
        let count = read_at(&self.source.file, &mut buf[..len + TEXT_WINDOW], start)?;
        let encoding = self.source.encoding;
        let newline = encoding.line_start_at(&buf[..count], len);
        let mut row = newline.map_or(0, |n| start + n as u64);
        for boundary in [block, block.saturating_sub(step)] {
            if boundary <= row {
                break;
            }
            if let Some(at) = self.long_line_boundary(boundary)?
                && at <= byte
            {
                row = at;
                break;
            }
        }
        // Replay only the bounded lookback from memory, including at one-cell widths.
        row = row.max(start);
        while row < byte {
            let i = usize::try_from(row - start).expect("bounded lookback");
            if i >= count {
                break;
            }
            let bytes = &buf[i..count.min(i + TEXT_WINDOW)];
            let size = encoding
                .newline_end(bytes, false)
                .unwrap_or_else(|| encoding.boundary_after(bytes, bytes.len().min(TEXT_ROW)));
            let n = self.wrapped_row(row, &bytes[..size])? as u64;
            if n == 0 || row + n > byte {
                break;
            }
            row += n;
        }
        Ok(row)
    }
}

// Translate a decoded UTF-8 prefix back to a source byte count, including the
// actual byte length of malformed sequences represented by a replacement character.
pub(super) fn source_prefix(encoding: Encoding, bytes: &[u8], decoded: &str, used: usize) -> usize {
    let prefix = &decoded[..used];
    match encoding {
        Encoding::Utf16Le | Encoding::Utf16Be | Encoding::Utf16LeRaw | Encoding::Utf16BeRaw => {
            (2 * prefix.encode_utf16().count()).min(bytes.len())
        }
        Encoding::Windows1251 | Encoding::Cp866 | Encoding::Windows1252 => prefix.chars().count(),
        Encoding::Utf8 | Encoding::Utf8Bom => {
            let mut remaining = used;
            let mut raw = 0;
            for chunk in bytes.utf8_chunks() {
                if remaining <= chunk.valid().len() {
                    return raw + remaining;
                }
                raw += chunk.valid().len() + chunk.invalid().len();
                remaining -= chunk.valid().len() + '�'.len_utf8();
            }
            raw
        }
    }
}

fn fit(encoding: Encoding, bytes: &[u8], offset: u64, width: u16, words: bool) -> usize {
    let body = encoding.body(bytes, offset);
    let decoded = encoding.display(body, 1);
    let text = decoded
        .strip_suffix("\r\n")
        .or_else(|| decoded.strip_suffix(['\n', '\r']))
        .unwrap_or(&decoded);
    let mut cells = 0;
    let mut word_end = 0;
    for (at, cluster) in text.grapheme_indices(true) {
        let cluster_width = if cluster
            .chars()
            .any(|c| c.is_control() || super::bidi_or_unicode_break(c))
        {
            safe_text(cluster).width()
        } else {
            cluster.width()
        };
        if at > 0 && cells + cluster_width > usize::from(width.max(1)) {
            let used = if words && word_end != 0 { word_end } else { at };
            return bytes.len() - body.len() + source_prefix(encoding, body, &decoded, used);
        }
        cells += cluster_width;
        if cluster.chars().all(char::is_whitespace) {
            word_end = at + cluster.len();
        }
    }
    bytes.len()
}

impl Viewer {
    pub(crate) fn edit_position(&self) -> (u64, Encoding) {
        let byte = self.find.target_byte().unwrap_or_else(|| {
            if self.columns == 0 {
                return self.offset;
            }
            if self.source.mode == Mode::Hex {
                let address = format!("{:08X}  ", self.offset).len();
                let index = usize::from(self.columns).saturating_sub(address) / 3;
                return self.offset + (index as u64).min(super::HEX_ROW - 1);
            }
            let mut buf = [0; TEXT_WINDOW];
            let n = self.text_row(self.offset, &mut buf).unwrap_or(0);
            let length = fit(
                self.source.encoding,
                &buf[..n],
                self.offset,
                self.columns,
                false,
            );
            let enc = self.source.encoding;
            let text = enc.display(&buf[..n], self.offset);
            let body = enc.body(&buf[..n], self.offset);
            let content = text.trim_end_matches(['\r', '\n']);
            let last = n - body.len() + source_prefix(enc, body, &text, content.len());
            self.offset + length.min(last) as u64
        });
        (
            byte.min(self.source.length.saturating_sub(1)),
            self.source.encoding,
        )
    }
}

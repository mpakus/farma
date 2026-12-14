//! A column block is measured in terminal cells. Its end column survives short rows.
use super::{Editor, MAX_TEXT_BYTES, editable_char, i18n, line_end, piece};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Frame, layout::Rect};
use ropey::Rope;
use std::{cell::RefCell, ops::Range};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// Editor commands run on the single TUI thread, including after F12 switches documents.
thread_local! {
    static CLIPBOARD: RefCell<Option<String>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Point {
    row: usize,
    col: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Block {
    anchor: Point,
    caret: Point,
}

pub(crate) fn clear_block_clipboard() {
    CLIPBOARD.set(None);
}

impl Block {
    fn rows(self) -> Range<usize> {
        self.anchor.row.min(self.caret.row)..self.anchor.row.max(self.caret.row) + 1
    }

    fn cols(self) -> Range<usize> {
        self.anchor.col.min(self.caret.col)..self.anchor.col.max(self.caret.col)
    }

    pub(super) fn highlight(
        self,
        frame: &mut Frame<'_>,
        buffer: &Rope,
        area: Rect,
        top: usize,
        left: usize,
    ) {
        let cols = self.cols();
        if cols.is_empty() {
            return;
        }
        let cells = frame.buffer_mut();
        for y in area.y..area.bottom() {
            let row = top + usize::from(y - area.y);
            if !self.rows().contains(&row) {
                continue;
            }
            let origin = row_origin(buffer, row, left);
            let mut x = area.x;
            while x < area.right() {
                // A wide grapheme has one leading cell. Select it as a unit.
                let width = u16::try_from(cells[(x, y)].symbol().width())
                    .unwrap_or(1)
                    .max(1)
                    .min(area.right() - x);
                let start = origin + usize::from(x - area.x);
                if start < cols.end && start + usize::from(width) > cols.start {
                    cells.set_style(Rect::new(x, y, width, 1), super::SELECT);
                }
                x += width;
            }
        }
    }
}

pub(super) fn row_origin(buffer: &Rope, row: usize, left: usize) -> usize {
    if left == 0 {
        return 0;
    }
    let start = buffer.line_to_char(row);
    let end = (start + left).min(buffer.byte_to_char(line_end(buffer, row)));
    let text = buffer.slice(start..end).to_string();
    text.graphemes(true)
        .fold(0, |col, g| col + piece(g, col).width())
        + (start + left - end)
}

// Tabs intersected by an edge can be split into spaces. Other graphemes stay intact.
struct Region {
    bytes: Range<usize>,
    start_col: usize,
    end_col: usize,
    keep_left: usize,
    keep_right: usize,
}

fn region(text: &str, cols: Range<usize>) -> Region {
    let mut col = 0;
    let mut first = None;
    for (at, grapheme) in text.grapheme_indices(true) {
        if col >= cols.end {
            let (start, start_col, keep_left) = first.unwrap_or((at, col, 0));
            return Region {
                bytes: start..at,
                start_col,
                end_col: col,
                keep_left,
                keep_right: 0,
            };
        }
        let next = col + piece(grapheme, col).width();
        if first.is_none() && next > cols.start {
            first = Some((
                at,
                col,
                if grapheme == "\t" {
                    cols.start - col
                } else {
                    0
                },
            ));
        }
        if next > cols.end {
            let (start, start_col, keep_left) = first.unwrap_or((at, col, 0));
            let include = grapheme == "\t" || !cols.is_empty();
            return Region {
                bytes: start..if include { at + grapheme.len() } else { at },
                start_col,
                end_col: if include { next } else { col },
                keep_left,
                keep_right: if grapheme == "\t" { next - cols.end } else { 0 },
            };
        }
        col = next;
    }
    let (start, start_col, keep_left) = first.unwrap_or((text.len(), col, 0));
    Region {
        bytes: start..text.len(),
        start_col,
        end_col: col,
        keep_left,
        keep_right: 0,
    }
}

fn byte_at(text: &str, target: usize) -> usize {
    let mut col = 0;
    for (at, g) in text.grapheme_indices(true) {
        let next = col + piece(g, col).width();
        if next > target {
            return at;
        }
        col = next;
    }
    text.len()
}

impl Editor {
    fn block_position(&self) -> Point {
        let row = self.buffer.byte_to_line(self.cursor);
        let start = self.buffer.line_to_byte(row);
        let text = self.buffer.byte_slice(start..self.cursor).to_string();
        let col = text
            .graphemes(true)
            .fold(0, |col, g| col + piece(g, col).width());
        Point { row, col }
    }

    fn extend_block(&mut self, key: KeyCode) {
        let mut block = self.block.unwrap_or_else(|| {
            let here = self.block_position();
            Block {
                anchor: here,
                caret: here,
            }
        });
        let point = &mut block.caret;
        match key {
            KeyCode::Up => point.row = point.row.saturating_sub(1),
            KeyCode::Down => point.row = (point.row + 1).min(self.buffer.len_lines() - 1),
            _ => {}
        }
        let start = self.buffer.line_to_byte(point.row);
        let text = self
            .buffer
            .byte_slice(start..line_end(&self.buffer, point.row))
            .to_string();
        let mut at = byte_at(&text, point.col);
        if matches!(key, KeyCode::Left | KeyCode::Right) {
            let mut col = 0;
            for (i, g) in text.grapheme_indices(true) {
                let next = col + piece(g, col).width();
                if key == KeyCode::Left && next >= point.col {
                    (point.col, at) = (col, i);
                    break;
                }
                if key == KeyCode::Right && next > point.col {
                    (point.col, at) = (next, i + g.len());
                    break;
                }
                col = next;
            }
            if point.col > col && at == text.len() && key == KeyCode::Left {
                point.col = col;
            }
        }
        self.move_to(start + at, None);
        self.block = Some(block);
        self.typing = false;
    }

    pub(super) fn block_key(&mut self, key: KeyEvent) -> bool {
        use KeyCode::{Backspace, Char, Delete, Down, Insert, Left, Right, Tab, Up};
        use KeyModifiers as M;
        if key.modifiers == M::ALT | M::SHIFT && matches!(key.code, Left | Right | Up | Down) {
            self.extend_block(key.code);
            return true;
        }
        let cut = (key.code, key.modifiers) == (Delete, M::SHIFT)
            || matches!(key.code, Char('x' | 'X')) && key.modifiers == M::CONTROL;
        let copy = (key.code, key.modifiers) == (Insert, M::CONTROL);
        if cut || copy {
            if let Some(block) = self.block.filter(|b| !b.cols().is_empty()) {
                if let Some(text) = self.copy_block(block) {
                    CLIPBOARD.set(Some(text));
                    if cut {
                        self.replace_block(block, "");
                    } else {
                        self.status = i18n::tr("Column block copied").into();
                    }
                } else {
                    self.status = i18n::tr("Editor size limit reached.").into();
                }
            } else {
                self.typing = false;
                let mut range = self.range();
                if range.is_empty() {
                    let row = self.buffer.byte_to_line(self.cursor);
                    range = self.buffer.line_to_byte(row)..self.buffer.line_to_byte(row + 1);
                }
                match crate::clipboard::copy(&self.buffer.byte_slice(range.clone()).to_string()) {
                    Ok(_) if cut => self.edit(range, "", false),
                    Ok(message) | Err(message) => self.status = message.into(),
                }
            }
            return true;
        }
        let system = key.code == Char('v') && key.modifiers == M::CONTROL | M::ALT;
        if system
            || (key.code, key.modifiers) == (Insert, M::SHIFT)
            || matches!(key.code, Char('v' | 'V')) && key.modifiers == M::CONTROL
        {
            if system || CLIPBOARD.with_borrow(Option::is_none) {
                match crate::clipboard::paste() {
                    Ok(text) => self.paste(&text),
                    Err(message) => self.status = message.into(),
                }
                return true;
            }
            CLIPBOARD.with_borrow(|clip| {
                if let Some(text) = clip {
                    let here = self.block_position();
                    self.replace_block(
                        self.block.unwrap_or(Block {
                            anchor: here,
                            caret: here,
                        }),
                        text,
                    );
                }
            });
            return true;
        }
        if (key.code == KeyCode::Esc && self.block.is_some())
            || (matches!(key.code, Char('u' | 'U')) && key.modifiers == M::CONTROL)
        {
            self.move_to(self.cursor, None);
            return true;
        }
        let Some(block) = self.block else {
            return false;
        };
        let mut encoded = [0; 4];
        let insert = match key.code {
            Delete | Backspace if key.modifiers.is_empty() && !block.cols().is_empty() => "",
            Tab if key.modifiers.is_empty() => "\t",
            Char(ch)
                if !key.modifiers.intersects(M::CONTROL | M::ALT | M::SUPER)
                    && !ch.is_control() =>
            {
                ch.encode_utf8(&mut encoded)
            }
            _ => return false,
        };
        self.replace_block(block, insert);
        true
    }

    fn copy_block(&self, block: Block) -> Option<String> {
        let cols = block.cols();
        let mut result = String::new();
        for row in block.rows() {
            if row != block.rows().start {
                result.push('\n');
            }
            let start = self.buffer.line_to_byte(row);
            let text = self
                .buffer
                .byte_slice(start..line_end(&self.buffer, row))
                .to_string();
            let sel = region(&text, cols.clone());
            let mut col = sel.start_col;
            for g in text[sel.bytes].graphemes(true) {
                let next = col + piece(g, col).width();
                if g == "\t" {
                    let width = next.min(cols.end).saturating_sub(col.max(cols.start));
                    result.push_str(&"    "[..width]);
                } else {
                    result.push_str(g);
                }
                col = next;
            }
            let pad = cols.end.saturating_sub(sel.end_col.max(cols.start));
            if result.len() + pad > MAX_TEXT_BYTES {
                return None;
            }
            result.extend(std::iter::repeat_n(' ', pad));
        }
        Some(result)
    }

    pub(super) fn replace_block(&mut self, block: Block, input: &str) {
        if !input.chars().all(editable_char) {
            self.status = i18n::tr("The edit contains unsupported control characters.").into();
            return;
        }
        let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
        let mut inserts = normalized.split('\n');
        let count = inserts.clone().count();
        let rows = block.rows();
        let cols = block.cols();
        let height = rows.len().max(count);
        let last = (rows.start + height - 1).min(self.buffer.len_lines() - 1);
        let range = self.buffer.line_to_byte(rows.start)..line_end(&self.buffer, last);
        let mut result = String::new();
        let mut cursor = range.start;
        for index in 0..height {
            let row = rows.start + index;
            let exists = row < self.buffer.len_lines();
            if index > 0 {
                if exists {
                    let eol = line_end(&self.buffer, row - 1)..self.buffer.line_to_byte(row);
                    result.extend(self.buffer.byte_slice(eol).chars());
                } else {
                    result.push_str(self.document.newline());
                }
            }
            let text = if exists {
                self.buffer
                    .byte_slice(self.buffer.line_to_byte(row)..line_end(&self.buffer, row))
                    .to_string()
            } else {
                String::new()
            };
            let selection = if row < rows.end {
                cols.clone()
            } else {
                cols.start..cols.start
            };
            let sel = region(&text, selection);
            let add = if count == 1 {
                normalized.as_str()
            } else {
                inserts.next().unwrap_or("")
            };
            let gap = if add.is_empty() || sel.bytes.start < text.len() {
                0
            } else {
                cols.start.saturating_sub(sel.end_col)
            };
            let pad = sel.keep_left + gap;
            if result.len() + text.len() - sel.bytes.len() + pad + add.len() + sel.keep_right
                > MAX_TEXT_BYTES
            {
                self.status = i18n::tr("Editor size limit reached.").into();
                return;
            }
            result.push_str(&text[..sel.bytes.start]);
            result.extend(std::iter::repeat_n(' ', pad));
            if index == 0 {
                cursor += result.len() + add.len();
            }
            result.push_str(add);
            result.extend(std::iter::repeat_n(' ', sel.keep_right));
            result.push_str(&text[sel.bytes.end..]);
        }
        if self.buffer.len_bytes() - range.len() + result.len() > MAX_TEXT_BYTES {
            self.status = i18n::tr("Editor size limit reached.").into();
            return;
        }
        let old_cursor = self.cursor;
        let old_state = self.state;
        self.edit(range, &result, false);
        if self.state != old_state
            && let Some(edit) = self.undo.back_mut()
        {
            edit.block_cursors = Some((old_cursor, cursor));
        }
        self.move_to(cursor, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn editor(dir: &std::path::Path, name: &str, contents: &str) -> Editor {
        let path = dir.join(name);
        fs::write(&path, contents).unwrap();
        Editor::open(path).unwrap()
    }

    #[test]
    fn rectangular_cut_pastes_across_documents_and_preserves_line_endings_on_undo() {
        use KeyCode::{Delete, Down, Insert, Right};
        use KeyModifiers as M;
        let dir = tempfile::tempdir().unwrap();
        let text = "a雪b\r\n\tX\nc\r\nend";
        let mut source = editor(dir.path(), "src", text);
        source.key(Right.into());
        for key in [Right, Down, Down] {
            source.key(KeyEvent::new(key, M::ALT | M::SHIFT));
        }
        source.key(KeyEvent::new(Delete, M::SHIFT));
        assert_eq!(source.buffer.to_string(), "ab\r\n  X\nc\r\nend");
        source.undo();
        assert_eq!(source.buffer.to_string(), text);
        source.redo();
        assert_eq!(source.buffer.to_string(), "ab\r\n  X\nc\r\nend");
        assert_eq!(source.cursor, 1);

        let mut target = editor(dir.path(), "dest", "12");
        target.key(Right.into());
        target.key(KeyEvent::new(Insert, M::SHIFT));
        assert_eq!(target.buffer.to_string(), "1雪2\n   \n   ");
        target.undo();
        assert_eq!(target.buffer.to_string(), "12");
    }

    #[test]
    fn reversed_block_replacement_keeps_graphemes_and_cancel_keeps_text() {
        use KeyCode::{Down, Left, Right, Up};
        use KeyModifiers as M;
        let dir = tempfile::tempdir().unwrap();
        let text = "xz\ne\u{301}1\n雪A";
        let mut editor = editor(dir.path(), "mixed", text);
        for key in [Down, Down, Right] {
            editor.key(key.into());
        }
        for key in [Left, Up, Up] {
            editor.key(KeyEvent::new(key, M::ALT | M::SHIFT));
        }
        editor.key(KeyCode::Esc.into());
        assert!(editor.block.is_none());
        assert_eq!(editor.buffer.to_string(), text);

        for key in [Right, Right, Down, Down] {
            editor.key(KeyEvent::new(key, M::ALT | M::SHIFT));
        }
        editor.paste("Q");
        assert_eq!(editor.buffer.to_string(), "Q\nQ\nQA");
        editor.undo();
        assert_eq!(editor.buffer.to_string(), text);
    }

    #[test]
    fn highlights_display_cells_within_tabs_beyond_short_rows_and_across_wide_glyphs() {
        use ratatui::{Terminal, backend::TestBackend, widgets::Paragraph};
        let rope = Rope::from_str("雪a\n\tX\nx");
        let block = Block {
            anchor: Point { row: 0, col: 1 },
            caret: Point { row: 2, col: 3 },
        };
        let mut terminal = Terminal::new(TestBackend::new(5, 3)).unwrap();
        terminal
            .draw(|f| {
                let area = f.area();
                f.render_widget(Paragraph::new("雪a\n    X\nx"), area);
                block.highlight(f, &rope, area, 0, 0);
            })
            .unwrap();
        let cells = terminal.backend().buffer();
        for (row, selected) in [(0, 0..3), (1, 1..3), (2, 1..3)] {
            for col in 0..5 {
                if (row, col) == (0, 1) {
                    // A wide glyph is drawn once, with the style of its leading cell.
                    continue;
                }
                assert_eq!(
                    Some(cells[(col, row)].bg) == super::super::SELECT.bg,
                    selected.contains(&col),
                    "row {row}, column {col}"
                );
            }
        }
    }
}

use super::{Editor, EditorPlugins, Prompt, grapheme_boundary, line_end};
use crate::{document::MAX_TEXT_BYTES, i18n};
use regex::{Captures, Regex};
use std::{ops::Range, path::PathBuf};

pub(super) struct Query {
    regex: Regex,
    pattern: bool,
}

// Keep CRLF together and include the empty final line. Anchors refer to each
// editor line, including files that use bare CR.
fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut start = 0;
    std::iter::from_fn(move || {
        let tail = text.get(start..)?;
        let len = memchr::memchr2(b'\n', b'\r', tail.as_bytes()).unwrap_or(tail.len());
        let line = (start, &tail[..len]);
        start += len
            + if tail[len..].starts_with("\r\n") {
                2
            } else {
                1
            };
        Some(line)
    })
}

impl Query {
    pub(super) fn new(value: &str, pattern: bool) -> Result<Self, regex::Error> {
        let regex = if pattern {
            Regex::new(value)
        } else {
            Regex::new(&regex::escape(value))
        }?;
        Ok(Self { regex, pattern })
    }

    fn next<'a>(&self, text: &'a str, cursor: usize) -> Option<(usize, Captures<'a>)> {
        let mut first = None;
        for (start, line) in lines(text) {
            if cursor <= start + line.len()
                && let Some(caps) = self.regex.captures_at(line, cursor.saturating_sub(start))
            {
                return Some((start, caps));
            }
            if first.is_none() {
                first = self.regex.captures(line).map(|caps| (start, caps));
            }
        }
        first
    }

    fn replace_all(&self, text: &str, value: &str) -> Result<(String, usize), &'static str> {
        let mut result = String::new();
        let mut last = 0;
        let mut count = 0;
        for (start, line) in lines(text) {
            for caps in self.regex.captures_iter(line) {
                let at = match_range(start, &caps);
                append(&mut result, &text[last..at.start])?;
                self.expand(&caps, value, &mut result)?;
                last = at.end;
                count += 1;
            }
        }
        append(&mut result, &text[last..])?;
        Ok((result, count))
    }

    fn expand(
        &self,
        caps: &Captures<'_>,
        mut value: &str,
        out: &mut String,
    ) -> Result<(), &'static str> {
        if self.pattern {
            while let Some((literal, token)) = value.split_once('$') {
                append(out, literal)?;
                if let Some(rest) = token.strip_prefix('$') {
                    append(out, "$")?;
                    value = rest;
                } else if let Some((name, rest)) =
                    token.strip_prefix('{').and_then(|s| s.split_once('}'))
                {
                    let part = name
                        .parse()
                        .ok()
                        .and_then(|n| caps.get(n))
                        .or_else(|| caps.name(name));
                    if let Some(part) = part {
                        append(out, part.as_str())?;
                    }
                    value = rest;
                } else {
                    let end = token
                        .find(|c: char| !c.is_ascii_digit())
                        .unwrap_or(token.len());
                    if end == 0 {
                        append(out, "$")?;
                    } else if let Some(part) = token[..end].parse().ok().and_then(|n| caps.get(n)) {
                        append(out, part.as_str())?;
                    }
                    value = &token[end..];
                }
            }
        }
        append(out, value)
    }
}

fn append(out: &mut String, value: &str) -> Result<(), &'static str> {
    if out.len() + value.len() > MAX_TEXT_BYTES {
        return Err(i18n::tr("Editor size limit reached."));
    }
    out.push_str(value);
    Ok(())
}

fn match_range(start: usize, caps: &Captures<'_>) -> Range<usize> {
    let whole = caps.get(0).expect("whole match");
    start + whole.start()..start + whole.end()
}

#[derive(Clone, Copy)]
pub(super) enum LineEnding {
    Preserve,
    Lf,
    Crlf,
    Cr,
}

impl LineEnding {
    pub(super) fn next(self) -> Self {
        match self {
            Self::Preserve => Self::Lf,
            Self::Lf => Self::Crlf,
            Self::Crlf => Self::Cr,
            Self::Cr => Self::Preserve,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Preserve => i18n::tr("Preserve"),
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
            Self::Cr => "CR",
        }
    }

    fn sequence(self) -> Option<&'static str> {
        match self {
            Self::Preserve => None,
            Self::Lf => Some("\n"),
            Self::Crlf => Some("\r\n"),
            Self::Cr => Some("\r"),
        }
    }
}

impl Editor {
    pub(super) fn go_to_line(&mut self, input: &str) {
        let (line, col) = input.trim().split_once([':', ',']).unwrap_or((input, "1"));
        let positive = |s: &str| s.trim().parse::<usize>().ok()?.checked_sub(1);
        if let (Some(line), Some(col)) = (positive(line), positive(col))
            && line < self.buffer.len_lines()
        {
            self.move_to_line(line, col);
            self.status.clear();
        } else {
            self.status = i18n::tr("Enter a valid line and column starting at 1.").into();
        }
    }

    fn move_to_line(&mut self, line: usize, col: usize) {
        let start = self.buffer.line_to_char(line);
        let end = self.buffer.byte_to_char(line_end(&self.buffer, line));
        let pos = self.buffer.char_to_byte(start.saturating_add(col).min(end));
        let prev = grapheme_boundary(&self.buffer, pos, false);
        self.move_to(
            if grapheme_boundary(&self.buffer, prev, true) > pos {
                prev
            } else {
                pos
            },
            None,
        );
    }

    pub(super) fn ask_search(&mut self, replace: bool) {
        self.ask(Prompt::Search {
            replace,
            regex: self.search.as_ref().is_some_and(|q| q.pattern),
        });
    }

    pub(super) fn find_next(&mut self, repeat: bool) {
        let Some(query) = &self.search else {
            self.ask_search(false);
            return;
        };
        let text = self.buffer.to_string();
        let cursor = if repeat && self.anchor == Some(self.cursor) {
            // Zero-width matches must advance, including a final empty line at EOF.
            text[self.cursor..]
                .chars()
                .next()
                .map_or(0, |ch| self.cursor + ch.len_utf8())
        } else {
            self.cursor
        };
        if let Some((start, caps)) = query.next(&text, cursor) {
            let at = match_range(start, &caps);
            self.move_to(at.end, Some(at.start));
            self.status = i18n::tr("Match found").into();
        } else {
            self.status = i18n::tr("No match").into();
        }
    }

    pub(super) fn replace_matches(&mut self, query: Query, replacement: &str, all: bool) {
        let text = self.buffer.to_string();
        let selected = self.range();
        let change = if all {
            query
                .replace_all(&text, replacement)
                .map(|(out, n)| (0..text.len(), out, n))
        } else {
            let found = self
                .anchor
                .and_then(|_| query.next(&text, selected.start))
                .filter(|(start, caps)| match_range(*start, caps) == selected)
                .or_else(|| query.next(&text, self.cursor));
            found.map_or(Ok((0..0, String::new(), 0)), |(start, caps)| {
                let mut out = String::new();
                query.expand(&caps, replacement, &mut out)?;
                Ok((match_range(start, &caps), out, 1))
            })
        };
        self.search = Some(query);
        match change {
            Ok((_, _, 0)) => self.status = i18n::tr("No match").into(),
            Ok((range, out, count)) => {
                if text.len() - range.len() + out.len() > MAX_TEXT_BYTES {
                    self.status = i18n::tr("Editor size limit reached.").into();
                    return;
                }
                self.edit(range, &out, false);
                self.status = i18n::format("Replacements: {0}", &[&count]);
            }
            Err(msg) => self.status = msg.into(),
        }
    }

    pub(super) fn save_as(&mut self, path: PathBuf) {
        let mut text = self.buffer.to_string();
        let newline = self.save_ending.sequence();
        if let Some(seq) = newline {
            match normalize_endings(&text, seq) {
                Ok(normalized) => text = normalized,
                Err(error) => {
                    self.status = i18n::format("Save As failed: {0}", &[&error]);
                    return;
                }
            }
        }
        match self.document.save_as(path, &text, self.save_encoding) {
            Ok(()) => {
                if let Some(seq) = newline {
                    self.document.set_newline(seq);
                    if self.buffer != text.as_str() {
                        let line = self.buffer.byte_to_line(self.cursor);
                        let col =
                            self.buffer.byte_to_char(self.cursor) - self.buffer.line_to_char(line);
                        self.edit(0..self.buffer.len_bytes(), &text, false);
                        self.move_to_line(line, col);
                    }
                }
                self.plugins = EditorPlugins::new(self.document.path(), &self.buffer);
                self.saved();
            }
            Err(error) => self.status = i18n::format("Save As failed: {0}", &[&error]),
        }
    }
}

fn normalize_endings(text: &str, seq: &str) -> Result<String, &'static str> {
    let mut out = String::with_capacity(text.len());
    for (n, (_, line)) in lines(text).enumerate() {
        if n != 0 {
            append(&mut out, seq)?;
        }
        append(&mut out, line)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::fs;

    fn open(text: &str) -> (tempfile::TempDir, Editor) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes");
        fs::write(&path, text).unwrap();
        (dir, Editor::open(path).unwrap())
    }

    #[test]
    fn anchored_unicode_regex_captures_and_replace_all_undo() {
        let (_dir, mut e) = open("雪-4\r\n猫-23\ra1\n");
        let query = Query::new(r"^(?<word>\p{L}+)-(\d+)$", true).unwrap();
        e.replace_matches(query, "${word} $$ $2 [$0]", true);
        assert_eq!(e.buffer, "雪 $ 4 [雪-4]\r\n猫 $ 23 [猫-23]\ra1\n");
        e.undo();
        assert_eq!(e.buffer, "雪-4\r\n猫-23\ra1\n");
        assert!(!e.dirty());
        e.redo();
        assert!(e.dirty());

        let q = Query::new("$", true).unwrap();
        assert_eq!(
            q.replace_all("α\r\n\r", "!").unwrap(),
            ("α!\r\n!\r!".into(), 3)
        );
        let q = Query::new(".", false).unwrap();
        assert_eq!(q.replace_all("a.b", "$1").unwrap().0, "a$1b");
    }

    #[test]
    fn zero_width_search_advances_over_multibyte_text_and_wraps() {
        let (_dir, mut e) = open("あ\r\n🌕\n");
        e.search = Some(Query::new("^", true).unwrap());
        for (i, at) in [0, 5, 10, 0].into_iter().enumerate() {
            e.find_next(i != 0);
            assert_eq!(e.cursor, at);
        }
        e.go_to_line("2:2");
        assert_eq!(e.cursor, 9);
        e.go_to_line("0");
        assert_eq!(e.cursor, 9);
    }

    #[test]
    fn bulk_edit_keeps_one_undo_when_old_and_new_exceed_history_budget() {
        let text = "a".repeat(MAX_TEXT_BYTES / 2 + 1);
        let (_dir, mut e) = open(&text);
        e.replace_matches(Query::new("^a", true).unwrap(), "b", true);
        assert!(e.dirty());
        assert_eq!(e.buffer.byte(0), b'b');
        e.undo();
        assert_eq!(e.buffer, text.as_str());
        assert!(!e.dirty());
        assert!(
            normalize_endings(&(text + &"z".repeat(MAX_TEXT_BYTES / 2 - 2) + "\n"), "\r\n")
                .is_err()
        );
    }

    #[test]
    fn bounds_capture_expansion_before_editing() {
        let original = "x".repeat(100_000);
        let (_dir, mut e) = open(&original);
        e.replace_matches(Query::new("(x+)", true).unwrap(), &"$1".repeat(100), true);
        assert_eq!(e.buffer, original.as_str());
        assert!(!e.dirty());
    }

    #[test]
    fn save_as_chooses_newline_for_single_line_documents() {
        let (_dir, mut e) = open("雪");
        e.save_ending = LineEnding::Cr;
        e.save_as(PathBuf::new());
        e.key(KeyCode::End.into());
        e.paste("one");
        e.save();
        e.key(KeyCode::Enter.into());
        e.save();
        assert_eq!(fs::read(e.path()).unwrap(), "雪one\r".as_bytes());
    }

    #[test]
    fn cancelled_and_rejected_save_as_keep_mixed_endings_and_state() {
        let (dir, mut e) = open("雪\ra\r\nend\n");
        let source = e.path().to_owned();
        let original = fs::read(&source).unwrap();
        e.key(KeyEvent::new(KeyCode::F(2), KeyModifiers::SHIFT));
        e.key(KeyCode::F(6).into());
        e.key(KeyCode::Esc.into());
        assert!(!e.dirty());
        assert_eq!(fs::read(&source).unwrap(), original);
        fs::write(dir.path().join("occupied"), b"keep").unwrap();
        e.save_ending = LineEnding::Crlf;
        e.save_as("occupied".into());
        assert_eq!(e.buffer, "雪\ra\r\nend\n");
        assert_eq!(fs::read(dir.path().join("occupied")).unwrap(), b"keep");
        e.go_to_line("3:2");
        e.save_as("converted".into());
        assert_eq!(fs::read_to_string(e.path()).unwrap(), "雪\r\na\r\nend\r\n");
        assert_eq!(e.buffer.byte_to_line(e.cursor), 2);
        assert!(!e.dirty());
        assert_eq!(e.document.newline(), "\r\n");
        e.undo();
        assert_eq!(e.buffer, "雪\ra\r\nend\n");
        assert!(e.dirty());
        e.save();
        assert_eq!(fs::read(e.path()).unwrap(), original);
        assert_eq!(fs::read(source).unwrap(), original);
    }
}

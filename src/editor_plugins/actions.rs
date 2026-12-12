//! Editor extensions propose a single UTF-8 range. Only the editor mutates the buffer.
use super::{Program, wire};
use crate::i18n::tr;
use serde::Deserialize;
use serde_json::json;
use std::{
    io,
    ops::Range,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Match,
    Select,
    Upper,
    Lower,
    Reflow,
    External,
}

pub(crate) fn available() -> impl Iterator<Item = (Action, &'static str)> {
    [
        (Action::Match, "Match bracket"),
        (Action::Select, "Select inside brackets"),
        (Action::Upper, "Uppercase"),
        (Action::Lower, "Lowercase"),
        (Action::Reflow, "Reflow paragraph (72 columns)"),
        (Action::External, "Run extension on selection"),
    ]
    .into_iter()
    .filter(|(a, _)| {
        *a != Action::External
            || std::env::var_os("FARMA_EDITOR_ACTION").is_some_and(|v| !v.is_empty())
    })
}

#[derive(Deserialize, Debug)]
pub(crate) struct Proposal {
    pub revision: u64,
    pub start_byte: usize,
    pub end_byte: usize,
    // Absent for a selection or cursor move.
    pub replacement: Option<String>,
}

fn pair(text: &str, cursor: usize) -> Option<(usize, usize)> {
    const OPEN: &str = "([{<«";
    const CLOSE: &str = ")]}>»";
    let (at, ch) = text[cursor..]
        .chars()
        .next()
        .filter(|c| OPEN.contains(*c) || CLOSE.contains(*c))
        .map(|c| (cursor, c))
        .or_else(|| text[..cursor].char_indices().next_back())?;
    let reverse = CLOSE.contains(ch);
    let (starts, ends) = if reverse {
        (CLOSE, OPEN)
    } else {
        (OPEN, CLOSE)
    };
    let other = ends.chars().nth(starts.chars().position(|c| c == ch)?)?;
    // Count only this pair so comparisons such as (x < y) still match.
    let mut depth = 1usize;
    let scan: Box<dyn Iterator<Item = (usize, char)> + '_> = if reverse {
        Box::new(text[..at].char_indices().rev())
    } else {
        let from = at + ch.len_utf8();
        Box::new(text[from..].char_indices().map(move |(i, c)| (i + from, c)))
    };
    for (i, c) in scan {
        if c == ch {
            depth += 1;
        } else if c == other {
            depth -= 1;
            if depth == 0 {
                return Some((at, i));
            }
        }
    }
    None
}

fn paragraph(text: &str, cursor: usize) -> Range<usize> {
    let mut start = text[..cursor].rfind(['\r', '\n']).map_or(0, |i| i + 1);
    let mut end = text[cursor..]
        .find(['\r', '\n'])
        .map_or(text.len(), |i| cursor + i);
    if text[start..end].trim().is_empty() {
        return start..end;
    }
    while start > 0 {
        let last = start
            - if text[..start].ends_with("\r\n") {
                2
            } else {
                1
            };
        let prev = text[..last].rfind(['\r', '\n']).map_or(0, |i| i + 1);
        if text[prev..last].trim().is_empty() {
            break;
        }
        start = prev;
    }
    while end < text.len() {
        let first = end
            + if text[end..].starts_with("\r\n") {
                2
            } else {
                1
            };
        let next = text[first..]
            .find(['\r', '\n'])
            .map_or(text.len(), |i| i + first);
        if text[first..next].trim().is_empty() {
            break;
        }
        end = next;
    }
    start..end
}

fn reflow(text: &str, newline: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut result = String::new();
    let mut cells = 0;
    let mut indent = "";
    for (i, line) in normalized.split('\n').enumerate() {
        if line.trim().is_empty() {
            if i > 0 {
                result.push_str(newline);
            }
            result.push_str(line);
            cells = 0;
            continue;
        }
        if cells == 0 {
            if i > 0 {
                result.push_str(newline);
            }
            indent = &line[..line.len() - line.trim_start().len()];
            if indent.len() >= 72 {
                return text.to_owned();
            }
            result.push_str(indent);
            cells = indent.width();
        }
        for word in line.split_whitespace() {
            let width = word.width();
            if cells > indent.width() {
                if cells + 1 + width > 72 {
                    result.push_str(newline);
                    result.push_str(indent);
                    cells = indent.width();
                } else {
                    result.push(' ');
                    cells += 1;
                }
            }
            if result.len() > crate::document::MAX_TEXT_BYTES {
                // The editor rejects oversized proposals. Bound indentation expansion.
                return result;
            }
            result.push_str(word);
            cells += width;
        }
    }
    result
}

pub(crate) fn propose(
    action: Action,
    text: &str,
    cursor: usize,
    mut range: Range<usize>,
    revision: u64,
    newline: &str,
) -> io::Result<Proposal> {
    let replacement = match action {
        Action::Match | Action::Select => {
            let (at, other) =
                pair(text, cursor).ok_or_else(|| io::Error::other(tr("No matching bracket.")))?;
            range = if action == Action::Match {
                other..other
            } else {
                let left = at.min(other);
                left + text[left..]
                    .chars()
                    .next()
                    .expect("opening bracket")
                    .len_utf8()..at.max(other)
            };
            None
        }
        Action::Upper | Action::Lower => {
            if range.is_empty() {
                range = super::word_range(text, cursor);
            }
            if range.is_empty() {
                return Err(io::Error::other(tr(
                    "Select text or place the cursor on a word.",
                )));
            }
            let value = &text[range.clone()];
            Some(if action == Action::Upper {
                value.to_uppercase()
            } else {
                value.to_lowercase()
            })
        }
        Action::Reflow => {
            if range.is_empty() {
                range = paragraph(text, cursor);
            }
            Some(reflow(&text[range.clone()], newline))
        }
        Action::External => unreachable!("external actions run on the worker"),
    };
    Ok(Proposal {
        revision,
        start_byte: range.start,
        end_byte: range.end,
        replacement,
    })
}

pub(crate) fn external(
    text: &str,
    range: Range<usize>,
    revision: u64,
    cancel: &AtomicBool,
) -> io::Result<Proposal> {
    let program = Program::configured("FARMA_EDITOR_ACTION")?
        .ok_or_else(|| io::Error::other(tr("Invalid editor action.")))?;
    let deadline = Instant::now() + Duration::from_secs(2);
    let stopped = || cancel.load(Ordering::Relaxed);
    let mut process = wire::Process::spawn(&program, wire::Format::Plugin)?;
    process.send(&json!({"method":"hello","major":1}), deadline, &stopped)?;
    if process.receive(deadline, &stopped)?["major"] != 1 {
        return Err(io::Error::other(tr("incompatible protocol")));
    }
    process.send(
        &json!({"method":"editor.action","revision":revision,"text":text,
        "start_byte":range.start,"end_byte":range.end}),
        deadline,
        &stopped,
    )?;
    let result: Proposal = serde_json::from_value(process.receive(deadline, &stopped)?)
        .map_err(|_| io::Error::other(tr("Invalid editor action.")))?;
    if result.revision != revision || result.start_byte < range.start || result.end_byte > range.end
    {
        return Err(io::Error::other(tr("Invalid editor action.")));
    }
    Ok(result)
}

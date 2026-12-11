//! Command-line editing uses literal shell words. Completion never evaluates shell input.
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Console, LINE_BYTES};
use crate::i18n::tr;

fn error(label: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, tr(label))
}

// Quote standalone words for /bin/sh, including apostrophes, glob characters and substitutions.
fn shell_word(word: &str) -> String {
    if !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_+./-".contains(&b))
    {
        return word.into();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

fn displayable(name: &OsStr) -> io::Result<&str> {
    name.to_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or_else(|| error("This path cannot be displayed on the command line."))
}

fn operator(ch: char) -> bool {
    matches!(ch, ';' | '|' | '&' | '<' | '>' | '(' | ')')
}

struct Word {
    start: usize,
    value: String,
    command: bool,
    quoted: bool,
}

// Decode the literal word up to the caret. Shell evaluation contexts require a full shell parser.
fn word_at(input: &str) -> io::Result<Word> {
    let mut value = String::new();
    let mut start = 0;
    let mut command = true;
    let mut quote = None;
    let mut chars = input.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        if quote == Some('\'') {
            if ch == '\'' {
                quote = None;
            } else {
                value.push(ch);
            }
        } else if ch == '\\' {
            let Some((_, next)) = chars.next() else {
                return Err(error("Finish the shell word first."));
            };
            if quote.is_some() && !matches!(next, '"' | '$' | '`' | '\\') {
                value.push('\\');
            }
            value.push(next);
        } else if ch == '`'
            || (ch == '$' && chars.peek().is_some_and(|&(_, c)| matches!(c, '(' | '{')))
        {
            return Err(error("Finish the shell word first."));
        } else if quote.is_some() {
            if ch == '"' {
                quote = None;
            } else {
                value.push(ch);
            }
        } else if matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if ch == ' ' || operator(ch) {
            if operator(ch) {
                command = matches!(ch, ';' | '|' | '&' | '(');
            } else if i > start {
                command = false;
            }
            value.clear();
            start = i + ch.len_utf8();
        } else {
            value.push(ch);
        }
    }
    Ok(Word {
        start,
        value,
        command,
        quoted: quote.is_some(),
    })
}

impl Console {
    fn replace_word(&mut self, start: usize, new: &str) -> io::Result<()> {
        let replaced = self
            .input
            .get(start..self.cursor)
            .ok_or_else(|| error("Move to the end of the word to complete it."))?;
        if self.input.len() - replaced.len() + new.len() > LINE_BYTES {
            return Err(error("The command line is too long."));
        }
        self.input.replace_range(start..self.cursor, new);
        self.cursor = start + new.len();
        self.history_pos = None;
        Ok(())
    }

    pub(crate) fn insert_paths<'a>(
        &mut self,
        paths: impl Iterator<Item = &'a OsStr>,
    ) -> io::Result<()> {
        let current = word_at(&self.input[..self.cursor])?;
        if current.quoted {
            return Err(error("Finish the shell word first."));
        }
        let mut insert = String::new();
        for path in paths {
            if !insert.is_empty() || self.cursor > current.start {
                insert.push(' ');
            }
            insert.push_str(&shell_word(displayable(path)?));
            if insert.len() + self.input.len() > LINE_BYTES {
                return Err(error("The command line is too long."));
            }
        }
        if insert.is_empty() {
            return Err(error("Select a panel entry first."));
        }
        if !self.input[self.cursor..].starts_with(' ') {
            insert.push(' ');
        }
        self.replace_word(self.cursor, &insert)
    }

    pub(super) fn completion(&self, cwd: &Path) -> io::Result<Completion> {
        if self.input[self.cursor..].starts_with(|ch: char| ch != ' ' && !operator(ch)) {
            return Err(error("Move to the end of the word to complete it."));
        }
        let word = word_at(&self.input[..self.cursor])?;
        if word.quoted && self.cursor < self.input.len() {
            return Err(error("Move to the end of the word to complete it."));
        }
        Ok(Completion {
            cwd: cwd.to_owned(),
            word,
        })
    }

    pub(crate) fn choose_completion(&mut self, start: usize, value: &str) -> io::Result<()> {
        self.replace_word(start, &shell_word(value))
    }
}

pub(super) struct Completion {
    cwd: PathBuf,
    word: Word,
}

impl Completion {
    pub(super) fn candidates(&self, cancel: &AtomicBool) -> io::Result<(usize, Vec<String>)> {
        let mut found = BTreeSet::new();
        let (folder, prefix) = self
            .word
            .value
            .rfind('/')
            .map_or(("", self.word.value.as_str()), |i| {
                self.word.value.split_at(i + 1)
            });
        let commands = self.word.command && folder.is_empty();
        let dirs = if commands {
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect()
        } else {
            vec![PathBuf::from(folder)]
        };
        for dir in dirs {
            let entries = match fs::read_dir(self.cwd.join(dir)) {
                Ok(entries) => entries,
                Err(_) if commands => continue,
                Err(e) => return Err(e),
            };
            for entry in entries {
                if cancel.load(Ordering::Relaxed) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let entry = entry?;
                let name = entry.file_name();
                let Ok(name) = displayable(&name) else {
                    continue;
                };
                if !name.starts_with(prefix) || (name.starts_with('.') && !prefix.starts_with('.'))
                {
                    continue;
                }
                if commands {
                    if entry
                        .path()
                        .metadata()
                        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                    {
                        found.insert(name.to_owned());
                    }
                } else {
                    let suffix = if entry.path().is_dir() { "/" } else { "" };
                    found.insert(format!("{folder}{name}{suffix}"));
                }
                if found.len() > 256 {
                    return Err(error("Too many completions. Type a longer prefix."));
                }
            }
        }
        Ok((self.word.start, found.into_iter().collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_words_round_trip_shell_and_reject_partial_insertions() {
        let mut console = Console::default();
        console.paste("printf '%s' ");
        let name = "a '雪' `false` $(false) *!";
        console
            .insert_paths([OsStr::new(name)].into_iter())
            .unwrap();
        assert_eq!(
            std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(&console.input)
                .output()
                .unwrap()
                .stdout,
            name.as_bytes()
        );
        let saved = console.input.clone();
        assert!(
            console
                .insert_paths([OsStr::new("abc"), OsStr::new("\n")].into_iter())
                .is_err()
        );
        assert_eq!(console.input, saved);
        console.paste("\"");
        assert!(
            console
                .insert_paths([OsStr::new(name)].into_iter())
                .is_err()
        );
    }

    #[test]
    fn completion_handles_spaces_unicode_subdirectories_and_a_suffix_at_the_caret() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("two words")).unwrap();
        fs::write(temp.path().join("two words/雪 a"), []).unwrap();
        let mut console = Console::default();
        console.paste("echo 'two words/雪");
        let (start, items) = console
            .completion(temp.path())
            .unwrap()
            .candidates(&AtomicBool::new(false))
            .unwrap();
        assert_eq!(items, ["two words/雪 a"]);
        console.paste(" extra");
        console.cursor -= " extra".len();
        console.choose_completion(start, &items[0]).unwrap();
        assert_eq!(console.input, "echo 'two words/雪 a' extra");
        assert!(word_at("cd ").unwrap().value.is_empty());
        assert!(!word_at("cd ").unwrap().command);
        assert!(word_at("true && ec").unwrap().command);
    }
}

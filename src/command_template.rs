//! Far-style meta symbols are replaced with quoted shell argument references.
//! File bytes and prompt answers travel as argv, never as shell source.
use crate::{
    App, Dialog, i18n,
    panels::{Panel, TargetScope},
};
use std::{
    collections::VecDeque,
    ffi::OsString,
    fmt::Write,
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
enum Source<'a> {
    Virtual,
    Panel(&'a Panel),
    Result {
        path: &'a Path,
        marks: Option<&'a [PathBuf]>,
    },
}

impl<'a> Source<'a> {
    fn directory(self) -> io::Result<&'a Path> {
        match self {
            Self::Virtual => Err(io::Error::other(i18n::tr(
                "This action is unavailable in the temporary panel.",
            ))),
            Self::Panel(panel) => panel.local_directory().ok_or_else(archive_error),
            Self::Result { path, .. } => Ok(path.parent().expect("absolute result path")),
        }
    }

    fn arguments(self, symbol: &str) -> io::Result<Vec<OsString>> {
        let directory = self.directory()?;
        if symbol == "!\\" {
            return Ok(vec![directory.join("").into_os_string()]);
        }
        let paths = match self {
            Self::Virtual => unreachable!("virtual directories rejected above"),
            Self::Panel(panel) => panel.sources_for(if symbol == "!&" {
                TargetScope::Selection
            } else {
                TargetScope::Cursor
            }),
            Self::Result { path, marks } if symbol == "!&" => {
                let selected = marks.ok_or_else(archive_error)?;
                if selected.is_empty() {
                    vec![path.to_owned()]
                } else {
                    selected.to_vec()
                }
            }
            Self::Result { path, .. } => vec![path.to_owned()],
        };
        if paths.is_empty() {
            return Err(io::Error::other(i18n::tr(
                "Select a panel entry for this command.",
            )));
        }
        Ok(paths
            .iter()
            .map(|path| {
                if symbol == "!&" {
                    path.strip_prefix(directory).unwrap_or(path).as_os_str()
                } else if symbol == "!`" {
                    path.extension().unwrap_or_default()
                } else {
                    path.file_name().unwrap_or_default()
                }
                .to_owned()
            })
            .collect())
    }
}

fn archive_error() -> io::Error {
    io::Error::other(i18n::tr(
        "Extract archive members before using panel substitutions.",
    ))
}

struct Prompt {
    index: usize,
    title: String,
    initial: String,
}

pub(crate) struct Prepared {
    script: String,
    arguments: Vec<OsString>,
    prompts: VecDeque<Prompt>,
    label: String,
    foreground: bool,
    directory: PathBuf,
    // Rebind only the active name and extension. Prompt answers and !& stay fixed.
    per_entry: Vec<(usize, bool)>,
    entries: Option<std::vec::IntoIter<PathBuf>>,
}

impl Prepared {
    fn new(
        template: &str,
        sources: [Source; 2],
        active: usize,
        foreground: bool,
        directory: PathBuf,
    ) -> io::Result<Self> {
        let mut command = Self {
            script: String::with_capacity(template.len()),
            label: template.to_owned(),
            per_entry: Vec::new(),
            entries: None,
            arguments: Vec::new(),
            prompts: VecDeque::new(),
            foreground,
            directory,
        };
        let mut side = active;
        let mut word_start = true;
        let mut quote = None;
        let mut rest = template;
        while let Some(ch) = rest.chars().next() {
            // Accept a token wrapped in a single pair of quotes as well as a bare token.
            if word_start && quote.is_none() {
                let quoted = matches!(ch, '"' | '\'');
                let token = if quoted { &rest[1..] } else { rest };
                if token.starts_with('!') {
                    let len = token_length(token)?;
                    let suffix = &token[len..];
                    let after = if quoted {
                        suffix.strip_prefix(ch)
                    } else {
                        Some(suffix)
                    };
                    if len != 0
                        && let Some(after) = after
                        && after.chars().next().is_none_or(boundary)
                    {
                        command.expand(&token[..len], &sources, active, &mut side)?;
                        rest = after;
                        word_start = false;
                        continue;
                    }
                }
            }
            command.script.push(ch);
            rest = &rest[ch.len_utf8()..];
            if ch == '\\' && quote != Some('\'') {
                if let Some(next) = rest.chars().next() {
                    command.script.push(next);
                    rest = &rest[next.len_utf8()..];
                }
                word_start = false;
            } else if quote == Some(ch) {
                quote = None;
                word_start = false;
            } else if quote.is_none() && matches!(ch, '\'' | '"' | '`') {
                quote = Some(ch);
                word_start = false;
            } else {
                word_start = quote.is_none() && boundary(ch);
            }
        }
        Ok(command)
    }

    fn argument(&mut self, value: OsString) {
        self.arguments.push(value);
        write!(self.script, "\"${{{}}}\"", self.arguments.len()).expect("write to string");
    }

    fn expand(
        &mut self,
        mut token: &str,
        sources: &[Source; 2],
        active: usize,
        side: &mut usize,
    ) -> io::Result<()> {
        while !token.is_empty() {
            let (symbol, rest) = token.split_at(symbol_length(token)?);
            token = rest;
            match symbol {
                "!#" => *side = active ^ 1,
                "!^" => *side = active,
                "![" => *side = 0,
                "!]" => *side = 1,
                "!!" => self.script.push('!'),
                prompt if prompt.starts_with("!?") => {
                    let (title, initial) = prompt[2..prompt.len() - 1]
                        .split_once('?')
                        .expect("validated prompt");
                    self.prompts.push_back(Prompt {
                        index: self.arguments.len(),
                        title: title.to_owned(),
                        initial: initial.to_owned(),
                    });
                    self.argument(OsString::new());
                }
                _ => {
                    if *side == active && matches!(symbol, "!.!" | "!`") {
                        self.per_entry.push((self.arguments.len(), symbol == "!`"));
                    }
                    for (index, value) in sources[*side].arguments(symbol)?.into_iter().enumerate()
                    {
                        if index > 0 {
                            self.script.push(' ');
                        }
                        self.argument(value);
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn next_entry(&mut self) -> Option<(PathBuf, &str, &[OsString])> {
        let path = self.entries.as_mut()?.next()?;
        for &(index, extension) in &self.per_entry {
            let value = if extension {
                path.extension()
            } else {
                path.file_name()
            };
            value
                .unwrap_or_default()
                .clone_into(&mut self.arguments[index]);
        }
        Some((path, &self.script, &self.arguments))
    }

    pub(crate) fn answer(&mut self, value: String) {
        let prompt = self.prompts.pop_front().expect("command parameter");
        self.arguments[prompt.index] = value.into();
    }
}

fn boundary(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, ';' | '|' | '&' | '(' | ')' | '<' | '>')
}

// Count a complete adjacent group, e.g. !#!\!.! for the full passive pathname.
fn token_length(mut text: &str) -> io::Result<usize> {
    let mut size = 0;
    while text.starts_with('!') {
        let len = symbol_length(text)?;
        if len == 0 {
            break;
        }
        size += len;
        text = &text[len..];
    }
    Ok(size)
}

fn symbol_length(text: &str) -> io::Result<usize> {
    if let Some(prompt) = text.strip_prefix("!?") {
        let error = || io::Error::other(i18n::tr("Use !?Title?default! for a command parameter."));
        let (_, remaining) = prompt.split_once('?').ok_or_else(error)?;
        let (_, tail) = remaining.split_once('!').ok_or_else(error)?;
        return Ok(text.len() - tail.len());
    }
    Ok(["!.!", "!&", "!\\", "!`", "!#", "!^", "![", "!]", "!!"]
        .into_iter()
        .find(|symbol| text.starts_with(symbol))
        .map_or(0, str::len))
}

impl App {
    pub(crate) fn ask_apply_command(&mut self) {
        if self.job.is_some() || self.opening.is_some() {
            return;
        }
        if self.console.running() {
            self.status = i18n::tr("A shell command is already running.").into();
            return;
        }
        if let Err(error) = self.command_sources()[self.active].directory() {
            self.status = error.to_string();
            return;
        }
        let paths = self.panels[self.active].sources();
        if paths.is_empty() {
            self.status = i18n::tr("Select a panel entry for this command.").into();
            return;
        }
        self.console.visible = false;
        self.dialog_state = crate::dialog_ui::State::default();
        self.dialog = Some(Dialog::Name {
            action: crate::NamedAction::ApplyCommand(paths),
            input: String::new(),
        });
    }

    pub(crate) fn apply_command(&mut self, template: &str, paths: Vec<PathBuf>) {
        if template.trim().is_empty() {
            return;
        }
        let mut sources = self.command_sources();
        sources[self.active] = Source::Result {
            path: &paths[0],
            marks: Some(&paths),
        };
        let cwd = paths[0].parent().expect("local panel entry").to_owned();
        let command =
            Prepared::new(template, sources, self.active, false, cwd).map(|mut command| {
                command.entries = Some(paths.into_iter());
                command
            });
        self.start_template(command);
    }

    pub(crate) fn run_user_command(&mut self, index: usize) {
        if let Some((_, command)) = self.profile.settings.user_menu().into_iter().nth(index) {
            let command = command.to_owned();
            self.run_command_template(&command, false);
        }
    }

    fn command_sources(&self) -> [Source<'_>; 2] {
        std::array::from_fn(|side| {
            if self.temp_panels[side].is_some() {
                Source::Virtual
            } else {
                Source::Panel(&self.panels[side])
            }
        })
    }

    pub(crate) fn run_command_template(&mut self, template: &str, foreground: bool) {
        let command = Prepared::new(
            template,
            self.command_sources(),
            self.active,
            foreground,
            self.panels[self.active].last_local_directory().into(),
        );
        self.start_template(command);
    }

    pub(crate) fn run_search_template(
        &mut self,
        template: &str,
        path: &Path,
        marks: Option<&[PathBuf]>,
    ) {
        let mut sources = self.command_sources();
        sources[self.active] = Source::Result { path, marks };
        let command = Prepared::new(
            template,
            sources,
            self.active,
            true,
            path.parent().expect("absolute result path").into(),
        );
        self.start_template(command);
    }

    fn start_template(&mut self, command: io::Result<Prepared>) {
        if self.console.running() {
            i18n::tr("A shell command is already running.").clone_into(&mut self.status);
            return;
        }
        match command {
            Ok(command) => self.continue_command(command),
            Err(error) => {
                self.status = crate::status_line(&error.to_string());
                if let Some(find) = self.find.as_mut().filter(|find| find.visible) {
                    find.ui.set_error(self.status.clone());
                }
            }
        }
    }

    pub(crate) fn continue_command(&mut self, command: Prepared) {
        if let Some(prompt) = command.prompts.front() {
            self.dialog_state = crate::dialog_ui::State::default();
            self.dialog = Some(Dialog::CommandParameter {
                title: prompt.title.clone(),
                input: prompt.initial.clone(),
                pending: command,
            });
        } else {
            self.console_panel = self.active;
            if command.entries.is_some() {
                self.console.apply(command);
                return;
            }
            self.console.run_template(
                command.script,
                command.arguments,
                &command.label,
                &command.directory,
                command.foreground,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::ffi::OsStringExt, process::Command};

    fn prepare(template: &str, path: &Path, marks: &[PathBuf]) -> io::Result<Prepared> {
        let source = Source::Result {
            path,
            marks: Some(marks),
        };
        Prepared::new(
            template,
            [source; 2],
            0,
            false,
            path.parent().unwrap().into(),
        )
    }

    #[test]
    fn shell_receives_separate_literal_values_and_raw_path_bytes() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let marked = dir
            .path()
            .join(OsString::from_vec(b"bad-\xff-'\n".to_vec()));
        let names = [marked];
        let path = dir.path().join("$(touch failed).txt");
        let mut prepared = prepare(
            r#"printf '%s\0' "!.!" !& !?Name?default! !?Second?!"#,
            &path,
            &names,
        )?;
        assert_eq!(prepared.prompts[0].initial, "default");
        prepared.answer("'; touch failed; echo '".into());
        prepared.answer(String::new());
        let output = Command::new("/bin/sh")
            .args(["-c", &prepared.script, "sh"])
            .args(prepared.arguments)
            .current_dir(dir.path())
            .output()?;
        assert!(output.status.success());
        assert_eq!(
            output.stdout,
            b"$(touch failed).txt\0bad-\xff-'\n\0'; touch failed; echo '\0\0"
        );
        assert!(!dir.path().join("failed").exists());
        Ok(())
    }

    #[test]
    fn panel_switches_full_paths_and_literal_shell_syntax() -> io::Result<()> {
        let left = Path::new("/left one/cursor.rs");
        let right = Path::new("/right/passive.txt");
        let sources = [left, right].map(|path| Source::Result {
            path,
            marks: Some(&[]),
        });
        let command = Prepared::new(
            "echo !#!\\!.! !^!` '!&' !!",
            sources,
            0,
            false,
            "/left one".into(),
        )?;
        let output = Command::new("/bin/sh")
            .args(["-c", &command.script, "sh"])
            .args(command.arguments)
            .output()?;
        assert_eq!(output.stdout, b"/right/passive.txt rs cursor.rs !\n");
        for plain in [
            "if ! true; then exit 1; fi",
            "echo 'literal !.! long'",
            "printf '%s' abc!xyz",
            r"echo \!.!",
        ] {
            assert_eq!(prepare(plain, left, &[])?.script, plain);
        }
        assert!(prepare("cat !?Broken", left, &[]).is_err());
        Ok(())
    }
}

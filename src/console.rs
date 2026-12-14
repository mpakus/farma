mod foreground;
mod panel;
mod paths;
pub(crate) use foreground::Foreground;

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::os::unix::{ffi::OsStringExt, net::UnixStream, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::prelude::{Frame, Rect};
use ratatui::widgets::Paragraph;
use rustix::process::{Pid, Signal, kill_process_group};
use tempfile::NamedTempFile;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::history::{self, Entry};
use crate::{classic::COMMAND, command_template::Prepared, i18n, panels::display_path};

const LINE_BYTES: usize = 8192;
const OUTPUT_LINES: usize = 300;

struct Job {
    child: Child,
    output: UnixStream,
    directory: PathBuf,
    final_directory: NamedTempFile,
}

impl Job {
    fn start(text: &str, directory: &Path, args: &[OsString]) -> io::Result<Self> {
        let (output, writer) = UnixStream::pair()?;
        output.set_nonblocking(true)?;
        let final_directory = NamedTempFile::new()?;
        // A separate descriptor keeps the shell's final working directory out of its output.
        let script = format!("exec 3>\"$1\" || exit 1\nshift\ntrap 'pwd -P >&3' 0\n{text}");
        let child = Command::new("/bin/sh")
            .args(["-c", &script, "sh"])
            .arg(final_directory.path())
            .args(args)
            .current_dir(directory)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(OwnedFd::from(writer.try_clone()?))
            .stderr(OwnedFd::from(writer))
            .spawn()?;
        Ok(Self {
            child,
            output,
            directory: directory.into(),
            final_directory,
        })
    }

    fn cancel(&mut self) {
        if let Ok(id) = i32::try_from(self.child.id())
            && let Some(group) = Pid::from_raw(id)
        {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }

    fn changed_directory(&self) -> Option<PathBuf> {
        let mut bytes = Vec::new();
        self.final_directory
            .as_file()
            .take(65537)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > 65536 || bytes.pop() != Some(b'\n') {
            return None;
        }
        let path = PathBuf::from(OsString::from_vec(bytes));
        (path.is_absolute() && path != self.directory && path.is_dir()).then_some(path)
    }
}

#[derive(Default)]
struct Transcript {
    lines: VecDeque<String>,
    partial: Vec<u8>,
    cut: bool,
    scroll: usize,
}

impl Transcript {
    fn line(&mut self, text: String) {
        if self.lines.len() == OUTPUT_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(text);
    }

    fn append(&mut self, bytes: &[u8]) {
        for chunk in bytes.split_inclusive(|b| *b == b'\n') {
            let end = chunk.last() == Some(&b'\n');
            let content = &chunk[..chunk.len() - usize::from(end)];
            let keep = content.len().min(LINE_BYTES - self.partial.len());
            self.partial.extend_from_slice(&content[..keep]);
            self.cut |= keep < content.len();
            if end {
                self.finish_line();
            }
        }
    }

    fn partial_text(&self) -> String {
        let mut line = String::new();
        for ch in String::from_utf8_lossy(&self.partial)
            .trim_end_matches('\r')
            .chars()
        {
            match ch {
                '\t' => line.push_str("    "),
                ch if ch.is_control() => line.extend(ch.escape_default()),
                ch => line.push(ch),
            }
        }
        if self.cut {
            line.push('…');
        }
        line
    }

    fn finish_line(&mut self) {
        self.line(self.partial_text());
        self.partial.clear();
        self.cut = false;
    }
}

struct Batch {
    command: Prepared,
    completed: usize,
    failures: usize,
    cancelled: bool,
}

#[derive(Default)]
pub(crate) struct Console {
    pub(crate) visible: bool,
    pub(crate) foreground: Option<Foreground>,
    input: String,
    cursor: usize,
    persistent: bool,
    history: Vec<Entry<String>>,
    history_pos: Option<usize>,
    draft: String,
    job: Option<Job>,
    batch: Option<Box<Batch>>,
    transcript: Transcript,
}

impl Console {
    pub(crate) fn record_report<'a>(
        &mut self,
        summary: &str,
        details: impl Iterator<Item = &'a String>,
    ) {
        self.transcript.line(summary.to_owned());
        for line in details {
            self.transcript.line(crate::status_line(line));
        }
        self.transcript.scroll = 0;
    }

    pub(crate) fn running(&self) -> bool {
        self.job.is_some()
    }

    pub(crate) fn command_text(&self) -> &str {
        &self.input
    }

    pub(crate) fn editing(&self) -> bool {
        !self.input.is_empty()
    }

    pub(crate) fn paste(&mut self, text: &str) {
        for ch in text.chars() {
            if self.input.len() + ch.len_utf8() > LINE_BYTES {
                break;
            }
            let ch = match ch {
                '\r' | '\n' | '\t' => ' ',
                ch if ch.is_control() => continue,
                ch => ch,
            };
            self.input.insert(self.cursor, ch);
            self.cursor += ch.len_utf8();
        }
    }

    pub(crate) fn persist_history(&mut self, enabled: bool) {
        self.persistent = enabled;
    }

    pub(crate) fn reload_history(&mut self) -> io::Result<()> {
        if self.persistent {
            self.history = crate::screens::Histories::commands()?;
            self.history_pos = None;
        }
        Ok(())
    }

    fn history_error(&mut self, e: &io::Error) {
        self.transcript.line(crate::i18n::format(
            "History: {0}",
            &[&crate::status_line(&e.to_string())],
        ));
    }

    pub(crate) fn change_history(&mut self, row: usize, action: history::Change) -> io::Result<()> {
        let Some(index) = self.history.len().checked_sub(row + 1) else {
            return Ok(());
        };
        if self.persistent {
            self.history = crate::screens::Histories::change_command(&self.history, index, action)?;
        } else {
            action.apply(&mut self.history, index);
        }
        self.history_pos = None;
        Ok(())
    }

    pub(crate) fn commands(&self) -> impl Iterator<Item = &Entry<String>> {
        self.history.iter().rev()
    }

    pub(crate) fn recall(&mut self, newest_first: usize) {
        if let Some(command) = self.history.iter().rev().nth(newest_first) {
            self.input.clone_from(command.value());
            self.cursor = self.input.len();
            self.history_pos = None;
        }
    }

    fn history(&mut self, older: bool) {
        if self.persistent
            && older
            && self.history_pos.is_none()
            && let Err(e) = self.reload_history()
        {
            self.history_error(&e);
        }
        if self.history.is_empty() {
            return;
        }
        let position = if older {
            self.history_pos.map_or_else(
                || {
                    self.draft.clone_from(&self.input);
                    self.history.len() - 1
                },
                |pos| pos.saturating_sub(1),
            )
        } else if let Some(pos) = self.history_pos {
            pos + 1
        } else {
            return;
        };
        self.history_pos = (position < self.history.len()).then_some(position);
        self.input
            .clone_from(self.history.get(position).map_or(&self.draft, Entry::value));
        self.cursor = self.input.len();
    }

    pub(crate) fn submit(&mut self, command: String, cwd: &Path) {
        if self.running() || command.is_empty() {
            return;
        }
        self.start_captured(&command, cwd, &[], &command);
        self.remember(command);
    }

    pub(crate) fn apply(&mut self, command: Prepared) {
        self.visible = true;
        self.transcript.scroll = 0;
        self.batch = Some(Box::new(Batch {
            command,
            completed: 0,
            failures: 0,
            cancelled: false,
        }));
        self.next_command();
    }

    fn next_command(&mut self) {
        let Some(batch) = self.batch.as_mut() else {
            return;
        };
        if !batch.cancelled
            && let Some((path, script, args)) = batch.command.next_entry()
        {
            self.transcript.line(format!("> {}", display_path(&path)));
            match Job::start(script, path.parent().expect("local entry"), args) {
                Ok(job) => {
                    self.job = Some(job);
                    return;
                }
                Err(error) => {
                    batch.failures += 1;
                    self.transcript.line(i18n::format("Shell: {0}", &[&error]));
                    batch.cancelled = true;
                }
            }
        }
        let summary = if batch.cancelled {
            "Commands cancelled · {0} succeeded · {1} failed"
        } else {
            "Commands finished · {0} succeeded · {1} failed"
        };
        self.transcript
            .line(i18n::format(summary, &[&batch.completed, &batch.failures]));
        self.batch = None;
    }

    pub(crate) fn run_template(
        &mut self,
        script: String,
        args: Vec<OsString>,
        label: &str,
        cwd: &Path,
        foreground: bool,
    ) {
        if foreground {
            self.foreground = Some(Foreground {
                directory: cwd.into(),
                command: Some(script),
                arguments: args,
                label: Some(label.to_owned()),
            });
        } else if args.is_empty() && script == label {
            self.submit(script, cwd);
        } else {
            self.start_captured(&script, cwd, &args, label);
        }
    }

    fn start_captured(&mut self, script: &str, cwd: &Path, args: &[OsString], label: &str) {
        self.reset_input();
        self.visible = true;
        self.transcript.scroll = 0;
        self.transcript
            .line(format!("{}>{label}", display_path(cwd)));
        match Job::start(script, cwd, args) {
            Ok(job) => self.job = Some(job),
            Err(error) => self
                .transcript
                .line(crate::i18n::format("Shell: {0}", &[&error])),
        }
    }

    fn remember(&mut self, command: String) {
        if self.persistent {
            match crate::screens::Histories::submit(&command) {
                Ok(commands) => {
                    self.history = commands;
                    return;
                }
                Err(e) => self.history_error(&e),
            }
        }
        history::remember(&mut self.history, command, true);
    }

    pub(crate) fn request_foreground_shell(&mut self, cwd: &Path) {
        self.foreground = Some(Foreground {
            directory: cwd.into(),
            command: None,
            arguments: Vec::new(),
            label: None,
        });
    }

    pub(crate) fn request_foreground_command(&mut self, cwd: &Path) {
        if self.editing() {
            let command = std::mem::take(&mut self.input);
            self.remember(command.clone());
            self.foreground = Some(Foreground {
                directory: cwd.into(),
                command: Some(command),
                arguments: Vec::new(),
                label: None,
            });
            self.reset_input();
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent, cwd: &Path) -> bool {
        if let Some(batch) = &mut self.batch
            && (crate::control_c(key) || key.code == KeyCode::Esc)
        {
            batch.cancelled = true;
            if let Some(job) = &mut self.job {
                job.cancel();
            }
            return true;
        }
        if key.code == KeyCode::Enter && key.modifiers == KeyModifiers::SHIFT && self.editing() {
            self.request_foreground_command(cwd);
            return true;
        }
        if key.modifiers == KeyModifiers::CONTROL {
            match key.code {
                KeyCode::Char('c') if self.running() => {
                    if let Some(job) = &mut self.job {
                        job.cancel();
                    }
                }
                KeyCode::Char('c') if self.editing() || self.visible => self.reset_input(),
                KeyCode::Char('e') => self.history(true),
                KeyCode::Char('x') => self.history(false),
                _ => return false,
            }
            return true;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL | KeyModifiers::SUPER)
        {
            return false;
        }
        if let KeyCode::Char(ch) = key.code
            && !ch.is_control()
        {
            self.paste(ch.encode_utf8(&mut [0; 4]));
            return true;
        }
        if !self.visible && !self.editing() {
            return false;
        }
        let before = || {
            self.input[..self.cursor]
                .graphemes(true)
                .next_back()
                .map_or(0, str::len)
        };
        let after = || {
            self.input[self.cursor..]
                .graphemes(true)
                .next()
                .map_or(0, str::len)
        };
        match key.code {
            KeyCode::Backspace | KeyCode::Delete => {
                let start = self.cursor - before();
                self.input.drain(start..self.cursor);
                self.cursor = start;
            }
            KeyCode::Left => self.cursor -= before(),
            KeyCode::Right => self.cursor += after(),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.input.len(),
            KeyCode::Up => self.history(true),
            KeyCode::Down => self.history(false),
            KeyCode::PageUp if self.visible => {
                self.transcript.scroll = (self.transcript.scroll + 10)
                    .min(self.transcript.lines.len().saturating_sub(1));
            }
            KeyCode::PageDown if self.visible => {
                self.transcript.scroll = self.transcript.scroll.saturating_sub(10);
            }
            KeyCode::Esc if self.editing() => self.reset_input(),
            KeyCode::Enter if !self.running() => {
                let command = std::mem::take(&mut self.input);
                self.submit(command, cwd);
            }
            KeyCode::Enter => {}
            _ => return false,
        }
        true
    }

    fn reset_input(&mut self) {
        self.input.clear();
        self.cursor = 0;
        self.history_pos = None;
    }

    /// Drain a bounded amount on each UI tick so a noisy child cannot starve keyboard input.
    pub(crate) fn poll(&mut self) -> Option<(PathBuf, Option<PathBuf>)> {
        let job = self.job.as_mut()?;
        let mut buffer = [0; 8192];
        for _ in 0..16 {
            match job.output.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => self.transcript.append(&buffer[..n]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    self.transcript
                        .line(crate::i18n::format("Shell output: {0}", &[&error]));
                    break;
                }
            }
        }
        match job.child.try_wait() {
            Ok(None) => return None,
            result => {
                // Once the shell exits, finish the buffered output without waiting on background children.
                let mut tail = Vec::new();
                let _ = (&job.output).take(1024 * 1024).read_to_end(&mut tail);
                self.transcript.append(&tail);
                if !self.transcript.partial.is_empty() {
                    self.transcript.finish_line();
                }
                if let Some(batch) = &mut self.batch
                    && !batch.cancelled
                {
                    if matches!(&result, Ok(Some(status)) if status.success()) {
                        batch.completed += 1;
                    } else {
                        batch.failures += 1;
                    }
                }
                match result {
                    Ok(Some(status)) if !status.success() => {
                        self.transcript.line(status.to_string());
                    }
                    Err(error) => self
                        .transcript
                        .line(crate::i18n::format("Shell: {0}", &[&error])),
                    _ => {}
                }
            }
        }
        let job = self.job.take()?;
        if self.batch.is_some() {
            self.next_command();
            return self.job.is_none().then_some((job.directory, None));
        }
        Some((job.directory.clone(), job.changed_directory()))
    }

    pub(crate) fn draw_prompt(&self, frame: &mut Frame, area: Rect, cwd: &Path, focused: bool) {
        if area.is_empty() {
            return;
        }
        let prefix = format!("{}>", display_path(cwd));
        let text = prefix + &self.input;
        let cursor = text.len() - (self.input.len() - self.cursor);
        let mut offset = 0;
        let mut column = text[..cursor].width();
        for (index, ch) in text[..cursor].grapheme_indices(true) {
            if column < usize::from(area.width) {
                break;
            }
            column -= ch.width();
            offset = index + ch.len();
        }
        frame.render_widget(Paragraph::new(&text[offset..]).style(COMMAND), area);
        if focused {
            frame.set_cursor_position((area.x + u16::try_from(column).unwrap_or(0), area.y));
        }
    }

    pub(crate) fn draw_output(&self, frame: &mut Frame, area: Rect) {
        let last = (!self.transcript.partial.is_empty()).then(|| self.transcript.partial_text());
        let mut lines = Vec::new();
        let width = usize::from(area.width);
        for line in self
            .transcript
            .lines
            .iter()
            .chain(last.iter())
            .rev()
            .skip(self.transcript.scroll)
        {
            let mut wrapped = Vec::new();
            let mut start = 0;
            let mut columns = 0;
            for (index, grapheme) in line.grapheme_indices(true) {
                let cells = grapheme.width();
                if columns > 0 && columns + cells > width {
                    wrapped.push(&line[start..index]);
                    start = index;
                    columns = 0;
                }
                columns += cells;
            }
            wrapped.push(&line[start..]);
            let remaining = usize::from(area.height) - lines.len();
            lines.extend(wrapped.into_iter().rev().take(remaining));
            if lines.len() == usize::from(area.height) {
                break;
            }
        }
        lines.reverse();
        let height = u16::try_from(lines.len()).unwrap_or(area.height);
        frame.render_widget(
            Paragraph::new(lines.join("\n")).style(COMMAND),
            Rect::new(area.x, area.bottom() - height, area.width, height),
        );
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        if let Some(job) = &mut self.job {
            job.cancel();
            let _ = job.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn finish(console: &mut Console) -> (PathBuf, Option<PathBuf>) {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(done) = console.poll() {
                return done;
            }
            assert!(Instant::now() < deadline, "command timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn shell_runs_in_panel_path_and_preserves_directory_with_quotes_and_newline() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let sub = root.join("two ' words\n");
        std::fs::create_dir(&sub).unwrap();
        let mut console = Console::default();
        // Preserve the trailing newline across shell command substitution.
        console.submit(
            r#"printf out; printf 'err\n' >&2; d=$(printf "two ' words\nx"); cd "${d%x}""#.into(),
            &root,
        );
        assert_eq!(finish(&mut console), (root, Some(sub)));
        assert_eq!(console.transcript.lines.back().unwrap(), "outerr");
    }

    #[test]
    fn cancelling_a_pipeline_reaps_the_shell() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut console = Console::default();
        console.submit("sleep 60 | cat".into(), &root);
        assert!(console.key(
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            &root
        ));
        assert_eq!(finish(&mut console), (root, None));
        assert!(!console.running());
    }

    #[test]
    fn editing_by_grapheme_and_pasting_multiple_lines_requires_enter() {
        let path = Path::new("/");
        let mut console = Console::default();
        console.paste("a🙂e\u{301}\n");
        for key in [KeyCode::Left, KeyCode::Backspace, KeyCode::Delete] {
            assert!(console.key(KeyEvent::new(key, KeyModifiers::NONE), path));
        }
        assert_eq!(console.input, "a ");
        assert_eq!(console.cursor, 1);
        assert!(!console.running());
    }

    #[test]
    fn transcript_bounds_output_and_escapes_terminal_controls() {
        let mut transcript = Transcript::default();
        transcript.append(&vec![b'a'; LINE_BYTES + 10]);
        assert_eq!(transcript.partial.len(), LINE_BYTES);
        assert!(transcript.partial_text().ends_with('…'));
        transcript.append(b"\n");
        transcript.append(&[b'\n'; OUTPUT_LINES]);
        transcript.append(b"\x1b]title\x07\n");
        assert_eq!(transcript.lines.len(), OUTPUT_LINES);
        assert!(
            transcript
                .lines
                .back()
                .unwrap()
                .chars()
                .all(|c| !c.is_control())
        );
    }
}

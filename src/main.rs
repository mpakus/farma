mod archive;
mod copy;
mod document;
mod editor;
mod editor_plugins;
mod panels;
mod viewer;

use std::env;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{SyncSender, TryRecvError};
use std::time::Duration;

use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, Event, EventStream, KeyCode, KeyEvent,
    KeyEventKind, KeyModifiers,
};
use crossterm::execute;
use futures_util::StreamExt;
use ratatui::layout::{Constraint, Layout};
use ratatui::prelude::Frame;
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};
use tokio::signal::unix::{SignalKind, signal};
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::{Instant, sleep_until};

use archive::Archive;
use copy::{Decision, Event as CopyEvent, Job, Report};
use editor::Editor;
use panels::{Panel, display_path};
use viewer::Viewer;

const USAGE: &str = "Usage: farma [--] [LEFT [RIGHT]]";
const KEYS: &str = "F3 View  F4 Edit  F5 Copy  F6 Move  F7 Mkdir  F8 Delete  F10 Quit  Tab Switch  Space Mark  R Rename";
const JOB_REFRESH: Duration = Duration::from_millis(50);

#[derive(Clone, Copy)]
enum Operation {
    Copy,
    Move,
    Delete,
}

impl Operation {
    fn label(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Move => "Move",
            Self::Delete => "Delete",
        }
    }

    fn progress(self) -> &'static str {
        match self {
            Self::Copy => "Copying",
            Self::Move => "Moving",
            Self::Delete => "Deleting",
        }
    }

    fn completed(self) -> &'static str {
        match self {
            Self::Copy => "copied",
            Self::Move => "moved",
            Self::Delete => "deleted",
        }
    }
}

enum NamedAction {
    Rename { source: PathBuf, parent: PathBuf },
    Directory(PathBuf),
}

enum Dialog {
    Transfer {
        operation: Operation,
        archive: Option<Arc<Archive>>,
        sources: Vec<PathBuf>,
        destination: PathBuf,
    },
    Name {
        action: NamedAction,
        input: String,
    },
    Delete(Vec<PathBuf>),
    Collision {
        target: PathBuf,
        respond: SyncSender<Decision>,
    },
}

enum Opened {
    Archive(Archive),
    Viewer(Viewer),
    Editor(Box<Editor>),
}

struct Opening {
    cancel: Arc<AtomicBool>,
    task: JoinHandle<io::Result<Opened>>,
}

struct BracketedPaste;

impl Drop for BracketedPaste {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableBracketedPaste);
    }
}

struct App {
    panels: [Panel; 2],
    active: usize,
    dialog: Option<Dialog>,
    job: Option<(Operation, Job)>,
    viewer: Option<Viewer>,
    editor: Option<Box<Editor>>,
    opening: Option<Opening>,
    status: String,
}

impl App {
    fn draw(&mut self, frame: &mut Frame) {
        if let Some(editor) = &mut self.editor {
            editor.draw(frame);
            return;
        }
        if let Some(viewer) = &mut self.viewer {
            viewer.draw(frame);
            return;
        }
        let [body, status, keys] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(2),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let panels: [_; 2] =
            Layout::horizontal([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)]).areas(body);
        for (index, (panel, area)) in self.panels.iter_mut().zip(panels).enumerate() {
            panel.draw(frame, area, index == self.active);
        }
        let status_text = self.job.as_ref().map_or_else(
            || self.status.clone(),
            |(operation, job)| {
                if job.cancel.load(Relaxed) {
                    format!("Cancelling {}", operation.label().to_ascii_lowercase())
                } else if matches!(operation, Operation::Delete) {
                    operation.progress().into()
                } else {
                    format!(
                        "{} · {} bytes written",
                        operation.progress(),
                        job.bytes.load(Relaxed)
                    )
                }
            },
        );
        frame.render_widget(
            Paragraph::new(status_text).wrap(Wrap { trim: false }),
            status,
        );
        frame.render_widget(Paragraph::new(KEYS), keys);
        self.draw_dialog(frame);
    }

    fn draw_dialog(&self, frame: &mut Frame) {
        let (title, text) = match &self.dialog {
            Some(Dialog::Transfer {
                operation,
                sources,
                destination,
                ..
            }) => (
                if matches!(operation, Operation::Move) {
                    "Move selection"
                } else {
                    "Copy selection"
                },
                format!(
                    "{action} {} item(s) to {}\n\nEnter {action}   Esc Back{}",
                    sources.len(),
                    display_path(destination),
                    if matches!(operation, Operation::Move) && sources.len() == 1 {
                        "   R Rename in place"
                    } else {
                        ""
                    },
                    action = operation.label()
                ),
            ),
            Some(Dialog::Name { action, input }) => (
                match action {
                    NamedAction::Rename { .. } => "Rename selection",
                    NamedAction::Directory(_) => "Create directory",
                },
                format!(
                    "New name\n{}_\n\nEnter Confirm   Esc Back",
                    display_path(input.as_ref())
                ),
            ),
            Some(Dialog::Delete(sources)) => (
                "Permanently delete",
                format!(
                    "Delete {} item(s), including directory contents?\n{}\n\nY Delete   Esc Back",
                    sources.len(),
                    display_path(&sources[0])
                ),
            ),
            Some(Dialog::Collision { target, .. }) => (
                "Destination exists",
                format!(
                    "{}\n\nO {}   S Skip   Esc Cancel",
                    display_path(target),
                    if matches!(self.job, Some((Operation::Move, _))) {
                        "Replace"
                    } else {
                        "Replace/merge"
                    }
                ),
            ),
            None => return,
        };
        let [_, row, _] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(8),
            Constraint::Fill(1),
        ])
        .areas(frame.area());
        let [_, area, _] = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(70),
            Constraint::Fill(1),
        ])
        .areas(row);
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(text)
                .wrap(Wrap { trim: false })
                .block(Block::bordered().title(title)),
            area,
        );
    }

    fn key(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release {
            return true;
        }
        let quit = key.code == KeyCode::F(10)
            || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL));
        if let Some(editor) = &mut self.editor {
            let close = if quit {
                editor.request_close()
            } else {
                !editor.key(key)
            };
            if close {
                self.close_editor();
            }
            return true;
        }
        if quit {
            return false;
        }
        if let Some(viewer) = &mut self.viewer {
            if !viewer.key(key.code) {
                self.viewer = None;
            }
            return true;
        }
        if key.code == KeyCode::Char('q') && self.dialog.is_none() {
            return false;
        }
        if let Some(opening) = &self.opening {
            if key.code == KeyCode::Esc {
                opening.cancel.store(true, Relaxed);
                self.status = "Cancelling open…".into();
            }
            return true;
        }
        if self.dialog.is_some() {
            self.dialog_key(key);
            return true;
        }

        match key.code {
            KeyCode::Tab | KeyCode::BackTab => self.active ^= 1,
            KeyCode::Up => self.panels[self.active].up(),
            KeyCode::Down => self.panels[self.active].down(),
            KeyCode::Home => self.panels[self.active].home(),
            KeyCode::End => self.panels[self.active].end(),
            KeyCode::PageUp => self.panels[self.active].page_up(),
            KeyCode::PageDown => self.panels[self.active].page_down(),
            KeyCode::Enter => {
                if let Some(path) = self.panels[self.active].archive_candidate() {
                    if self.job.is_none() {
                        self.status = format!("Opening archive {}", display_path(&path));
                        self.open(move |cancel| Archive::open(path, cancel).map(Opened::Archive));
                    }
                } else {
                    let result = self.panels[self.active].enter();
                    self.navigation_result(result);
                }
            }
            KeyCode::Backspace => {
                let result = self.panels[self.active].parent();
                self.navigation_result(result);
            }
            KeyCode::Char(' ') => self.panels[self.active].mark(),
            KeyCode::Insert => {
                self.panels[self.active].mark();
                self.panels[self.active].down();
            }
            KeyCode::F(3) if self.job.is_none() => self.open_viewer(),
            KeyCode::F(4) if self.job.is_none() => self.open_editor(),
            KeyCode::F(5) if self.job.is_none() => self.transfer(Operation::Copy),
            KeyCode::F(6) if self.job.is_none() && key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.rename();
            }
            KeyCode::F(6) if self.job.is_none() => self.transfer(Operation::Move),
            KeyCode::Char('r' | 'R') if self.job.is_none() => self.rename(),
            KeyCode::F(7) if self.job.is_none() => self.make_directory(),
            KeyCode::F(8) if self.job.is_none() => self.delete(),
            KeyCode::Esc => self.cancel_job(),
            _ => {}
        }
        true
    }

    fn open_viewer(&mut self) {
        let panel = &self.panels[self.active];
        let Some(path) = panel.file_to_view() else {
            self.status = "Select a file to view.".into();
            return;
        };
        let archive = panel.archive();
        self.status = format!("Opening {}", display_path(&path));
        self.open(move |cancel| {
            if let Some(archive) = archive {
                let title = format!("{}!/{}", display_path(archive.path()), display_path(&path));
                Viewer::from_file(archive.read(&path, cancel)?, title)
            } else {
                Viewer::open(path)
            }
            .map(Opened::Viewer)
        });
    }

    fn open_editor(&mut self) {
        let panel = &self.panels[self.active];
        if panel.local_directory().is_none() {
            self.status = "The archive is read-only. Use F5 to extract before editing.".into();
            return;
        }
        let Some(path) = panel.file_to_view() else {
            self.status = "Select a local text file to edit.".into();
            return;
        };
        self.status = format!("Opening editor for {}", display_path(&path));
        self.open(move |_| Editor::open(path).map(Box::new).map(Opened::Editor));
    }

    fn close_editor(&mut self) {
        self.editor = None;
        self.status.clear();
        if let Some(error) = self.refresh_panels() {
            self.navigation_result(Err(error));
        }
    }

    fn interrupt(&mut self) -> bool {
        if let Some(editor) = &mut self.editor {
            if editor.request_close() {
                self.close_editor();
            }
            true
        } else {
            false
        }
    }

    fn open(&mut self, operation: impl FnOnce(&AtomicBool) -> io::Result<Opened> + Send + 'static) {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let task = spawn_blocking(move || operation(&flag));
        self.opening = Some(Opening { cancel, task });
    }

    fn finish_open(&mut self, opened: io::Result<Opened>) {
        if self
            .opening
            .take()
            .is_some_and(|opening| opening.cancel.load(Relaxed))
        {
            self.status = "Open cancelled.".into();
            return;
        }
        match opened {
            Ok(Opened::Archive(archive)) => {
                self.panels[self.active].mount(archive);
                self.status = "Read-only archive · F3 View · F5 Extract to the other panel".into();
            }
            Ok(Opened::Viewer(viewer)) => {
                self.viewer = Some(viewer);
                self.status.clear();
            }
            Ok(Opened::Editor(editor)) => {
                self.editor = Some(editor);
                self.status.clear();
            }
            Err(error) => self.status = status_line(&error.to_string()),
        }
    }

    fn transfer(&mut self, operation: Operation) {
        let [source, target] = [&self.panels[self.active], &self.panels[self.active ^ 1]];
        let archive = source.archive();
        let Some(destination) = target.local_directory() else {
            self.status = "The destination archive is read-only.".into();
            return;
        };
        if archive.is_some() && matches!(operation, Operation::Move) {
            self.status = "The archive is read-only. Use F5 to extract.".into();
            return;
        }
        let sources = source.sources();
        if sources.is_empty() {
            self.status = "Select a file or directory.".into();
            return;
        }
        self.dialog = Some(Dialog::Transfer {
            operation,
            archive,
            sources,
            destination: destination.to_path_buf(),
        });
    }

    fn rename(&mut self) {
        let panel = &self.panels[self.active];
        let Some(parent) = panel.local_directory() else {
            self.status = "The archive is read-only.".into();
            return;
        };
        let mut sources = panel.sources();
        if sources.len() != 1 {
            self.status = "Select one item to rename.".into();
            return;
        }
        let source = sources.remove(0);
        self.dialog = Some(Dialog::Name {
            action: NamedAction::Rename {
                source,
                parent: parent.to_path_buf(),
            },
            input: String::new(),
        });
    }

    fn make_directory(&mut self) {
        if let Some(parent) = self.panels[self.active].local_directory() {
            self.dialog = Some(Dialog::Name {
                action: NamedAction::Directory(parent.to_path_buf()),
                input: String::new(),
            });
        } else {
            self.status = "The archive is read-only.".into();
        }
    }

    fn delete(&mut self) {
        let panel = &self.panels[self.active];
        if panel.local_directory().is_none() {
            self.status = "The archive is read-only.".into();
            return;
        }
        let sources = panel.sources();
        if sources.is_empty() {
            self.status = "Select a file or directory to delete.".into();
        } else {
            self.dialog = Some(Dialog::Delete(sources));
        }
    }

    fn navigation_result(&mut self, result: io::Result<()>) {
        if let Err(error) = result {
            self.status = status_line(&error.to_string());
        }
    }

    fn dialog_key(&mut self, key: KeyEvent) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        match dialog {
            Dialog::Transfer {
                operation: Operation::Move,
                ref sources,
                ..
            } if sources.len() == 1 && matches!(key.code, KeyCode::Char('r' | 'R')) => {
                self.rename();
            }
            Dialog::Transfer {
                operation,
                archive,
                sources,
                destination,
            } if matches!(key.code, KeyCode::Enter | KeyCode::Char('y' | 'Y')) => {
                let job = match (operation, archive) {
                    (Operation::Move, _) => copy::start_move(sources, destination, None),
                    (_, Some(archive)) => copy::start_prepared(destination, move |cancel| {
                        let scratch = archive.stage(&sources, cancel)?;
                        let staged = sources
                            .iter()
                            .filter_map(|member| member.file_name())
                            .map(|name| scratch.path().join(name))
                            .collect();
                        Ok((staged, scratch))
                    }),
                    _ => copy::start(sources, destination),
                };
                self.start_job(operation, job);
            }
            Dialog::Delete(sources) if matches!(key.code, KeyCode::Char('y' | 'Y')) => {
                self.start_job(Operation::Delete, copy::start_delete(sources));
            }
            Dialog::Collision { respond, .. } if matches!(key.code, KeyCode::Char('o' | 'O')) => {
                let _ = respond.send(Decision::Overwrite);
            }
            Dialog::Collision { respond, .. } if matches!(key.code, KeyCode::Char('s' | 'S')) => {
                let _ = respond.send(Decision::Skip);
            }
            Dialog::Collision { respond, .. }
                if matches!(key.code, KeyCode::Esc | KeyCode::Char('c' | 'C')) =>
            {
                self.cancel_job();
                let _ = respond.send(Decision::Cancel);
            }
            _ if key.code == KeyCode::Esc => {}
            Dialog::Name { action, mut input } => {
                if key.code == KeyCode::Enter {
                    self.apply_name(action, input);
                } else {
                    match key.code {
                        KeyCode::Backspace => {
                            input.pop();
                        }
                        KeyCode::Char(ch)
                            if input.len() < 1024
                                && !ch.is_control()
                                && !key
                                    .modifiers
                                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                        {
                            input.push(ch);
                        }
                        _ => {}
                    }
                    self.dialog = Some(Dialog::Name { action, input });
                }
            }
            Dialog::Transfer { .. } | Dialog::Delete(_)
                if matches!(key.code, KeyCode::Char('n' | 'N')) => {}
            other => self.dialog = Some(other),
        }
    }

    fn apply_name(&mut self, action: NamedAction, input: String) {
        let name = OsString::from(input);
        match action {
            NamedAction::Rename { source, parent } => self.start_job(
                Operation::Move,
                copy::start_move(vec![source], parent, Some(name)),
            ),
            NamedAction::Directory(parent) => match copy::mkdir(&parent, &name) {
                Ok(()) => {
                    self.status = format!("Created directory {}", display_path(&parent.join(name)));
                    if let Some(error) = self.refresh_panels() {
                        self.navigation_result(Err(error));
                    }
                }
                Err(error) => {
                    self.status = format!(
                        "Could not create directory: {}",
                        status_line(&error.to_string())
                    );
                }
            },
        }
    }

    fn start_job(&mut self, operation: Operation, job: io::Result<Job>) {
        match job {
            Ok(job) => self.job = Some((operation, job)),
            Err(error) => self.status = format!("{} could not start: {error}", operation.label()),
        }
    }

    fn cancel_job(&self) {
        if let Some((_, job)) = &self.job {
            job.cancel.store(true, Relaxed);
        }
    }

    fn poll_job(&mut self) {
        let Some((_, job)) = &self.job else {
            return;
        };
        match job.events.try_recv() {
            Ok(CopyEvent::Conflict { target, respond }) if !job.cancel.load(Relaxed) => {
                self.dialog = Some(Dialog::Collision { target, respond });
            }
            Ok(CopyEvent::Conflict { respond, .. }) => {
                let _ = respond.send(Decision::Cancel);
            }
            Ok(CopyEvent::Finished(report)) => self.finish_job(Some(report)),
            Err(TryRecvError::Disconnected) => self.finish_job(None),
            Err(TryRecvError::Empty) => {}
        }
    }

    fn refresh_panels(&mut self) -> Option<io::Error> {
        let [left, right] = &mut self.panels;
        left.refresh().and(right.refresh()).err()
    }

    fn finish_job(&mut self, report: Option<Report>) {
        self.dialog = None;
        let Some((operation, job)) = self.job.take() else {
            return;
        };
        let _ = job.thread.join();
        let refresh_error = self.refresh_panels();
        self.status = if let Some(report) = report {
            let action = if report.cancelled {
                "cancelled"
            } else {
                "finished"
            };
            let mut status = format!(
                "{} {action} · {} {} · {} skipped · {} errors",
                operation.label(),
                report.copied,
                operation.completed(),
                report.skipped,
                report.errors.len()
            );
            if let Some(error) = report.errors.first() {
                status.push('\n');
                status.push_str(&status_line(error));
            } else if let Some(error) = refresh_error {
                let _ = write!(
                    status,
                    "\nRefresh failed: {}",
                    status_line(&error.to_string())
                );
            }
            status
        } else {
            format!(
                "{} worker stopped unexpectedly. Review the panels.",
                operation.label()
            )
        };
    }

    fn shutdown(&mut self) {
        self.cancel_job();
        if let Some(opening) = self.opening.take() {
            opening.cancel.store(true, Relaxed);
        }
        self.dialog = None;
        if let Some((_, job)) = self.job.take() {
            drop(job.events);
            let _ = job.thread.join();
        }
    }
}

fn status_line(text: &str) -> String {
    let mut line = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() {
            line.extend(ch.escape_default());
        } else {
            line.push(ch);
        }
    }
    line
}

async fn run(terminal: &mut ratatui::DefaultTerminal, app: &mut App) -> io::Result<()> {
    let mut input = EventStream::new();
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut next_progress = Instant::now() + JOB_REFRESH;
    loop {
        terminal.draw(|frame| app.draw(frame))?;
        tokio::select! {
            event = input.next() => match event.transpose()? {
                Some(Event::Key(key)) => {
                    if !app.key(key) {
                        return Ok(());
                    }
                },
                Some(Event::Paste(text)) => {
                    if let Some(editor) = &mut app.editor {
                        editor.paste(&text);
                    }
                },
                Some(_) => {},
                None => return Ok(()),
            },
            () = sleep_until(next_progress),
                if app.job.is_some() || app.editor.as_ref().is_some_and(|editor| editor.has_pending()) =>
            {
                if let Some(editor) = &mut app.editor {
                    editor.poll();
                } else {
                    app.poll_job();
                }
                next_progress = Instant::now() + JOB_REFRESH;
            },
            result = async { (&mut app.opening.as_mut().expect("opening task").task).await }, if app.opening.is_some() => {
                app.finish_open(result.map_err(io::Error::other).and_then(|opened| opened));
            },
            _ = terminate.recv() => return Ok(()),
            _ = interrupt.recv() => {
                if !app.interrupt() {
                    return Ok(());
                }
            },
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1).peekable();
    match args.peek().and_then(|arg| arg.to_str()) {
        Some("-h" | "--help") => {
            println!("{USAGE}\n\n{KEYS}");
            return Ok(());
        }
        Some("--") => {
            args.next();
        }
        Some("--archive-worker") if env::args_os().len() == 2 => return archive::worker(),
        _ => {}
    }
    let left = args
        .next()
        .map_or_else(env::current_dir, |path| Ok(path.into()))?;
    let right = args
        .next()
        .map_or_else(env::current_dir, |path| Ok(path.into()))?;
    if args.next().is_some() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE));
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "A terminal is required.",
        ));
    }
    let mut app = App {
        panels: [Panel::new(left)?, Panel::new(right)?],
        active: 0,
        dialog: None,
        job: None,
        viewer: None,
        editor: None,
        opening: None,
        status: "↑/↓ Navigate · Enter Open · Backspace Parent".into(),
    };
    let mut terminal = ratatui::try_init().inspect_err(|_| {
        let _ = ratatui::try_restore();
    })?;
    let paste = BracketedPaste;
    if let Err(error) = execute!(io::stdout(), EnableBracketedPaste) {
        drop(paste);
        let _ = ratatui::try_restore();
        return Err(error);
    }
    let result = run(&mut terminal, &mut app).await;
    drop(paste);
    let restore = ratatui::try_restore();
    app.shutdown();
    result.and(restore)
}

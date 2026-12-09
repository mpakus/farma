mod archive;
mod copy;
mod document;
mod editor;
mod editor_plugins;
mod help;
mod panels;
mod preview;
mod quick_view;
mod settings;
mod viewer;
mod zip_write;

use std::env;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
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
use help::{Help, MenuAction};
use panels::{Panel, display_path};
use quick_view::QuickView;
use settings::{Context, Keymap, Profile};
use viewer::Viewer;
use zip_write::Change;

const USAGE: &str = "Usage: farma [--] [LEFT [RIGHT]]";
const JOB_REFRESH: Duration = Duration::from_millis(50);

#[derive(Clone, Copy)]
enum Operation {
    Copy,
    Move,
    Delete,
    Zip,
}

impl Operation {
    fn label(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Move => "Move",
            Self::Delete => "Delete",
            Self::Zip => "ZIP",
        }
    }

    fn progress(self) -> &'static str {
        match self {
            Self::Copy => "Copying",
            Self::Move => "Moving",
            Self::Delete => "Deleting",
            Self::Zip => "Writing ZIP",
        }
    }

    fn completed(self) -> &'static str {
        match self {
            Self::Copy => "copied",
            Self::Move => "moved",
            Self::Delete => "deleted",
            Self::Zip => "changed",
        }
    }
}

enum NamedAction {
    Rename {
        source: PathBuf,
        parent: PathBuf,
    },
    Directory(PathBuf),
    CreateZip {
        destination: PathBuf,
        sources: Vec<PathBuf>,
    },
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
    Zip {
        archive: Arc<Archive>,
        change: Change,
    },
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
    profile: Profile,
    footers: Footers,
    help: Option<Help>,
    panels: [Panel; 2],
    active: usize,
    dialog: Option<Dialog>,
    job: Option<(Operation, Job)>,
    viewer: Option<Viewer>,
    editor: Option<Box<Editor>>,
    opening: Option<Opening>,
    quick_view: QuickView,
    zip_index: Option<Receiver<io::Result<Archive>>>,
    status: String,
}

struct Footers {
    panels: String,
    preview: String,
    editor: String,
    viewer: String,
}

impl Footers {
    fn new(keymap: &Keymap) -> Self {
        Self {
            panels: help::footer(
                keymap,
                Context::Panels,
                &[
                    "view",
                    "edit",
                    "copy",
                    "move",
                    "mkdir",
                    "delete",
                    "quit",
                    "preview",
                    "create_zip",
                ],
            ),
            preview: help::footer(
                keymap,
                Context::Panels,
                &["preview", "previous_page", "next_page", "view", "copy"],
            ),
            editor: help::footer(
                keymap,
                Context::Editor,
                &[
                    "save", "save_as", "undo", "redo", "find", "replace", "complete", "close",
                ],
            ),
            viewer: help::footer(
                keymap,
                Context::Viewer,
                &["up", "down", "page_up", "page_down", "toggle_mode", "close"],
            ),
        }
    }
}

impl App {
    fn draw(&mut self, frame: &mut Frame) {
        if let Some(editor) = &mut self.editor {
            editor.draw(frame, &self.footers.editor);
        } else if let Some(viewer) = &mut self.viewer {
            viewer.draw(frame, &self.footers.viewer);
        } else {
            self.draw_panels(frame);
        }
        if let Some(help) = &mut self.help {
            help.draw(frame);
        }
    }

    fn draw_panels(&mut self, frame: &mut Frame) {
        let [body, status, keys] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(2),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let panels: [_; 2] =
            Layout::horizontal([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)]).areas(body);
        for (index, (panel, area)) in self.panels.iter_mut().zip(panels).enumerate() {
            if self.quick_view.enabled && index != self.active {
                self.quick_view.draw(frame, area);
            } else {
                panel.draw(frame, area, index == self.active);
            }
        }
        let status_text = self.job.as_ref().map_or_else(
            || self.status.clone(),
            |(operation, job)| {
                if job.cancel.load(Relaxed) {
                    format!("Cancelling {}", operation.label().to_ascii_lowercase())
                } else if matches!(operation, Operation::Delete | Operation::Zip) {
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
        let help = if self.quick_view.enabled {
            &self.footers.preview
        } else {
            &self.footers.panels
        };
        frame.render_widget(Paragraph::new(help.as_str()), keys);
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
                    NamedAction::CreateZip { .. } => "Create ZIP",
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
            Some(Dialog::Zip { archive, change }) => match change {
                Change::Add {
                    sources, directory, ..
                } => (
                    "Update ZIP",
                    format!(
                        "Add {} item(s) to {}!/{}\nMatching files will be replaced.\n\nEnter Update   Esc Back",
                        sources.len(),
                        display_path(archive.path()),
                        display_path(directory)
                    ),
                ),
                Change::Delete { members, .. } => (
                    "Delete from ZIP",
                    format!(
                        "Permanently remove {} item(s) from {}?\n\nY Delete   Esc Back",
                        members.len(),
                        display_path(archive.path())
                    ),
                ),
                Change::Create { .. } => return,
            },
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
        if control_c(key) {
            self.help = None;
            return self.dispatch(key);
        }
        if let Some(help) = &mut self.help {
            match help.key(key) {
                MenuAction::Stay => {}
                MenuAction::Close => self.help = None,
                MenuAction::Run(event) => {
                    self.help = None;
                    return self.dispatch(event);
                }
            }
            return true;
        }
        let context = self.context();
        let fixed_keys = self.dialog.is_some()
            || self.opening.is_some()
            || self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.has_prompt());
        if fixed_keys {
            return self.dispatch(key);
        }
        if help::shortcut(key, context) {
            self.help = Some(Help::new(context, &self.profile.settings.keymap));
            return true;
        }
        self.profile
            .settings
            .keymap
            .resolve(context, key)
            .is_none_or(|resolved| self.dispatch(resolved))
    }

    fn context(&self) -> Context {
        if self.editor.is_some() {
            Context::Editor
        } else if self.viewer.is_some() {
            Context::Viewer
        } else {
            Context::Panels
        }
    }

    fn dispatch(&mut self, key: KeyEvent) -> bool {
        let quit = key.code == KeyCode::F(10) || control_c(key);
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
        if key.code == KeyCode::Char('q') && key.modifiers.is_empty() && self.dialog.is_none() {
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
        if self.preview_key(key) {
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
            KeyCode::F(5) if self.job.is_none() && key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.create_zip();
            }
            KeyCode::F(5) if self.job.is_none() => self.transfer(Operation::Copy),
            KeyCode::F(6) if self.job.is_none() && key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.rename();
            }
            KeyCode::F(6) if self.job.is_none() => self.transfer(Operation::Move),
            KeyCode::Char('r' | 'R') if self.job.is_none() => self.rename(),
            KeyCode::Char('z' | 'Z') if self.job.is_none() => self.create_zip(),
            KeyCode::F(7) if self.job.is_none() => self.make_directory(),
            KeyCode::F(8) if self.job.is_none() => self.delete(),
            KeyCode::Esc => self.cancel_job(),
            _ => {}
        }
        true
    }

    fn preview_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('q' | 'Q') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.quick_view.toggle();
            }
            KeyCode::Char('v' | 'V')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.quick_view.toggle();
            }
            KeyCode::Char('[' | ']') if self.quick_view.enabled => {
                self.quick_view.page(key.code == KeyCode::Char(']'));
            }
            _ => return false,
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
            self.status = "Use F5 to extract before editing.".into();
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
                self.status = if archive.is_zip() {
                    "ZIP archive · F3 View · F5 Extract · F8 Delete".into()
                } else {
                    "Read-only archive · F3 View · F5 Extract to the other panel".into()
                };
                self.panels[self.active].mount(archive);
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
        if let Some((mounted, directory)) = target.zip_directory() {
            if !matches!(operation, Operation::Copy) || archive.is_some() {
                self.status = "Use F5 from a local panel to add files to a ZIP.".into();
            } else {
                let sources = source.sources();
                if sources.is_empty() {
                    self.status = "Select a file or directory to add.".into();
                } else {
                    self.dialog = Some(Dialog::Zip {
                        archive: Arc::clone(mounted),
                        change: Change::Add {
                            path: mounted.path().to_path_buf(),
                            directory: directory.to_path_buf(),
                            sources,
                        },
                    });
                }
            }
            return;
        }
        let Some(destination) = target.local_directory() else {
            self.status = "The destination archive is read-only.".into();
            return;
        };
        if archive.is_some() && matches!(operation, Operation::Move) {
            self.status = "Moving archive members is unavailable. Use F5 to extract.".into();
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
            self.status = if panel.zip_directory().is_some() {
                "Rename a local copy and use F5 to add it to the ZIP.".into()
            } else {
                "The archive is read-only.".into()
            };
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
        } else if self.panels[self.active].zip_directory().is_some() {
            self.status = "Use F5 to add a local directory to the ZIP.".into();
        } else {
            self.status = "The archive is read-only.".into();
        }
    }

    fn delete(&mut self) {
        let panel = &self.panels[self.active];
        let zip = panel.zip_directory();
        if panel.local_directory().is_none() && zip.is_none() {
            self.status = "The archive is read-only.".into();
            return;
        }
        let sources = panel.sources();
        if sources.is_empty() {
            self.status = "Select a file or directory to delete.".into();
        } else if let Some((archive, _)) = zip {
            self.dialog = Some(Dialog::Zip {
                archive: Arc::clone(archive),
                change: Change::Delete {
                    path: archive.path().to_path_buf(),
                    members: sources,
                },
            });
        } else {
            self.dialog = Some(Dialog::Delete(sources));
        }
    }

    fn create_zip(&mut self) {
        let [source, target] = [&self.panels[self.active], &self.panels[self.active ^ 1]];
        if let (Some(_), Some(destination)) = (source.local_directory(), target.local_directory()) {
            let sources = source.sources();
            if sources.is_empty() {
                self.status = "Select a file or directory to archive.".into();
            } else {
                self.dialog = Some(Dialog::Name {
                    action: NamedAction::CreateZip {
                        destination: destination.to_path_buf(),
                        sources,
                    },
                    input: String::new(),
                });
            }
        } else {
            self.status = "Creating a ZIP requires two local panels.".into();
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
            Dialog::Zip { archive, change }
                if matches!(
                    (&change, key.code),
                    (
                        Change::Add { .. },
                        KeyCode::Enter | KeyCode::Char('y' | 'Y')
                    ) | (Change::Delete { .. }, KeyCode::Char('y' | 'Y'))
                ) =>
            {
                self.start_zip(change, Some(archive));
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
            Dialog::Transfer { .. } | Dialog::Delete(_) | Dialog::Zip { .. }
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
            NamedAction::CreateZip {
                destination,
                sources,
            } => {
                if name.is_empty()
                    || name == "."
                    || name == ".."
                    || name.as_encoded_bytes().contains(&b'/')
                {
                    self.status = "Enter one ZIP file name.".into();
                    return;
                }
                let mut name = name;
                if !Path::new(&name)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
                {
                    name.push(".zip");
                }
                self.start_zip(
                    Change::Create {
                        path: destination.join(name),
                        sources,
                    },
                    None,
                );
            }
        }
    }

    fn start_zip(&mut self, change: Change, archive: Option<Arc<Archive>>) {
        let (send, receive) = sync_channel(1);
        let job = copy::start_counted("farma-zip", move |cancel| {
            let changed = zip_write::apply(change, cancel, archive.as_deref())?;
            if let Some(archive) = archive {
                let _ = send.send(Archive::open(archive.path().to_path_buf(), cancel));
            }
            Ok(changed)
        });
        if job.is_ok() {
            self.zip_index = Some(receive);
        }
        self.start_job(Operation::Zip, job);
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
                self.help = None;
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
        let archive_error = self
            .zip_index
            .take()
            .and_then(|index| index.try_recv().ok())
            .and_then(|result| match result {
                Ok(archive) => {
                    let archive = Arc::new(archive);
                    for panel in &mut self.panels {
                        panel.replace_archive(&archive);
                    }
                    None
                }
                Err(error) => Some(error),
            });
        self.quick_view.invalidate();
        let refresh_error = self.refresh_panels().or(archive_error);
        self.status = if let Some(report) = report {
            let action = if report.cancelled
                && (!matches!(operation, Operation::Zip) || report.copied == 0)
            {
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
        self.quick_view.suspend();
        if let Some(opening) = self.opening.take() {
            opening.cancel.store(true, Relaxed);
        }
        self.dialog = None;
        if let Some((_, job)) = self.job.take() {
            drop(job.events);
            let _ = job.thread.join();
        }
        let paths = self
            .panels
            .each_ref()
            .map(|panel| panel.last_local_directory().to_path_buf());
        if let Err(error) = self.profile.save(paths) {
            eprintln!("Farma could not save panel locations: {error}");
        }
    }
}

fn control_c(key: KeyEvent) -> bool {
    key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL)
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
        if app.quick_view.enabled
            && app.editor.is_none()
            && app.viewer.is_none()
            && app.opening.is_none()
        {
            app.quick_view.update(&app.panels[app.active]);
        } else {
            app.quick_view.suspend();
        }
        app.quick_view.tick();
        terminal.draw(|frame| app.draw(frame))?;
        tokio::select! {
            event = input.next() => match event.transpose()? {
                Some(Event::Key(key)) => {
                    if !app.key(key) {
                        return Ok(());
                    }
                },
                Some(Event::Paste(text)) => {
                    if app.help.is_none() && let Some(editor) = &mut app.editor {
                        editor.paste(&text);
                    }
                },
                Some(_) => {},
                None => return Ok(()),
            },
            () = sleep_until(next_progress),
                if app.job.is_some() || app.quick_view.pending() || app.editor.as_ref().is_some_and(|editor| editor.has_pending()) =>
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
            println!(
                "{USAGE}{}",
                concat!(
                    "\n\nF1 or Alt+H opens contextual help.\n",
                    "Set FARMA_HOME to choose the directory for config.toml and state.json.\n",
                    "Run farma --version to print the installed version.",
                )
            );
            return Ok(());
        }
        Some("-V" | "--version") => {
            println!("farma {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--") => {
            args.next();
        }
        Some("--archive-worker") if env::args_os().len() == 2 => return archive::worker(),
        _ => {}
    }
    let [left, right] = [args.next(), args.next()];
    if args.next().is_some() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE));
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "A terminal is required.",
        ));
    }
    let profile = Profile::load()?;
    let [remembered_left, remembered_right] = &profile.state.panels;
    let panels = [
        starting_panel(left, remembered_left.as_ref())?,
        starting_panel(right, remembered_right.as_ref())?,
    ];
    let footers = Footers::new(&profile.settings.keymap);
    let status = profile.warning.as_deref().map_or_else(
        || "↑/↓ Navigate · Enter Open · Backspace Parent".into(),
        status_line,
    );
    let mut quick_view = QuickView::new();
    quick_view.enabled = profile.settings.quick_view;
    let mut app = App {
        profile,
        footers,
        help: None,
        panels,
        active: 0,
        dialog: None,
        job: None,
        viewer: None,
        editor: None,
        opening: None,
        quick_view,
        zip_index: None,
        status,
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

fn starting_panel(argument: Option<OsString>, saved: Option<&PathBuf>) -> io::Result<Panel> {
    if let Some(argument) = argument {
        return Panel::new(argument.into());
    }
    if let Some(path) = saved
        && let Ok(panel) = Panel::new(path.clone())
    {
        return Ok(panel);
    }
    Panel::new(env::current_dir()?)
}

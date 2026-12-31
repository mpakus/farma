mod agent_runs;
mod archive;
mod associations;
mod attributes;
mod batch;
mod classic;
mod cli_panel;
mod clipboard;
mod command_template;
mod console;
mod copy;
mod copy_dialog;
mod customize;
mod desktop;
mod dialog_ui;
mod docker;
mod document;
mod editor;
mod editor_plugins;
mod encoding;
mod filters;
mod folders;
mod help;
mod history;
mod i18n;
mod kubernetes;
mod links;
mod macros;
mod masks;
mod panel_controls;
mod panels;
mod plugin_menu;
mod plugins;
mod preview;
mod processes;
mod profile_data;
mod provider_browser;
mod quick_view;
#[cfg(target_os = "macos")]
mod resident_memory;
mod safe;
mod screens;
mod search_matcher;
mod search_ui;
mod search_worker;
mod settings;
mod sftp;
mod syntax;
mod temp_panel;
use temp_panel::working_sets;
mod trash;
mod tree;
mod updates;
mod viewer;
mod volumes;
mod zip_write;

use std::env;
use std::ffi::OsString;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::time::Duration;

use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event,
    EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use crossterm::execute;
use futures_util::StreamExt;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::prelude::Frame;
use ratatui::widgets::Paragraph;
use tokio::signal::unix::{SignalKind, signal};
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::{Instant, sleep_until};

use archive::Archive;
use copy::{Choice, Decision, Event as CopyEvent, Job, Report};
use editor::Editor;
use help::{Help, MenuAction};
use panels::compare::{CompareJob, Comparison, Mode};
use panels::{Panel, TargetScope, display_path};
use quick_view::{QuickView, ViewMode};
use settings::{Context, Keymap, Profile};
use viewer::{Viewer, ViewerFile};
use zip_write::Change;

const DIRECT_USAGE: &str = "Usage: farma -v FILE | farma -e[LINE[:COLUMN]] FILE";
const USAGE: &str = "Usage: farma [--] [LEFT [RIGHT]]";
const JOB_REFRESH: Duration = Duration::from_millis(50);

#[derive(Clone, Copy)]
enum Operation {
    Batch,
    Links,
    Attributes,
    Copy,
    Upload,
    Move,
    Trash,
    Delete,
    Archive(zip_write::Format),
}

impl Operation {
    fn label(self) -> &'static str {
        match self {
            Self::Batch => i18n::tr("Batch rename"),
            Self::Links => i18n::tr("Create links"),
            Self::Attributes => i18n::tr("File attributes"),
            Self::Copy => i18n::tr("Copy"),
            Self::Upload => i18n::tr("SFTP upload"),
            Self::Move => i18n::tr("Move"),
            Self::Trash => i18n::tr("Trash"),
            Self::Delete => i18n::tr("Delete"),
            Self::Archive(format) => format.label(),
        }
    }

    fn progress(self) -> &'static str {
        match self {
            Self::Batch => i18n::tr("Batch rename"),
            Self::Links => i18n::tr("Creating links"),
            Self::Attributes => i18n::tr("Updating attributes"),
            Self::Copy => i18n::tr("Copying"),
            Self::Upload => i18n::tr("SFTP upload"),
            Self::Move => i18n::tr("Moving"),
            Self::Trash => i18n::tr("Moving to Trash"),
            Self::Delete => i18n::tr("Deleting"),
            Self::Archive(_) => i18n::tr("Writing archive"),
        }
    }

    fn cancelling(self) -> &'static str {
        i18n::tr(match self {
            Self::Batch | Self::Links | Self::Attributes | Self::Upload => "Cancelling operation",
            Self::Copy => "Cancelling copy",
            Self::Move => "Cancelling move",
            Self::Trash => "Cancelling trash",
            Self::Delete => "Cancelling delete",
            Self::Archive(_) => "Cancelling archive",
        })
    }

    fn summary(self, report: &Report) -> String {
        let cancelled =
            report.cancelled && (!matches!(self, Self::Archive(_)) || report.copied == 0);
        let template = match (self, cancelled) {
            (Self::Copy | Self::Upload, false) => {
                "Copy finished · {0} copied · {1} skipped · {2} errors"
            }
            (Self::Copy | Self::Upload, true) => {
                "Copy cancelled · {0} copied · {1} skipped · {2} errors"
            }
            (Self::Move, false) => "Move finished · {0} moved · {1} skipped · {2} errors",
            (Self::Move, true) => "Move cancelled · {0} moved · {1} skipped · {2} errors",
            (Self::Trash, false) => "Trash finished · {0} trashed · {1} skipped · {2} errors",
            (Self::Trash, true) => "Trash cancelled · {0} trashed · {1} skipped · {2} errors",
            (Self::Delete, false) => "Delete finished · {0} deleted · {1} skipped · {2} errors",
            (Self::Delete, true) => "Delete cancelled · {0} deleted · {1} skipped · {2} errors",
            (Self::Links, false) => "Links finished · {0} created · {2} errors",
            (Self::Links, true) => "Links cancelled · {0} created · {2} errors",
            (Self::Batch | Self::Attributes | Self::Archive(_), false) => {
                "{3} finished · {0} changed · {1} skipped · {2} errors"
            }
            (Self::Batch | Self::Attributes | Self::Archive(_), true) => {
                "{3} cancelled · {0} changed · {1} skipped · {2} errors"
            }
        };
        i18n::format(
            template,
            &[
                &report.copied,
                &report.skipped,
                &report.errors.len(),
                &self.label(),
            ],
        )
    }
}

enum NamedAction {
    Recursive(bool),
    ApplyCommand(Vec<PathBuf>),
    CopyName(SyncSender<Decision>),
    WorkingSet,
    Macro(Vec<String>),
    Link(links::Plan),
    EditFile(PathBuf),
    CopyCursor(PathBuf),
    Shortcut(usize),
    Rename(Box<copy::RenameSource>),
    Directory(PathBuf),
    CreateArchive {
        format: zip_write::Format,
        destination: PathBuf,
        sources: Vec<PathBuf>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MaskAction {
    Filter,
    Mark,
    Unmark,
}

enum Dialog {
    Upload(sftp::Upload),
    UploadConflict {
        target: PathBuf,
        respond: SyncSender<Decision>,
    },
    Filter(Box<filters::Form>),
    Attributes(Box<attributes::Form>),
    LocalCopy(copy_dialog::LocalCopy),
    CommandParameter {
        pending: command_template::Prepared,
        title: String,
        input: String,
    },
    Update(updates::Offer),
    Compare,
    Mask {
        action: MaskAction,
        input: String,
    },
    Transfer {
        operation: Operation,
        sources: copy::TransferSources,
        destination: PathBuf,
        draft: Option<String>,
    },
    Name {
        action: NamedAction,
        input: String,
    },
    Trash(Vec<copy::RemovalTarget>),
    Delete(Vec<copy::RemovalTarget>),
    Zip {
        archive: Arc<Archive>,
        change: Change,
    },
    Collision {
        regular: bool,
        remember: bool,
        target: PathBuf,
        respond: SyncSender<Decision>,
    },
}

fn collision_key(key: KeyCode, regular: bool, remember: bool) -> Option<Decision> {
    let choice = match key {
        KeyCode::Char('o' | 'O') => Choice::Overwrite,
        KeyCode::Char('s' | 'S') => Choice::Skip,
        KeyCode::Char('a' | 'A') if regular => Choice::Append,
        KeyCode::Char('r' | 'R') if regular && remember => Choice::AutoRename,
        KeyCode::Esc | KeyCode::Char('c' | 'C') => return Some(Decision::Cancel),
        _ => return None,
    };
    Some(Decision::Choose(choice, remember))
}

enum Opened {
    Upload(sftp::Upload),
    Sets(working_sets::Reply),
    Batch(copy::batch::Batch),
    ProviderDirectory(Vec<provider_browser::Level>, Vec<plugins::PanelItem>),
    ProviderView(ViewerFile),
    SafeChanged,
    CommandCompletions(usize, Vec<String>),
    TreeChildren(Vec<PathBuf>),
    Folder(usize, Option<Box<Panel>>),
    SearchPanel(usize, Box<Panel>),
    Temporary(usize, Box<temp_panel::Panel>),
    ArchiveView(Arc<Archive>, PathBuf),
    VolumeMenu(usize, Vec<PathBuf>),
    Archive(Archive),
    Reread(usize, Arc<Archive>),
    Viewer(ViewerFile),
    Editor(Box<Editor>),
}

struct Opening {
    upload_summary: Option<String>,
    cancel: Arc<AtomicBool>,
    task: JoinHandle<io::Result<Opened>>,
}

struct FindSession {
    ui: search_ui::Search,
    panel: usize,
    visible: bool,
}

struct BracketedPaste;

impl Drop for BracketedPaste {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableBracketedPaste, DisableMouseCapture);
    }
}

struct App {
    standalone: bool,
    parked: Vec<screens::Screen>,
    recorded_editor: Option<PathBuf>,
    profile: Profile,
    footers: Footers,
    menu: Option<classic::Menu>,
    menu_path: Vec<usize>,
    customization: Option<customize::Form>,
    console: console::Console,
    console_panel: usize,
    controls: panel_controls::Controls,
    dialog_state: dialog_ui::State,
    help: Option<Help>,
    recording: Option<Vec<String>>,
    plugins: Option<plugin_menu::PluginMenu>,
    provider_browser: Option<provider_browser::Browser>,
    comparing: Option<CompareJob>,
    batch: Option<batch::Form>,
    differences: Option<temp_panel::Differences>,
    find: Option<FindSession>,
    temp_panels: [Option<temp_panel::Panel>; 2],
    fast_find: Option<String>,
    folder_menu: Option<folders::FolderMenu>,
    last_folders: [Option<folders::Location>; 2],
    updates: updates::Updates,
    panels: [Panel; 2],
    active: usize,
    dialog: Option<Dialog>,
    job: Option<(Operation, Job)>,
    viewer: Option<Viewer>,
    editor: Option<Box<Editor>>,
    opening: Option<Opening>,
    quick_view: QuickView,
    graphics: quick_view::images::Graphics,
    tree: Option<tree::Tree>,
    launchers: Vec<desktop::Launcher>,
    zip_index: Option<Receiver<io::Result<Archive>>>,
    status: String,
}

struct Footers {
    panels: classic::KeyBar,
    results: classic::KeyBar,
    editor: classic::KeyBar,
    viewer: classic::KeyBar,
}

impl Footers {
    fn new(map: &Keymap) -> Self {
        Self {
            panels: classic::KeyBar::new(Context::Panels, map),
            results: classic::KeyBar::results(map),
            editor: classic::KeyBar::new(Context::Editor, map),
            viewer: classic::KeyBar::new(Context::Viewer, map),
        }
    }
}

fn panel_layout(area: Rect, status: u16, hide_keys: bool) -> [Rect; 5] {
    Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(status),
        Constraint::Length(1),
        Constraint::Length(u16::from(!hide_keys)),
    ])
    .areas(area)
}

impl App {
    fn prepare_graphics(&mut self) {
        self.graphics.begin_frame(self.panels_unobstructed());
        self.graphics.prefer_quick_view =
            self.quick_view.enabled() && self.controls.hidden.is_none();
        if preview::tgk::enabled()
            && let Some(binding) = self
                .profile
                .settings
                .keymap
                .actions(Context::Panels)
                .find(|b| b.id == "media_play")
        {
            binding.keys.clone_into(&mut self.graphics.play_key);
        }
    }

    fn tick_background(&mut self) {
        self.observe_editor_path();
        self.quick_view.tick();
        for panel in &mut self.panels {
            panel.poll_gallery();
        }
        self.poll_updates();
    }

    fn draw(&mut self, frame: &mut Frame) {
        if let Some(editor) = &mut self.editor {
            editor.draw(frame, &self.footers.editor);
        } else if let Some(viewer) = &mut self.viewer {
            viewer.draw(frame, &self.footers.viewer);
        } else if self.panels[self.active].reviewing() {
            let status = if self.job.is_some() {
                self.panel_status()
            } else {
                self.status.clone()
            };
            self.panels[self.active].draw_review(
                frame,
                &mut self.graphics,
                &self.profile.settings.keymap,
                &status,
            );
            self.draw_dialog(frame);
        } else {
            self.draw_panels(frame);
        }
        if self.context() != Context::Panels
            && let Some(menu) = &self.menu
        {
            menu.draw(frame);
        }
        if let Some(form) = &mut self.customization {
            form.draw(frame);
        }
        if let Some(menu) = &mut self.folder_menu {
            menu.draw(frame);
        }
        if let Some(help) = &mut self.help {
            help.draw(frame);
        }
        let status_height = self.status_height();
        if let Some(batch) = &mut self.batch {
            batch.draw(frame);
        }
        if let Some(differences) = &mut self.differences {
            let [_, body, _, _, _] =
                panel_layout(frame.area(), status_height, self.controls.hide_keys);
            differences.draw(frame, body);
        }
        if let Some(browser) = &mut self.provider_browser {
            let [_, body, _, _, _] =
                panel_layout(frame.area(), status_height, self.controls.hide_keys);
            browser.draw(
                frame,
                self.controls.areas(body)[self.active],
                &self.footers.viewer,
            );
            self.draw_dialog(frame);
        }
        if let Some(menu) = &mut self.plugins {
            menu.draw(frame, &self.quick_view.plugin_list());
        }
    }

    fn panels_unobstructed(&self) -> bool {
        self.provider_browser.is_none()
            && self.customization.is_none()
            && self.batch.is_none()
            && self.differences.is_none()
            && self.menu.is_none()
            && self.dialog.is_none()
            && self.plugins.is_none()
            && self.folder_menu.is_none()
            && self.help.is_none()
            && !self.find_visible()
    }

    fn panel_status(&self) -> String {
        self.job.as_ref().map_or_else(
            || {
                if self.status.is_empty()
                    && let Some(find) = self.find.as_ref().filter(|f| !f.visible)
                {
                    return i18n::format("{0} · Find files to resume", &[&find.ui.status()]);
                }
                self.status.clone()
            },
            |(operation, job)| {
                if job.cancel.load(Relaxed) {
                    operation.cancelling().into()
                } else if matches!(
                    operation,
                    Operation::Links
                        | Operation::Batch
                        | Operation::Attributes
                        | Operation::Trash
                        | Operation::Delete
                        | Operation::Archive(_)
                ) {
                    operation.progress().into()
                } else {
                    i18n::format(
                        "{0} · {1} bytes written",
                        &[&operation.progress(), &job.bytes.load(Relaxed)],
                    )
                }
            },
        )
    }

    fn draw_panels(&mut self, frame: &mut Frame) {
        let [top, body, status, prompt, keys] =
            panel_layout(frame.area(), self.status_height(), self.controls.hide_keys);
        classic::top(frame, top, self.menu.as_ref().map(|m| m.group));
        if self.controls.hidden == Some(self.active) {
            self.controls.hidden = None;
        }
        let areas = self.controls.place(body);
        let uploading = self
            .provider_browser
            .as_ref()
            .is_some_and(|b| b.local_focus);
        if self.console.visible
            || self.controls.hidden.is_some()
            || areas.iter().any(|a| a.height < body.height)
        {
            self.console.draw_output(frame, body);
        }
        if !self.console.visible {
            for (index, (panel, area)) in self.panels.iter_mut().zip(areas).enumerate() {
                if self.controls.hidden == Some(index) || area.is_empty() {
                    continue;
                }
                if area.height < body.height || self.controls.hidden.is_some() {
                    frame.render_widget(ratatui::widgets::Clear, area);
                }
                if let Some(temporary) = &mut self.temp_panels[index] {
                    temporary.draw(frame, area, index == self.active);
                } else if uploading && index != self.active {
                    panel.draw(frame, area, true, &mut self.graphics);
                } else if index != self.active
                    && let Some(tree) = &mut self.tree
                {
                    tree.draw(frame, area);
                } else if self.quick_view.enabled() && index != self.active {
                    self.quick_view.draw(frame, area, &mut self.graphics);
                } else {
                    panel.draw(
                        frame,
                        area,
                        index == self.active && !self.tree.as_ref().is_some_and(|t| t.focused),
                        &mut self.graphics,
                    );
                }
            }
        }
        let status_text = self.panel_status();
        frame.render_widget(Paragraph::new(status_text).style(classic::COMMAND), status);
        self.draw_panel_prompt(frame, prompt);
        if self.temp_panels[self.active].is_some() {
            self.footers.results.draw(frame, keys);
        } else {
            self.footers.panels.draw(frame, keys);
        }
        if let Some(find) = self.find.as_mut().filter(|f| f.visible) {
            find.ui.draw(frame);
        }
        if let Some(menu) = &self.menu {
            menu.draw(frame);
        }
        if self.provider_browser.is_none() {
            self.draw_dialog(frame);
        }
    }

    fn draw_panel_prompt(&self, frame: &mut Frame, prompt: Rect) {
        if self.temp_panels[self.active].is_some() {
            frame.render_widget(
                Paragraph::new(i18n::tr(
                    "Enter Go to · Space Mark · Tab Panels · Esc Close",
                ))
                .style(classic::COMMAND),
                prompt,
            );
            return;
        }
        if let Some(query) = &self.fast_find {
            let line = i18n::format("Fast find: {0}", &[query]);
            frame.render_widget(
                Paragraph::new(panels::tail(&line, usize::from(prompt.width)))
                    .style(classic::SELECT),
                prompt,
            );
        } else {
            let history_button = Rect::new(
                prompt.right().saturating_sub(1),
                prompt.y,
                prompt.width.min(1),
                prompt.height,
            );
            frame.render_widget(Paragraph::new("↑").style(classic::COMMAND), history_button);
            self.console.draw_prompt(
                frame,
                Rect::new(
                    prompt.x,
                    prompt.y,
                    prompt.width.saturating_sub(1),
                    prompt.height,
                ),
                self.panels[self.active].last_local_directory(),
                self.panels_unobstructed(),
            );
        }
    }

    fn status_height(&self) -> u16 {
        if self.job.is_some()
            || (self.status.is_empty() && self.find.as_ref().is_some_and(|f| !f.visible))
        {
            1
        } else {
            u16::try_from(self.status.lines().take(2).count()).expect("two status rows")
        }
    }

    fn show_dialog(&mut self, dialog: Dialog) {
        self.dialog_state = dialog_ui::State::default();
        self.dialog = Some(dialog);
    }

    fn draw_dialog(&mut self, frame: &mut Frame) {
        if let Some(dialog) = &self.dialog {
            dialog.draw(frame, &mut self.dialog_state);
        }
    }

    fn paste(&mut self, text: &str) {
        if self.panels[self.active].reviewing() && self.dialog.is_none() {
            return;
        }
        if let Some(form) = &mut self.customization {
            form.paste(text);
            return;
        }
        self.controls.selecting = None;
        if self.recording.is_some() && self.dialog.is_none() {
            return;
        }
        if let Some(batch) = &mut self.batch {
            batch.paste(text);
            return;
        }
        if self.differences.is_some() {
            return;
        }
        if let Some(browser) = &mut self.provider_browser
            && self.dialog.is_none()
        {
            browser.paste(text);
            return;
        }
        if self.help.is_some()
            || self.menu.is_some()
            || self.opening.is_some()
            || self.plugins.is_some()
            || self.folder_menu.is_some()
            || self.comparing.is_some()
        {
            return;
        }
        if let Some(editor) = &mut self.editor {
            editor.paste(text);
        } else if let Some(viewer) = &mut self.viewer {
            viewer.paste(text);
        } else if let Some(dialog) = &mut self.dialog {
            dialog.paste(&mut self.dialog_state, text);
        } else if let Some(find) = self.find.as_mut().filter(|find| find.visible) {
            find.ui.paste(text);
        } else if self.fast_find.is_some() {
            self.extend_fast_find(text);
        } else if self.quick_view.git_focused() {
            self.quick_view.git_paste(text);
        } else if self.temp_panels[self.active].is_none()
            && !self.tree.as_ref().is_some_and(|tree| tree.focused)
        {
            self.console.paste(text);
        }
    }

    fn key(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release {
            if !key.modifiers.contains(KeyModifiers::SHIFT) {
                self.controls.selecting = None;
            }
            return true;
        }
        if self.controls.selecting.is_some()
            && !self
                .profile
                .settings
                .keymap
                .resolve(Context::Panels, key)
                .is_some_and(panel_controls::range_key)
        {
            self.controls.selecting = None;
        }
        if self.recording.is_some() && self.dialog.is_none() {
            self.record_key(key);
            return true;
        }
        if self.panels[self.active].reviewing() && self.dialog.is_none() {
            if let Some(key) = self.profile.settings.keymap.resolve(Context::Panels, key) {
                self.review_key(key);
            }
            return true;
        }
        if let Some(keep_running) = self.overlay_key(key) {
            return keep_running;
        }
        if let Some(viewer) = self.viewer.as_mut().filter(|viewer| viewer.has_prompt()) {
            let key = if control_c(key) || key.code == KeyCode::F(10) {
                KeyCode::Esc.into()
            } else {
                key
            };
            viewer.key(key);
            return true;
        }
        if self.context() == Context::Panels
            && self.dialog.is_none()
            && self.opening.is_none()
            && let Some(find) = self.find.as_mut().filter(|f| f.visible)
        {
            let action = find.ui.key(key);
            self.search_action(action);
            return true;
        }
        if control_c(key)
            && self.context() == Context::Panels
            && self.dialog.is_none()
            && (self.console.running() || self.console.visible || self.console.editing())
            && self
                .console
                .key(key, self.panels[self.active].last_local_directory())
        {
            return true;
        }
        if control_c(key) {
            if let Some(editor) = self.editor.as_mut().filter(|editor| editor.has_prompt()) {
                editor.key(KeyCode::Esc.into());
                return true;
            }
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
            let key = if key.code == KeyCode::F(10) {
                KeyCode::Esc.into()
            } else {
                key
            };
            return self.dispatch(key);
        }
        self.mapped_key(context, key)
    }

    fn review_key(&mut self, key: KeyEvent) {
        use KeyCode::{Esc, F};
        use KeyModifiers as M;
        if key.modifiers == M::ALT && matches!(key.code, KeyCode::Char('4' | '5')) {
            if self.job.is_none() {
                self.status.clear();
                let compare = key.code == KeyCode::Char('5');
                let panel = &mut self.panels[self.active];
                if compare == panel.comparing_shots() {
                    panel.close_review();
                } else {
                    let result = panel.open_review(compare);
                    self.navigation_result(result);
                }
            }
        } else if self.job.is_none() && self.toggle_inline(key) {
            self.status.clear();
        } else if control_c(key) || matches!(key.code, Esc | F(3 | 10)) {
            if self.job.is_some() {
                self.cancel_job();
            } else {
                self.panels[self.active].close_review();
                self.status.clear();
            }
        } else if self.job.is_none() {
            self.status.clear();
            if !self.panels[self.active].comparing_shots()
                && matches!(
                    (key.code, key.modifiers),
                    (F(5 | 6 | 8), M::NONE) | (F(5 | 8), M::SHIFT)
                )
            {
                self.dispatch_panel(key);
            } else {
                self.panels[self.active].review_key(key);
            }
        }
    }

    fn mapped_key(&mut self, context: Context, key: KeyEvent) -> bool {
        if context == Context::Panels
            && key.modifiers == KeyModifiers::ALT
            && let KeyCode::Char(ch) = key.code
            && !help::shortcut(key, context)
            && let Some(group) = classic::group_shortcut(ch)
        {
            self.open_menu(group);
            return true;
        }
        if self.menu.is_some() {
            return self.menu_key(key);
        }
        if context == Context::Panels
            && !self.panel_console_active()
            && let Some(name) = self
                .profile
                .settings
                .macro_keys
                .lookup(key)
                .map(str::to_owned)
        {
            self.play_macro(&name);
            return true;
        }
        if context == Context::Panels && self.panel_console_active() && self.console_key(key) {
            return true;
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

    fn panel_console_active(&self) -> bool {
        self.temp_panels[self.active].is_none()
            && !self.tree.as_ref().is_some_and(|tree| tree.focused)
            && (self.console.visible || self.console.editing())
    }

    fn overlay_key(&mut self, key: KeyEvent) -> Option<bool> {
        if self.customization.is_some() {
            self.form_key(key);
            return Some(true);
        }
        if self.batch.is_some() {
            self.batch_key(key);
            return Some(true);
        }
        if self.differences.is_some() {
            if let Some(opening) = &self.opening {
                if key.code == KeyCode::Esc || control_c(key) {
                    opening.cancel.store(true, Relaxed);
                }
            } else {
                self.difference_key(key);
            }
            return Some(true);
        }
        if self.provider_browser.is_some() {
            self.provider_key(key);
            return Some(true);
        }
        if control_c(key) && self.opening.is_some() {
            return Some(self.dispatch(KeyCode::Esc.into()));
        }
        if self.menu.as_ref().is_some_and(classic::Menu::is_modal_list) {
            if control_c(key) || key.code == KeyCode::F(12) {
                self.menu = None;
                return Some(true);
            }
            return Some(self.menu_key(key));
        }
        if self.dialog.is_some() {
            self.folder_menu = None;
        }
        if self.folder_menu.is_some() {
            let result = self.folder_menu_key(key);
            self.navigation_result(result);
            return Some(true);
        }
        if self.dialog.is_some() || self.opening.is_some() {
            self.fast_find = None;
        }
        if self.fast_find.is_some() && self.fast_find_key(key) {
            return Some(true);
        }
        if let Some(menu) = &mut self.plugins {
            match key.code {
                KeyCode::Esc | KeyCode::F(10 | 11) => self.plugins = None,
                _ if control_c(key) => self.plugins = None,
                KeyCode::F(4) if menu.on_compare(&self.quick_view.plugin_list()) => {
                    self.plugins = None;
                    self.dialog_state = dialog_ui::State::default();
                    self.dialog = Some(Dialog::Name {
                        action: NamedAction::Recursive(false),
                        input: String::new(),
                    });
                }
                KeyCode::F(5) => self.quick_view.reload_plugins(),
                KeyCode::Enter => {
                    if let Some(index) = menu.selected() {
                        self.open_plugin(index);
                    }
                }
                _ => menu.key(key.code),
            }
            return Some(true);
        }
        if let Some(comparison) = &self.comparing {
            if key.code == KeyCode::Esc || control_c(key) {
                comparison.cancel();
                self.status = i18n::tr("Cancelling comparison…").into();
            }
            return Some(key.code != KeyCode::F(10));
        }
        if self.quick_view.git_focused()
            && self.context() == Context::Panels
            && self.dialog.is_none()
            && self.menu.is_none()
            && self.help.is_none()
            && !self.console.visible
        {
            if key.code == KeyCode::Char('q') && key.modifiers == KeyModifiers::CONTROL {
                self.quick_view.toggle(ViewMode::Preview);
            } else if key.code == KeyCode::F(10) {
                return Some(false);
            } else {
                self.quick_view.git_key(key);
            }
            return Some(true);
        }
        None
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
        if key == KeyEvent::from(KeyCode::F(12))
            && self.dialog.is_none()
            && self.opening.is_none()
            && !self.editor.as_ref().is_some_and(|e| e.has_prompt())
        {
            self.show_screens();
            return true;
        }
        if key.code == KeyCode::F(11)
            && key.modifiers.is_empty()
            && self.editor.as_ref().is_some_and(|e| !e.has_prompt())
        {
            self.menu = Some(classic::Menu::editor_actions());
            return true;
        }
        let quit = key.code == KeyCode::F(10) || control_c(key);
        if self.editor.is_some() {
            let close = self.with_editor(|editor| {
                if quit {
                    editor.request_close()
                } else {
                    !editor.key(key)
                }
            });
            if close {
                self.close_editor();
            }
            return true;
        }
        if quit {
            return false;
        }
        if let Some(opening) = &self.opening {
            if key.code == KeyCode::Esc {
                opening.cancel.store(true, Relaxed);
                self.status = i18n::tr("Cancelling open…").into();
            }
            return true;
        }
        if self.viewer.is_none() && self.dialog.is_none() && self.clipboard_key(key) {
            return true;
        }
        if self.viewer.is_some() && key == KeyCode::F(6).into() {
            self.edit_from_viewer();
            return true;
        }
        if let Some(viewer) = &mut self.viewer {
            if !viewer.key(key) {
                self.viewer = None;
            }
            return true;
        }
        if self.dialog.is_some() {
            self.dialog_key(key);
            return true;
        }
        self.dispatch_panel(key);
        true
    }

    fn panel_mode_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers != KeyModifiers::CONTROL {
            return false;
        }
        match key.code {
            KeyCode::Char('t') => {
                self.controls.hidden = None;
                self.toggle_tree();
            }
            KeyCode::Char('l' | 'q') => {
                self.controls.hidden = None;
                self.tree = None;
                self.console.visible = false;
                self.quick_view.toggle(if key.code == KeyCode::Char('l') {
                    ViewMode::Info
                } else {
                    ViewMode::Preview
                });
            }
            _ => return false,
        }
        true
    }

    fn dispatch_panel(&mut self, key: KeyEvent) {
        if self.control_panels(key)
            || self.temp_panel_key(key)
            || self.command_line_key(key)
            || self.metadata_key(key)
            || self.panel_mode_key(key)
            || self.tree_key(key)
            || self.history_key(key)
            || self.folder_keys(key)
            || self.panel_options(key)
        {
            return;
        }
        match (key.code, key.modifiers) {
            (KeyCode::F(7), KeyModifiers::ALT) => {
                self.show_find();
                return;
            }
            (KeyCode::F(9), _) => {
                self.open_menu(if self.active == 0 { 0 } else { 4 });
                return;
            }
            (KeyCode::F(2), _) => {
                self.open_menu(classic::USER);
                return;
            }
            (KeyCode::F(3..=8), _) | (KeyCode::Char('q'), KeyModifiers::CONTROL) => {
                self.console.visible = false;
            }
            _ if self.console.visible => return,
            _ => {}
        }
        if matches!(
            key.code,
            KeyCode::Up
                | KeyCode::Down
                | KeyCode::Tab
                | KeyCode::Home
                | KeyCode::End
                | KeyCode::Enter
                | KeyCode::PageUp
        ) {
            self.status.clear();
        }
        if self.preview_key(key) || self.start_fast_find(key) {
            return;
        }

        match key.code {
            KeyCode::Char('g') if key.modifiers == KeyModifiers::CONTROL => {
                self.ask_apply_command();
            }
            KeyCode::Tab | KeyCode::BackTab => self.active ^= 1,
            KeyCode::Up => self.panels[self.active].up(),
            KeyCode::Down => self.panels[self.active].down(),
            KeyCode::Home => self.panels[self.active].home(),
            KeyCode::End => self.panels[self.active].end(),
            KeyCode::PageUp if key.modifiers == KeyModifiers::CONTROL => {
                let result = self.panels[self.active].parent();
                self.navigation_result(result);
            }
            KeyCode::PageUp => self.panels[self.active].page_up(),
            KeyCode::PageDown => self.panels[self.active].page_down(),
            KeyCode::Enter => {
                let result = self.enter_panel();
                self.navigation_result(result);
            }
            KeyCode::Char(' ') => self.panels[self.active].mark(),
            KeyCode::Insert => {
                self.panels[self.active].mark();
                self.panels[self.active].down();
            }
            KeyCode::F(3) if self.job.is_none() => self.open_viewer(),
            KeyCode::F(4) if self.job.is_none() => self.open_editor(key.modifiers),
            KeyCode::F(1) if self.job.is_none() && key.modifiers == KeyModifiers::SHIFT => {
                self.create_archive();
            }
            KeyCode::F(5) if self.job.is_none() && key.modifiers == KeyModifiers::SHIFT => {
                self.copy_cursor();
            }
            KeyCode::F(5) if self.job.is_none() => self.transfer(Operation::Copy),
            KeyCode::F(6) if self.job.is_none() && key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.rename(TargetScope::Cursor);
            }
            KeyCode::F(6) if self.job.is_none() => self.transfer(Operation::Move),
            KeyCode::F(7) if self.job.is_none() => self.make_directory(),
            KeyCode::F(8) if self.job.is_none() => {
                let scope = if key.modifiers == KeyModifiers::SHIFT {
                    TargetScope::Cursor
                } else {
                    TargetScope::Selection
                };
                self.delete(scope, !self.profile.settings.use_trash);
            }
            KeyCode::Delete if self.job.is_none() && key.modifiers == KeyModifiers::SHIFT => {
                self.delete(TargetScope::Selection, true);
            }
            KeyCode::Esc => self.cancel_panel_action(),
            _ => {
                self.console_key(key);
            }
        }
    }

    fn cancel_panel_action(&mut self) {
        if self.updates.cancel_install() {
            return;
        }
        if self.job.is_none() && self.panels[self.active].close_photo() {
            self.status.clear();
            return;
        }
        self.cancel_job();
        if self.job.is_none() {
            self.quick_view.cancel_count();
            if let Some(find) = &mut self.find {
                find.ui.stop();
            }
            self.status.clear();
        }
    }

    fn start_fast_find(&mut self, key: KeyEvent) -> bool {
        match (key.code, key.modifiers) {
            (KeyCode::Char('f'), KeyModifiers::CONTROL) => {
                self.fast_find = Some(String::new());
                true
            }
            (KeyCode::Char(ch), mods)
                if mods.contains(KeyModifiers::ALT)
                    && (mods - (KeyModifiers::ALT | KeyModifiers::SHIFT)).is_empty()
                    && !ch.is_control()
                    && !self.console.editing() =>
            {
                self.fast_find = Some(String::new());
                self.extend_fast_find(ch.encode_utf8(&mut [0; 4]));
                true
            }
            _ => false,
        }
    }

    fn extend_fast_find(&mut self, text: &str) {
        let Some(query) = &mut self.fast_find else {
            return;
        };
        for ch in text.chars() {
            if ch.is_control() || query.len() + ch.len_utf8() > 1024 {
                break;
            }
            query.push(ch);
            if !self.panels[self.active].fast_find(query, panels::FindFrom::Cursor) {
                query.pop();
                break;
            }
        }
    }

    fn fast_find_key(&mut self, key: KeyEvent) -> bool {
        let query = self.fast_find.as_mut().expect("fast find is open");
        match key.code {
            KeyCode::Esc => self.fast_find = None,
            _ if control_c(key) => self.fast_find = None,
            KeyCode::Backspace => {
                query.pop();
            }
            KeyCode::Down | KeyCode::Up | KeyCode::Enter
                if key.code != KeyCode::Enter || key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                let previous =
                    key.code == KeyCode::Up || key.modifiers.contains(KeyModifiers::SHIFT);
                let from = if previous {
                    panels::FindFrom::Previous
                } else {
                    panels::FindFrom::Next
                };
                self.panels[self.active].fast_find(query, from);
            }
            KeyCode::Char(ch)
                if (key.modifiers - (KeyModifiers::ALT | KeyModifiers::SHIFT)).is_empty() =>
            {
                self.extend_fast_find(ch.encode_utf8(&mut [0; 4]));
            }
            _ => {
                self.fast_find = None;
                return false;
            }
        }
        true
    }

    fn panel_options(&mut self, key: KeyEvent) -> bool {
        use panels::SortBy;
        if self.macro_command(key) {
            return true;
        }
        let panel = &mut self.panels[self.active];
        let ctrl_alt = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let result = match (key.code, key.modifiers) {
            (KeyCode::Char('d'), mods) if mods == ctrl_alt => {
                if self.job.is_none() {
                    self.console.visible = false;
                    self.quick_view
                        .set_mode(crate::quick_view::ViewMode::Hidden);
                    self.tree = None;
                    self.dialog = Some(Dialog::Compare);
                }
                return true;
            }
            (KeyCode::F(11), _) => {
                self.plugins = Some(plugin_menu::PluginMenu::default());
                return true;
            }
            (KeyCode::Char(ch @ ('4' | '5')), KeyModifiers::ALT) => {
                if self.job.is_some() {
                    return true;
                }
                panel.open_review(ch == '5')
            }
            (KeyCode::F(3), KeyModifiers::CONTROL) => panel.sort_by(SortBy::Name),
            (KeyCode::F(4), KeyModifiers::CONTROL) => panel.sort_by(SortBy::Extension),
            (KeyCode::F(5), KeyModifiers::CONTROL) => panel.sort_by(SortBy::Modified),
            (KeyCode::F(6), KeyModifiers::CONTROL) => panel.sort_by(SortBy::Size),
            (KeyCode::Char('h'), KeyModifiers::CONTROL) => panel.toggle_hidden(),
            (KeyCode::Char('i'), mods) if mods == ctrl_alt => {
                panel.invert_selection();
                Ok(())
            }
            (KeyCode::Char('r'), mods) if mods == ctrl_alt => panel.restore_selection(),
            (KeyCode::Char(ch @ ('f' | 'm' | 'u')), mods) if mods == ctrl_alt => {
                let action = match ch {
                    'f' => MaskAction::Filter,
                    'm' => MaskAction::Mark,
                    _ => MaskAction::Unmark,
                };
                self.dialog = Some(Dialog::Mask {
                    action,
                    input: if action == MaskAction::Filter {
                        panel.filter().to_owned()
                    } else {
                        String::new()
                    },
                });
                Ok(())
            }
            _ => return false,
        };
        self.console.visible = false;
        self.status.clear();
        self.navigation_result(result);
        true
    }

    fn poll_console(&mut self) {
        let Some((origin, new_dir)) = self.console.poll() else {
            return;
        };
        if self.status == i18n::tr("A shell command is already running.") {
            self.status.clear();
        }
        let pane = &mut self.panels[self.console_panel];
        if pane.local_directory() == Some(origin.as_path())
            && let Some(dir) = new_dir
        {
            match Panel::new(dir) {
                Ok(panel) => *pane = panel,
                Err(e) => self.navigation_result(Err(e)),
            }
        }
        if let Some(error) = self.refresh_panels() {
            self.navigation_result(Err(error));
        }
        self.quick_view.invalidate();
    }

    fn console_key(&mut self, key: KeyEvent) -> bool {
        let running = self.console.running();
        let consumed = self
            .console
            .key(key, self.panels[self.active].last_local_directory());
        if consumed {
            self.status.clear();
            if running && self.console.editing() && key == KeyCode::Enter.into() {
                self.status = i18n::tr("A shell command is already running.").into();
            }
        }
        if !running && self.console.running() {
            self.console_panel = self.active;
        }
        consumed
    }

    fn open_menu(&mut self, group: usize) {
        self.menu_path.clear();
        self.show_list(group, 0);
    }

    fn menu_key(&mut self, key: KeyEvent) -> bool {
        if self.custom_key(key) {
            return true;
        }
        let menu = self.menu.as_mut().expect("open menu");
        let group = menu.group;
        if menu.is_history()
            && let Some(action) = history::Change::key(key)
        {
            let result = self.edit_history(action);
            self.navigation_result(result);
            return true;
        }
        if key.code == KeyCode::Delete
            && let Some(classic::Command::Sets(working_sets::Action::Open(item))) = menu.command()
        {
            self.confirm_set(working_sets::Action::Forget(item));
            return true;
        }
        match key.code {
            KeyCode::Esc | KeyCode::F(9 | 10) => self.menu = None,
            KeyCode::Left | KeyCode::Right if group < classic::USER => {
                let delta = if key.code == KeyCode::Left { 4 } else { 1 };
                self.open_menu((group + delta) % 5);
            }
            KeyCode::Up | KeyCode::Down => menu.step(key.code == KeyCode::Down),
            KeyCode::Home => menu.row = 0,
            KeyCode::End => menu.last(),
            KeyCode::Char(ch) if key.modifiers.is_empty() => menu.jump(ch),
            KeyCode::Enter => return self.choose_menu(),
            _ => {}
        }
        true
    }

    fn show_panel_view(&mut self, side: usize, id: &str) {
        self.controls.hidden = None;
        self.tree = None;
        self.console.visible = false;
        self.active = side ^ 1;
        if id == "tree_panel" {
            self.toggle_tree();
        } else {
            self.quick_view.set_mode(if id == "info_panel" {
                ViewMode::Info
            } else {
                ViewMode::Preview
            });
        }
    }

    fn set_language(&mut self, language: i18n::Language) {
        match settings::save_language(language) {
            Ok(()) => {
                language.activate();
                self.footers = Footers::new(&self.profile.settings.keymap);
                self.quick_view.reload_plugins();
                self.status.clear();
            }
            Err(error) => {
                self.status = i18n::format(
                    "Could not save language: {0}",
                    &[&status_line(&error.to_string())],
                );
            }
        }
    }

    fn choose_menu(&mut self) -> bool {
        use classic::Command;
        let Some(menu) = self.menu.take() else {
            return true;
        };
        let side = usize::from(menu.group == 4);
        match menu.command() {
            Some(Command::CheckUpdates) => self.check_updates(),
            Some(Command::ToggleUpdates) => self.toggle_updates(),
            Some(Command::Language) => {
                self.menu = Some(classic::Menu::languages(i18n::Language::active()));
            }
            Some(Command::SetLanguage(language)) => self.set_language(language),
            Some(Command::Volume(side, path)) => self.choose_volume(side, path),
            Some(Command::Binding(id @ ("tree_panel" | "info_panel" | "preview"))) => {
                if self.temp_panels.iter().any(Option::is_some) {
                    self.search_error(i18n::tr(
                        "This action is unavailable in the temporary panel.",
                    ));
                } else {
                    self.show_panel_view(side, id);
                }
            }
            Some(Command::Binding("apply_command")) => self.ask_apply_command(),
            Some(Command::Binding(id)) => {
                if matches!(menu.group, 0 | 4) && !matches!(id, "left_volumes" | "right_volumes") {
                    self.tree = None;
                    self.active = side;
                }
                let event = self
                    .profile
                    .settings
                    .keymap
                    .actions(Context::Panels)
                    .find(|b| b.id == id)
                    .map(|b| b.event);
                if let Some(key) = event {
                    return self.dispatch(key);
                }
            }
            Some(Command::Help) => {
                self.help = Some(Help::new(Context::Panels, &self.profile.settings.keymap));
            }
            Some(Command::Panel(view)) => {
                if view == panels::View::Thumbnails {
                    if self.temp_panels[side].is_some() {
                        self.status =
                            i18n::tr("This action is unavailable in the temporary panel.").into();
                        return true;
                    }
                    if self.panels[side].local_directory().is_none() {
                        self.status = i18n::tr("Thumbnails require a local folder.").into();
                        return true;
                    }
                }
                self.temp_panels[side] = None;
                self.tree = None;
                self.console.visible = false;
                self.quick_view
                    .set_mode(crate::quick_view::ViewMode::Hidden);
                self.active = side;
                self.panels[side].set_view(view);
                self.status.clear();
            }
            Some(Command::Refresh) => {
                if menu.group == 0 || menu.group == 4 {
                    self.reread(side);
                } else if let Some(error) = self.refresh_panels() {
                    self.navigation_result(Err(error));
                }
                self.quick_view.invalidate();
            }
            Some(Command::Shell) => self
                .console
                .request_foreground_shell(self.panels[self.active].last_local_directory()),
            Some(Command::RunLine) => self
                .console
                .request_foreground_command(self.panels[self.active].last_local_directory()),
            Some(Command::Screen(index)) => self.switch_screen(index),
            Some(Command::Document(entry)) => self.reopen_document(entry.value().clone()),
            Some(Command::Association(path, command)) => self.execute_association(&path, &command),
            Some(Command::Complete(start, word)) => self.apply_completion(start, &word),
            Some(Command::Recall(index)) => self.console.recall(index),
            Some(Command::EditorAction(action)) => {
                if let Some(editor) = &mut self.editor {
                    editor.run_action(action);
                }
            }
            Some(Command::Sets(action)) => self.set_action(action),
            Some(Command::Macro(name)) => self.play_macro(&name),
            Some(Command::User(index)) => self.run_user_command(index),
            Some(Command::Rules) => self.open_menu(classic::RULES),
            Some(Command::Rule(index)) => {
                self.menu = Some(menu);
                self.edit_rule(index);
            }
            None => {}
        }
        true
    }

    fn mouse(&mut self, event: MouseEvent, screen: Rect) -> bool {
        self.controls.selecting = None;
        if self.batch.is_some() || (self.recording.is_some() && self.dialog.is_none()) {
            return true;
        }
        let MouseEventKind::Down(MouseButton::Left) = event.kind else {
            return true;
        };
        self.fast_find = None;
        let point = (event.column, event.row).into();
        if let Some(form) = &mut self.customization {
            if form.click(point) {
                self.form_key(KeyCode::Enter.into());
            }
            return true;
        }
        if let Some(differences) = &mut self.differences {
            differences.click(point);
            return true;
        }
        if let Some(menu) = &mut self.folder_menu {
            menu.click(point);
            return true;
        }
        if self.plugin_click(point) || self.comparing.is_some() {
            return true;
        }
        if let Some(help) = &mut self.help {
            if let MenuAction::Run(key) = help.click(point) {
                self.help = None;
                return self.dispatch(key);
            }
            return true;
        }
        if let Some(dialog) = &self.dialog {
            if self.dialog_state.click(point, dialog.field()) {
                self.dialog_key(KeyCode::Enter.into());
            }
            return true;
        }
        if self.panels[self.active].reviewing() {
            self.panels[self.active].review_click(screen, point);
            return true;
        }
        if self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.has_prompt())
        {
            if !self.with_editor(|editor| editor.click_prompt(point)) {
                self.close_editor();
            }
            return true;
        }
        if let Some(viewer) = self.viewer.as_mut().filter(|viewer| viewer.has_prompt()) {
            viewer.click_prompt(point);
            return true;
        }
        if self.opening.is_some()
            || (self.context() == Context::Panels && self.find_visible() && self.menu.is_none())
        {
            return true;
        }
        self.click_workspace(event, screen)
    }

    fn click_workspace(&mut self, event: MouseEvent, screen: Rect) -> bool {
        let [top, body, _, prompt, keys] = panel_layout(
            screen,
            self.status_height(),
            self.context() == Context::Panels && self.controls.hide_keys,
        );
        if self.context() == Context::Panels
            && event.row == top.y
            && !self.menu.as_ref().is_some_and(classic::Menu::is_modal_list)
        {
            if let Some(group) = classic::group_at(top, event.column) {
                self.open_menu(group);
            }
        } else if let Some(menu) = &mut self.menu {
            if menu.point(screen, event.column, event.row) {
                return self.choose_menu();
            }
            self.menu = None;
        } else if self.context() == Context::Panels
            && self.temp_panels[self.active].is_none()
            && event.row == prompt.y
            && event.column + 1 == prompt.right()
        {
            self.show_command_history();
        } else if event.row == keys.y {
            if let Some(i) = classic::key_cells(keys)
                .position(|r| event.column >= r.x && event.column < r.right())
            {
                return self.key(KeyEvent::new(
                    KeyCode::F(u8::try_from(i + 1).expect("ten keys")),
                    KeyModifiers::NONE,
                ));
            }
        } else if self.context() == Context::Panels
            && !self.console.visible
            && event.row >= body.y
            && event.row < body.bottom()
        {
            self.click_panel(body, event);
        }
        true
    }

    fn click_panel(&mut self, body: Rect, event: MouseEvent) {
        let panels = self.controls.areas(body);
        let side = usize::from(event.column >= panels[1].x);
        if self.controls.hidden == Some(side) || event.row >= panels[side].bottom() {
            return;
        }
        if let Some(panel) = &mut self.temp_panels[side] {
            self.active = side;
            panel.click(panels[side], event.row);
        } else if side != self.active
            && let Some(tree) = &mut self.tree
        {
            tree.click(panels[side], event.row);
        } else if !self.quick_view.enabled() || side == self.active {
            if let Some(tree) = &mut self.tree {
                tree.focused = false;
            }
            self.active = side;
            self.panels[side].select_at(panels[side], event.column, event.row);
        }
    }

    fn toggle_inline(&mut self, key: KeyEvent) -> bool {
        key.code == KeyCode::Char('6')
            && key.modifiers == KeyModifiers::ALT
            && self.graphics.player.toggle()
    }

    fn preview_key(&mut self, key: KeyEvent) -> bool {
        use preview::VideoSeek;
        if !self.console.editing()
            && (self.toggle_inline(key)
                || self.panels[self.active].gallery_key(key, self.quick_view.enabled()))
        {
            self.status.clear();
            return true;
        }
        if !self.quick_view.enabled() {
            return false;
        }
        match (key.code, key.modifiers) {
            (KeyCode::Char('g'), KeyModifiers::CONTROL) => return self.quick_view.git_focus(),
            (KeyCode::Char(ch @ ('[' | ']')), KeyModifiers::NONE) => {
                self.quick_view.page(ch == ']');
            }
            (KeyCode::Char('1'), KeyModifiers::ALT) => self.quick_view.seek(VideoSeek::Start),
            (KeyCode::Char('2'), KeyModifiers::ALT) => self.quick_view.seek(VideoSeek::Middle),
            (KeyCode::Char('3'), KeyModifiers::ALT) => self.quick_view.seek(VideoSeek::End),
            (KeyCode::Char(ch @ ('=' | '-' | '0')), KeyModifiers::ALT) => self.quick_view.zoom(ch),
            (KeyCode::Char('p'), KeyModifiers::CONTROL) => {
                self.status = self.quick_view.play().map_or_else(
                    |e| status_line(&e.to_string()),
                    |launcher| {
                        self.launchers.push(launcher);
                        i18n::tr("Opened video in external player.").into()
                    },
                );
            }
            _ => return false,
        }
        true
    }

    fn find_visible(&self) -> bool {
        self.find.as_ref().is_some_and(|find| find.visible)
    }

    fn show_find(&mut self) {
        self.console.visible = false;
        if let Some(find) = &mut self.find {
            find.visible = true;
            self.active = find.panel;
        } else {
            let panel = &self.panels[self.active];
            self.find = Some(FindSession {
                ui: search_ui::Search::new(panel.folder_location(), panel.selected_folders()),
                panel: self.active,
                visible: true,
            });
        }
    }

    fn search_action(&mut self, action: search_ui::Action) {
        use search_ui::Action;
        if let Action::Reveal(hit) | Action::View(hit) | Action::Edit(hit) = &action
            && let Err(error) = hit.check_local()
        {
            self.search_error(&error.to_string());
            return;
        }
        match action {
            Action::None => {}
            Action::Close => self.find = None,
            Action::Panel => self.open_search_results_panel(),
            Action::Background => {
                if let Some(find) = &mut self.find {
                    find.visible = false;
                }
                self.status.clear();
            }
            Action::Reveal(hit) => {
                let side = self.active;
                let (path, member) = hit.location.parts();
                if let Some(member) = member {
                    let member = member.to_owned();
                    let parent = folders::Location::new(path, member.parent());
                    let load = self.panels[side].folder_loader(parent);
                    self.open(move |cancel| {
                        let mut panel = load(cancel)?;
                        if let (Some(stamp), Some(archive)) = (hit.archive_stamp, panel.archive()) {
                            archive.check_stamp(stamp)?;
                        }
                        panel.reveal(&member)?;
                        Ok(Opened::SearchPanel(side, Box::new(panel)))
                    });
                } else {
                    match self.panels[side].reveal(path) {
                        Ok(()) => {
                            self.active = side;
                            self.finish_reveal(side);
                        }
                        Err(err) => self.search_error(&err.to_string()),
                    }
                }
            }
            Action::Copy(_) | Action::View(_) | Action::Edit(_) if self.job.is_some() => {
                self.search_error(i18n::tr("A file operation is in progress."));
            }
            Action::Copy(hits) => self.prepare_search_copy(&hits),
            Action::View(hit) if hit.directory => {
                self.search_error(i18n::tr("Select a file to view."));
            }
            Action::View(hit) => {
                let (path, member) = hit.location.parts();
                if let Some(member) = member {
                    let outer = path.to_owned();
                    let member = member.to_owned();
                    self.open(move |cancel| {
                        let archive = Archive::open(outer, cancel)?;
                        if let Some(stamp) = hit.archive_stamp {
                            archive.check_stamp(stamp)?;
                        }
                        Ok(Opened::ArchiveView(Arc::new(archive), member))
                    });
                } else if !self.match_association(path, associations::Action::View) {
                    self.view_path(path.to_owned(), None);
                }
            }
            Action::Edit(hit) => {
                let (path, member) = hit.location.parts();
                if hit.directory {
                    self.search_error(i18n::tr("Select a local text file to edit."));
                } else if member.is_some() {
                    self.search_error(i18n::tr("Use F5 to extract before editing."));
                } else if !self.match_association(path, associations::Action::Edit) {
                    self.edit_path(path.to_owned());
                }
            }
        }
    }

    fn prepare_search_copy(&mut self, hits: &[search_worker::SearchHit]) {
        if hits.is_empty() {
            return;
        }
        let target = &self.panels[self.active ^ 1];
        if self.temp_panels[self.active ^ 1].is_some() {
            self.status = i18n::tr("Choose a local destination folder.").into();
        } else if target.zip_directory().is_some()
            && hits.iter().all(|h| h.location.parts().1.is_none())
        {
            let paths = hits
                .iter()
                .map(|h| {
                    h.check_local()?;
                    Ok(h.location.parts().0.to_owned())
                })
                .collect::<io::Result<Vec<_>>>();
            match paths {
                Ok(paths) => self.transfer_sources(Operation::Copy, None, paths, String::new()),
                Err(error) => self.navigation_result(Err(error)),
            }
        } else if let Some(destination) = target.local_directory() {
            self.dialog_state = dialog_ui::State::default();
            self.dialog = Some(if hits.iter().all(|h| h.location.parts().1.is_none()) {
                Dialog::LocalCopy(copy_dialog::LocalCopy::from_hits(
                    hits.to_vec(),
                    destination.to_owned(),
                ))
            } else {
                Dialog::Transfer {
                    operation: Operation::Copy,
                    sources: copy::TransferSources::Results(hits.to_vec()),
                    destination: destination.to_owned(),
                    draft: None,
                }
            });
        } else {
            self.status = i18n::tr("Choose a local destination folder.").into();
        }
        if let Some(find) = &mut self.find {
            if self.dialog.is_some() {
                find.visible = false;
            } else {
                find.ui.set_error(self.status.clone());
            }
        }
    }

    fn open_viewer(&mut self) {
        if self.panel_association(associations::Action::View)
            || self.panels[self.active].toggle_photo()
        {
            return;
        }
        let panel = &self.panels[self.active];
        let Some(path) = panel.file_to_view() else {
            self.status = i18n::tr("Select a file to view.").into();
            return;
        };
        self.view_path(path, panel.archive());
    }

    fn view_path(&mut self, path: PathBuf, archive: Option<Arc<Archive>>) {
        let location = archive.as_ref().map_or_else(
            || folders::Location::new(&path, None),
            |a| folders::Location::new(a.path(), Some(&path)),
        );
        let stamp = archive.as_ref().map(|a| a.stamp());
        if let Some(i) = self.parked.iter().position(|screen| {
            matches!(screen, screens::Screen::View(viewer) if viewer.location() == &location && viewer.archive_stamp() == stamp)
        }) {
            self.switch_screen(i + 1);
            return;
        }
        self.status = i18n::format("Opening {0}", &[&display_path(&path)]);
        self.open(move |cancel| {
            if let Some(archive) = archive {
                ViewerFile::from_archive(&archive, &path, cancel)
            } else {
                ViewerFile::open(path)
            }
            .map(Opened::Viewer)
        });
    }

    fn open_editor(&mut self, modifiers: KeyModifiers) {
        if modifiers == KeyModifiers::SHIFT {
            self.ask_edit_file();
            return;
        }
        if self.panel_association(associations::Action::Edit) {
            return;
        }
        let panel = &self.panels[self.active];
        if panel.local_directory().is_none() {
            self.status = i18n::tr("Use F5 to extract before editing.").into();
            return;
        }
        let Some(path) = panel.file_to_view() else {
            self.status = i18n::tr("Select a local text file to edit.").into();
            return;
        };
        self.edit_path(path);
    }

    fn edit_path(&mut self, path: PathBuf) {
        self.open_named_editor(path, false);
    }

    fn open_named_editor(&mut self, path: PathBuf, create: bool) {
        if self.resume_editor(&path, None) {
            return;
        }
        self.status = i18n::format("Opening editor for {0}", &[&display_path(&path)]);
        self.open(move |_| match Editor::open(path.clone()) {
            Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                Editor::new_file(path).map(Box::new).map(Opened::Editor)
            }
            editor => editor.map(Box::new).map(Opened::Editor),
        });
    }

    fn close_editor(&mut self) {
        self.editor = None;
        if self.standalone {
            if !self.parked.is_empty() {
                self.switch_screen(self.parked.len());
            }
            return;
        }
        self.recorded_editor = None;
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
        self.opening = Some(Opening {
            cancel,
            task,
            upload_summary: None,
        });
    }

    fn finish_open(&mut self, opened: io::Result<Opened>) {
        let opening = self.opening.take();
        if let Some(summary) = opening.as_ref().and_then(|o| o.upload_summary.as_ref()) {
            self.status.clone_from(summary);
            if let Err(error) = &opened {
                self.status.push('\n');
                self.status.push_str(&i18n::format(
                    "Refresh failed: {0}",
                    &[&status_line(&error.to_string())],
                ));
                return;
            }
        }
        let committed = opening.as_ref().is_some_and(|o| o.upload_summary.is_some())
            || matches!(&opened, Ok(Opened::Sets(reply)) if reply.committed());
        if !committed && opening.is_some_and(|opening| opening.cancel.load(Relaxed)) {
            self.status = i18n::tr("Open cancelled.").into();
            return;
        }
        self.apply_opened(opened);
    }

    fn apply_opened(&mut self, opened: io::Result<Opened>) {
        match opened {
            Ok(Opened::Batch(batch)) => {
                self.batch = Some(batch::Form::new(batch));
                self.status.clear();
            }
            Ok(Opened::ProviderDirectory(levels, entries)) => {
                if let Some(browser) = &mut self.provider_browser {
                    browser.enter(levels, entries);
                }
            }
            Ok(Opened::Sets(reply)) => self.finish_sets(reply),
            Ok(Opened::Upload(plan)) => self.show_dialog(Dialog::Upload(plan)),
            Ok(Opened::SafeChanged) => self.status = i18n::tr("Safe updated.").into(),
            Ok(Opened::ProviderView(file)) => {
                if let Some(browser) = &mut self.provider_browser {
                    browser.show_viewer(file);
                }
            }
            Ok(Opened::CommandCompletions(start, words)) => self.command_completions(start, words),
            Ok(Opened::TreeChildren(children)) => {
                if let Some(tree) = &mut self.tree {
                    tree.insert(children);
                }
                self.status.clear();
            }
            Ok(Opened::VolumeMenu(side, roots)) => {
                self.menu = Some(classic::Menu::volumes(
                    side,
                    roots,
                    self.panels[side].last_local_directory(),
                ));
                self.status.clear();
            }
            Ok(Opened::Temporary(side, panel)) => self.mount_results(side, *panel),
            Ok(Opened::SearchPanel(side, panel)) => {
                self.active = side;
                self.panels[side] = *panel;
                self.finish_reveal(side);
            }
            Ok(Opened::ArchiveView(archive, member)) => self.view_path(member, Some(archive)),
            Ok(Opened::Reread(side, archive)) => {
                self.panels[side].reread_archive(&archive);
                self.status.clear();
                self.quick_view.invalidate();
            }
            Ok(Opened::Folder(side, panel)) => {
                self.controls.hidden = None;
                self.temp_panels[side] = None;
                if let Some(panel) = panel {
                    self.panels[side] = *panel;
                }
                self.console.visible = false;
                if side != self.active {
                    self.tree = None;
                    self.quick_view
                        .set_mode(crate::quick_view::ViewMode::Hidden);
                }
                self.status.clear();
            }
            Ok(Opened::Archive(archive)) => {
                self.status = if archive.is_zip() {
                    i18n::tr("ZIP archive · F3 View · F5 Extract · F8 Delete").into()
                } else {
                    i18n::tr("Read-only archive · F3 View · F5 Extract to the other panel").into()
                };
                self.panels[self.active].mount(archive);
            }
            Ok(Opened::Viewer(viewer)) => {
                let viewer = Viewer::new(viewer);
                self.record_document(&screens::DocumentEntry::View(viewer.location().clone()));
                self.viewer = Some(viewer);
            }
            Ok(Opened::Editor(editor)) => {
                // Keep the old buffer until opening its replacement has succeeded.
                self.parked.retain(|screen| {
                    !matches!(screen, screens::Screen::Edit(old)
                    if !old.dirty() && old.path() == editor.path())
                });
                if self.viewer.is_some() {
                    self.switch_screen(0);
                }
                self.editor = Some(editor);
                self.status.clear();
            }
            Err(error) => {
                self.status = status_line(&error.to_string());
                if let Some(viewer) = &mut self.viewer {
                    viewer.set_notice(self.status.clone());
                }
                if let Some(find) = self.find.as_mut().filter(|f| f.visible) {
                    find.ui.set_error(self.status.clone());
                }
            }
        }
    }

    fn copy_cursor(&mut self) {
        let panel = &self.panels[self.active];
        let mut sources = panel.sources_for(TargetScope::Cursor);
        if sources.is_empty() {
            self.status = i18n::tr("Select a file or directory.").into();
        } else if panel.local_directory().is_some()
            && self.panels[self.active ^ 1].local_directory().is_some()
        {
            let source = sources.remove(0);
            let input = source
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_owned();
            self.dialog = Some(Dialog::Name {
                action: NamedAction::CopyCursor(source),
                input,
            });
        } else {
            self.transfer_sources(Operation::Copy, panel.archive(), sources, String::new());
        }
    }

    fn transfer(&mut self, operation: Operation) {
        let source = &self.panels[self.active];
        self.transfer_sources(
            operation,
            source.archive(),
            source.sources(),
            source.filter().to_owned(),
        );
    }

    fn transfer_sources(
        &mut self,
        operation: Operation,
        archive: Option<Arc<Archive>>,
        sources: Vec<PathBuf>,
        filter: String,
    ) {
        if self.temp_panels[self.active ^ 1].is_some() {
            self.status = i18n::tr("Choose a local destination folder.").into();
            return;
        }
        let target = &self.panels[self.active ^ 1];
        if let Some((mounted, directory)) = target.zip_directory() {
            if !matches!(operation, Operation::Copy) || archive.is_some() {
                self.status = i18n::tr("Use F5 from a local panel to add files to a ZIP.").into();
            } else if sources.is_empty() {
                self.status = i18n::tr("Select a file or directory to add.").into();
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
            return;
        }
        let Some(destination) = target.local_directory() else {
            self.status = i18n::tr("The destination archive is read-only.").into();
            return;
        };
        if archive.is_some() && matches!(operation, Operation::Move) {
            self.status =
                i18n::tr("Moving archive members is unavailable. Use F5 to extract.").into();
            return;
        }
        if sources.is_empty() {
            self.status = i18n::tr("Select a file or directory.").into();
            return;
        }
        if matches!(operation, Operation::Copy) && archive.is_none() {
            self.dialog = Some(Dialog::LocalCopy(copy_dialog::LocalCopy::new(
                sources,
                destination.to_path_buf(),
                filter,
            )));
            return;
        }
        self.dialog = Some(Dialog::Transfer {
            operation,
            sources: copy::TransferSources::Panel {
                archive,
                paths: sources,
            },
            destination: destination.to_path_buf(),
            draft: None,
        });
    }

    fn confirm_local_copy(&mut self, mut copy: copy_dialog::LocalCopy, state: dialog_ui::State) {
        let cwd = self.panels[self.active].last_local_directory();
        match copy.prepare(cwd) {
            Ok((targets, mask)) => self.start_job(Operation::Copy, copy.start(targets, mask)),
            Err(error) => {
                copy.error = Some(error.to_string());
                self.dialog_state = state;
                self.dialog = Some(Dialog::LocalCopy(copy));
            }
        }
    }

    fn confirm_transfer(
        &mut self,
        operation: Operation,
        sources: copy::TransferSources,
        destination: PathBuf,
        draft: Option<String>,
    ) {
        let destination = match draft {
            Some(input) if input.is_empty() => {
                self.status = i18n::tr("Enter a destination directory.").into();
                return;
            }
            Some(input) if matches!(sources, copy::TransferSources::Sftp(..)) => {
                destination.join(input)
            }
            Some(input) => self.panels[self.active].last_local_directory().join(input),
            None => destination,
        };
        let job = sources.start(operation, destination);
        self.start_job(operation, job);
    }

    fn rename(&mut self, scope: TargetScope) {
        let panel = &self.panels[self.active];
        if panel.local_directory().is_none() {
            self.status = if panel.zip_directory().is_some() {
                i18n::tr("Rename a local copy and use F5 to add it to the ZIP.").into()
            } else {
                i18n::tr("The archive is read-only.").into()
            };
            return;
        }
        let mut sources = panel.listed_sources_for(scope);
        let (Some((path, inode)), None) = (sources.next(), sources.next()) else {
            self.status = i18n::tr("Select one item to rename.").into();
            return;
        };
        match copy::RenameSource::capture(path, inode) {
            Ok(source) => {
                self.dialog = Some(Dialog::Name {
                    action: NamedAction::Rename(Box::new(source)),
                    input: String::new(),
                });
            }
            Err(error) => self.status = status_line(&error.to_string()),
        }
    }

    fn make_directory(&mut self) {
        if let Some(parent) = self.panels[self.active].local_directory() {
            self.dialog = Some(Dialog::Name {
                action: NamedAction::Directory(parent.to_path_buf()),
                input: String::new(),
            });
        } else if self.panels[self.active].zip_directory().is_some() {
            self.status = i18n::tr("Use F5 to add a local directory to the ZIP.").into();
        } else {
            self.status = i18n::tr("The archive is read-only.").into();
        }
    }

    fn delete(&mut self, scope: TargetScope, permanently: bool) {
        let panel = &self.panels[self.active];
        let zip = panel.zip_directory();
        if panel.local_directory().is_none() && zip.is_none() {
            self.status = i18n::tr("The archive is read-only.").into();
            return;
        }
        if let Some((archive, _)) = zip {
            let members = panel.sources_for(scope);
            if !members.is_empty() {
                self.dialog = Some(Dialog::Zip {
                    archive: Arc::clone(archive),
                    change: Change::Delete {
                        path: archive.path().to_path_buf(),
                        members,
                    },
                });
                return;
            }
        } else {
            match panel.removal_targets(scope) {
                Ok(targets) if !targets.is_empty() => {
                    self.dialog = Some(if permanently {
                        Dialog::Delete(targets)
                    } else {
                        Dialog::Trash(targets)
                    });
                    return;
                }
                Err(error) => {
                    self.status = status_line(&error.to_string());
                    return;
                }
                Ok(_) => {}
            }
        }
        self.status = i18n::tr("Select a file or directory to delete.").into();
    }

    fn create_archive(&mut self) {
        let [source, target] = [&self.panels[self.active], &self.panels[self.active ^ 1]];
        if let (Some(_), Some(destination)) = (source.local_directory(), target.local_directory()) {
            let sources = source.sources();
            if sources.is_empty() {
                self.status = i18n::tr("Select a file or directory to archive.").into();
            } else {
                self.dialog = Some(Dialog::Name {
                    action: NamedAction::CreateArchive {
                        format: zip_write::Format::Zip,
                        destination: destination.to_path_buf(),
                        sources,
                    },
                    input: String::new(),
                });
            }
        } else {
            self.status = i18n::tr("Creating an archive requires two local panels.").into();
        }
    }

    fn enter_panel(&mut self) -> io::Result<()> {
        if self.panel_association(associations::Action::Open) {
            return Ok(());
        }
        if let Some(path) = self.panels[self.active].archive_candidate() {
            if self.job.is_none() {
                self.status = i18n::format("Opening archive {0}", &[&display_path(&path)]);
                self.open(move |cancel| Archive::open(path, cancel).map(Opened::Archive));
            }
        } else if let Some(path) = self.panels[self.active].enter()? {
            self.launchers
                .push(desktop::Launcher::start(desktop::OPENER.as_ref(), &path)?);
            self.status = i18n::format("Opening {0}", &[&display_path(&path)]);
        }
        Ok(())
    }

    fn reap_launchers(&mut self) {
        self.launchers
            .retain_mut(|launcher| match launcher.finished() {
                Ok(done) => !done,
                Err(error) => {
                    self.status = status_line(&error.to_string());
                    false
                }
            });
    }

    fn navigation_result(&mut self, result: io::Result<()>) {
        if let Err(error) = result {
            self.status = status_line(&error.to_string());
        }
    }

    fn dialog_key(&mut self, key: KeyEvent) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let mut state = std::mem::take(&mut self.dialog_state);
        let controls = dialog.controls();
        let Some(key) = state.key(controls, key) else {
            self.dialog_state = state;
            self.dialog = Some(dialog);
            return;
        };
        if let Dialog::UploadConflict { respond, .. } = &dialog
            && let Some(choice) = collision_key(key.code, false, false)
        {
            let _ = respond.send(choice);
            return;
        }
        if let Dialog::Collision {
            regular,
            remember,
            respond,
            ..
        } = &dialog
            && let Some(decision) = collision_key(key.code, *regular, *remember)
        {
            let _ = respond.send(decision);
            return;
        }
        if matches!(dialog, Dialog::Mask { .. }) && matches!(key.code, KeyCode::F(4 | 5))
            || matches!(dialog, Dialog::Filter(_))
                && matches!(key.code, KeyCode::Enter | KeyCode::F(6 | 8))
        {
            self.filter_key(dialog, key.code);
            return;
        }
        let option_changed = match &mut dialog {
            Dialog::Name {
                action: NamedAction::Recursive(selected),
                ..
            } if key.code == KeyCode::F(6) => {
                *selected = !*selected;
                state.focus_field();
                true
            }
            Dialog::Name {
                action: NamedAction::CreateArchive { format, .. },
                ..
            } if key.code == KeyCode::F(6) => {
                *format = format.next();
                true
            }
            Dialog::Name {
                action: NamedAction::Link(plan),
                ..
            } if key.code == KeyCode::F(6) => {
                plan.toggle();
                true
            }
            Dialog::Attributes(form) if key.code == KeyCode::F(6) => {
                form.next();
                state = dialog_ui::State::default();
                true
            }
            Dialog::Collision {
                regular: true,
                remember,
                ..
            } if matches!(key.code, KeyCode::Char('m' | 'M')) => {
                *remember = !*remember;
                state = dialog_ui::State::default();
                true
            }
            Dialog::LocalCopy(copy) => copy.option(key, &mut state),
            _ => false,
        };
        if option_changed {
            self.dialog_state = state;
            self.dialog = Some(dialog);
            return;
        }
        if controls.field
            && state.focus(controls) == 0
            && !matches!(key.code, KeyCode::Enter | KeyCode::Esc)
        {
            dialog.edit(&mut state, key);
            self.dialog_state = state;
            self.dialog = Some(dialog);
            return;
        }
        self.apply_dialog(dialog, state, key);
    }

    fn apply_dialog(&mut self, dialog: Dialog, state: dialog_ui::State, key: KeyEvent) {
        let confirm = matches!(key.code, KeyCode::Enter | KeyCode::Char('y' | 'Y'));
        match dialog {
            Dialog::Attributes(mut form) if key.code == KeyCode::Enter => match form.start() {
                Ok(job) => self.start_job(Operation::Attributes, Ok(job)),
                Err(error) => {
                    form.set_error(error.to_string());
                    self.dialog_state = state;
                    self.dialog = Some(Dialog::Attributes(form));
                }
            },
            Dialog::Upload(plan) if key.code == KeyCode::Enter => {
                self.start_job(Operation::Upload, copy::start_upload(plan));
            }
            Dialog::Update(_) if key.code == KeyCode::Esc => self.defer_update(),
            Dialog::Update(offer) if key.code == KeyCode::Enter => self.accept_update(offer),
            Dialog::Update(offer) if key.code == KeyCode::F(12) => self.skip_update(&offer),
            Dialog::Compare
                if matches!(
                    key.code,
                    KeyCode::Enter | KeyCode::Char('s' | 'S' | 'c' | 'C')
                ) =>
            {
                let mode = if matches!(key.code, KeyCode::Char('c' | 'C')) {
                    Mode::Contents
                } else {
                    Mode::Metadata
                };
                self.start_comparison(mode);
            }
            Dialog::CommandParameter {
                mut pending, input, ..
            } if key.code == KeyCode::Enter => {
                pending.answer(input);
                self.continue_command(pending);
            }
            Dialog::Mask { action, input } if key.code == KeyCode::Enter => {
                self.apply_mask(action, input);
            }
            Dialog::LocalCopy(copy) if confirm => self.confirm_local_copy(copy, state),
            Dialog::Transfer {
                operation: Operation::Move,
                ref sources,
                ..
            } if sources.len() == 1 && matches!(key.code, KeyCode::Char('r' | 'R')) => {
                self.rename(TargetScope::Selection);
            }
            Dialog::Transfer {
                operation,
                sources,
                destination,
                draft,
            } if confirm => {
                self.confirm_transfer(operation, sources, destination, draft);
            }
            Dialog::Trash(sources) if matches!(key.code, KeyCode::Char('y' | 'Y')) => {
                self.start_job(Operation::Trash, copy::start_trash(sources));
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
                self.start_zip(change, archive);
            }
            Dialog::UploadConflict { respond, .. }
            | Dialog::Collision {
                regular: true,
                remember: false,
                respond,
                ..
            } if matches!(key.code, KeyCode::Char('r' | 'R')) => {
                self.dialog = Some(Dialog::Name {
                    action: NamedAction::CopyName(respond),
                    input: String::new(),
                });
            }
            _ if key.code == KeyCode::Esc => {}
            Dialog::Name { action, input } if key.code == KeyCode::Enter => {
                self.apply_name(action, input);
            }
            Dialog::LocalCopy(_)
            | Dialog::Transfer { .. }
            | Dialog::Trash(_)
            | Dialog::Delete(_)
            | Dialog::Zip { .. }
                if matches!(key.code, KeyCode::Char('n' | 'N')) => {}
            other => {
                self.dialog_state = state;
                self.dialog = Some(other);
            }
        }
    }

    fn start_comparison(&mut self, mode: Mode) {
        if matches!(mode, Mode::Recursive { .. })
            && (self.temp_panels.iter().any(Option::is_some)
                || self.panels.iter().any(|p| p.local_directory().is_none()))
        {
            self.status = i18n::tr("Open a local folder in each panel.").into();
            return;
        }
        match CompareJob::start(&self.panels, mode) {
            Ok(comparison) => {
                self.comparing = Some(comparison);
                self.status = i18n::tr("Comparing folders…  Esc cancels").into();
            }
            Err(error) => {
                self.status = i18n::format("Compare: {0}", &[&status_line(&error.to_string())]);
            }
        }
    }

    fn apply_mask(&mut self, action: MaskAction, input: String) {
        let panel = &mut self.panels[self.active];
        if action == MaskAction::Filter {
            let result = panel.set_filter(input);
            self.navigation_result(result);
        } else if input.is_empty() {
            self.status = i18n::tr("Enter a file mask. Use * for all files.").into();
        } else {
            let mark = action == MaskAction::Mark;
            match panel.select_mask(input, mark) {
                Ok(count) => {
                    let label = if mark {
                        "{0} matching files marked"
                    } else {
                        "Unmarked: {0}"
                    };
                    self.status = i18n::format(label, &[&count]);
                }
                Err(error) => self.navigation_result(Err(error)),
            }
        }
    }

    fn apply_name(&mut self, action: NamedAction, input: String) {
        match action {
            NamedAction::Recursive(selected) => {
                let depth = if input.is_empty() {
                    None
                } else if let Ok(n) = input.parse::<u16>() {
                    Some(n)
                } else {
                    self.status = i18n::tr("Enter a depth from 0 to 65535 or leave blank.").into();
                    return;
                };
                self.start_comparison(Mode::Recursive { selected, depth });
            }
            NamedAction::ApplyCommand(paths) => self.apply_command(&input, paths),
            NamedAction::CopyName(respond) => {
                let _ = respond.send(Decision::Rename(input));
            }
            NamedAction::WorkingSet => self.save_set(&input, None),
            NamedAction::Macro(steps) => self.save_macro(input, steps),
            NamedAction::Link(plan) => self.start_job(Operation::Links, plan.start(&input)),
            NamedAction::EditFile(directory) => {
                if input.is_empty() || input.ends_with('/') {
                    self.status = i18n::tr("enter a file name").into();
                } else {
                    self.open_named_editor(directory.join(input), true);
                }
            }
            NamedAction::Shortcut(slot) => {
                let result = self.edit_folder_shortcut(slot, &input);
                self.navigation_result(result);
            }
            NamedAction::CopyCursor(source) => {
                if input.is_empty() {
                    self.status = i18n::tr("missing file name").into();
                    return;
                }
                let target = source
                    .parent()
                    .expect("panel entry has a parent")
                    .join(input);
                self.start_job(Operation::Copy, copy::start_named(source, target));
            }
            NamedAction::Rename(source) => {
                self.start_job(Operation::Move, source.start(input.into()));
            }
            NamedAction::Directory(parent) => match copy::mkdir(&parent, input.as_ref()) {
                Ok(()) => {
                    self.status = i18n::format(
                        "Created directory {0}",
                        &[&display_path(&parent.join(input))],
                    );
                    if let Some(error) = self.refresh_panels() {
                        self.navigation_result(Err(error));
                    }
                }
                Err(error) => {
                    self.status = i18n::format(
                        "Could not create directory: {0}",
                        &[&status_line(&error.to_string())],
                    );
                }
            },
            NamedAction::CreateArchive {
                format,
                destination,
                sources,
            } => {
                let Ok(name) = format.filename(&input) else {
                    self.status = i18n::tr("Enter one archive file name.").into();
                    return;
                };
                let path = destination.join(name);
                let job = copy::start_counted("farma-pack", move |cancel| {
                    format.create(path, sources, cancel)
                });
                self.start_job(Operation::Archive(format), job);
            }
        }
    }

    fn start_zip(&mut self, change: Change, archive: Arc<Archive>) {
        let (send, receive) = sync_channel(1);
        let job = copy::start_counted("farma-zip", move |cancel| {
            let changed = zip_write::apply(change, cancel, Some(&archive))?;
            let _ = send.send(Archive::open(archive.path().to_path_buf(), cancel));
            Ok(changed)
        });
        if job.is_ok() {
            self.zip_index = Some(receive);
        }
        self.start_job(Operation::Archive(zip_write::Format::Zip), job);
    }

    fn start_job(&mut self, operation: Operation, job: io::Result<Job>) {
        match job {
            Ok(job) => self.job = Some((operation, job)),
            Err(error) => {
                self.status =
                    i18n::format("{0} could not start: {1}", &[&operation.label(), &error]);
            }
        }
    }

    fn cancel_job(&self) {
        if let Some((_, job)) = &self.job {
            job.cancel.store(true, Relaxed);
        }
    }

    fn poll_job(&mut self) {
        if let Some(result) = self
            .comparing
            .as_mut()
            .and_then(|job| job.poll(&mut self.panels))
        {
            self.comparing = None;
            self.status = match result {
                Ok(Comparison::Marked([left, right])) => i18n::format(
                    "Compare finished · {0} left marked · {1} right marked",
                    &[&left, &right],
                ),
                Ok(Comparison::Differences(tree)) if tree.len() == 0 => {
                    i18n::tr("No differences found.").into()
                }
                Ok(Comparison::Differences(tree)) => {
                    self.differences = Some(temp_panel::Differences::new(tree));
                    String::new()
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    i18n::tr("Comparison cancelled").into()
                }
                Err(error) => i18n::format("Compare: {0}", &[&status_line(&error.to_string())]),
            };
        }
        let Some((operation, job)) = &self.job else {
            return;
        };
        match job.events.try_recv() {
            Ok(CopyEvent::Conflict {
                regular,
                target,
                respond,
            }) if !job.cancel.load(Relaxed) => {
                self.help = None;
                self.dialog_state = dialog_ui::State::default();
                self.dialog = Some(if matches!(operation, Operation::Upload) {
                    Dialog::UploadConflict { target, respond }
                } else {
                    Dialog::Collision {
                        regular,
                        remember: false,
                        target,
                        respond,
                    }
                });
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
        self.dialog_state = dialog_ui::State::default();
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
            if !report.cancelled
                && report.errors.is_empty()
                && report.skipped == 0
                && let Some(browser) = &mut self.provider_browser
            {
                if matches!(operation, Operation::Upload) {
                    self.panels[self.active ^ 1].clear_marks();
                } else {
                    browser.clear_marks();
                }
            }
            let mut status = operation.summary(&report);
            if let Some(detail) = report.errors.first().or_else(|| report.notes.first()) {
                self.console
                    .record_report(&status, report.errors.iter().chain(&report.notes));
                if let Some(binding) = self
                    .profile
                    .settings
                    .keymap
                    .actions(Context::Panels)
                    .find(|binding| binding.id == "console" && !binding.keys.is_empty())
                {
                    status.push_str(" · ");
                    status.push_str(&i18n::format("{0} for details", &[&binding.keys]));
                }
                status.push('\n');
                status.push_str(&status_line(detail));
            } else if let Some(error) = refresh_error {
                status.push('\n');
                status.push_str(&i18n::format(
                    "Refresh failed: {0}",
                    &[&status_line(&error.to_string())],
                ));
            }
            if matches!(operation, Operation::Upload)
                && report.copied > 0
                && report.errors.is_empty()
            {
                self.refresh_sftp();
                if let Some(opening) = &mut self.opening {
                    opening.upload_summary = Some(status);
                    return;
                }
            }
            status
        } else {
            i18n::format(
                "{0} worker stopped unexpectedly. Review the panels.",
                &[&operation.label()],
            )
        };
    }

    fn shutdown(&mut self) {
        self.find = None;
        if let Some(job) = self.comparing.take() {
            job.cancel();
        }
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
        if self.standalone {
            return;
        }
        let paths = self
            .panels
            .each_ref()
            .map(|panel| panel.last_local_directory().to_path_buf());
        if let Err(error) = self.profile.save(paths) {
            eprintln!(
                "{}",
                i18n::format("Farma could not save panel locations: {0}", &[&error])
            );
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
    let mut child_status = signal(SignalKind::child())?;
    let mut next_progress = Instant::now() + JOB_REFRESH;
    loop {
        if app.standalone && app.viewer.is_none() && app.editor.is_none() {
            return Ok(());
        }
        if let Some(launch) = app.console.foreground.take() {
            app.graphics.clear()?;
            // The event stream is idle while the child owns the terminal. Recreating it
            // wakes the shared input poller and can swallow the first key after return.
            let result = launch.run(terminal).await;
            app.status = match result {
                Err(error) => {
                    i18n::format("Terminal shell: {0}", &[&status_line(&error.to_string())])
                }
                Ok(status) if !status.success() => i18n::format("Shell {0}", &[&status]),
                Ok(_) => String::new(),
            };
            if let Some(error) = app.refresh_panels() {
                app.navigation_result(Err(error));
            }
            app.quick_view.invalidate();
        }
        if app.quick_view.enabled()
            && !app.panels[app.active].reviewing()
            && app.controls.hidden.is_none()
            && app.temp_panels.iter().all(Option::is_none)
            && !app.console.visible
            && app.editor.is_none()
            && app.viewer.is_none()
            && app.opening.is_none()
            && !app.find_visible()
        {
            app.quick_view.update(&app.panels[app.active]);
        } else {
            app.quick_view.suspend();
        }
        app.tick_background();
        app.prepare_graphics();
        terminal.draw(|frame| app.draw(frame))?;
        app.graphics.finish_frame()?;
        if !app.standalone {
            app.observe_folders();
        }
        let elapsed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let clock_wait = Duration::from_millis(60_000 - (elapsed % 60_000) as u64);
        tokio::select! {
            _ = child_status.recv(), if !app.launchers.is_empty() => {
                app.reap_launchers();
            },
            () = tokio::time::sleep(clock_wait) => {},
            event = input.next() => match event.transpose()? {
                Some(Event::Key(key)) => {
                    if !app.key(key) && !app.guard_unsaved() {
                        return Ok(());
                    }
                },
                Some(Event::Mouse(mouse)) => {
                    if !app.mouse(mouse, terminal.get_frame().area()) && !app.guard_unsaved() {return Ok(());}
                }
                Some(Event::Paste(text)) => app.paste(&zeroize::Zeroizing::new(text)),
                Some(_) => {},
                None => return Ok(()),
            },
            () = sleep_until(next_progress),
                if app.updates.busy() || app.console.running() || app.job.is_some() || app.comparing.is_some() || app.graphics.player.pending() || app.quick_view.pending() || app.panels.iter().any(Panel::gallery_pending) || app.editor.as_ref().is_some_and(|editor| editor.has_pending()) || app.find.as_ref().is_some_and(|f| f.ui.running()) || app.viewer.as_ref().is_some_and(Viewer::has_pending) =>
            {
                if let Some(viewer) = &mut app.viewer {
                    viewer.poll();
                }
                if let Some(find) = &mut app.find {
                    find.ui.poll();
                }
                if let Some(editor) = &mut app.editor {
                    editor.poll();
                } else {
                    app.poll_job();
                }
                app.poll_console();
                next_progress = Instant::now() + JOB_REFRESH;
            },
            result = async { (&mut app.opening.as_mut().expect("opening task").task).await }, if app.opening.is_some() => {
                app.finish_open(result.map_err(io::Error::other).and_then(|opened| opened));
            },
            _ = terminate.recv() => return Ok(()),
            _ = interrupt.recv() => {
                if !app.interrupt() && !app.guard_unsaved() {
                    return Ok(());
                }
            },
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    if let Some(socket) = env::var_os("FARMA_ASKPASS_SOCKET") {
        return sftp::askpass(socket);
    }
    let mut args = env::args_os().skip(1).peekable();
    if !matches!(
        args.peek().and_then(|arg| arg.to_str()),
        Some("-V" | "--version")
    ) {
        settings::preferred_language().activate();
    }
    let mut direct = None;
    match args.peek().and_then(|arg| arg.to_str()) {
        Some("-h" | "--help") => {
            println!(
                "{}\n\n{}\n{}\n{}",
                i18n::tr(USAGE),
                i18n::tr("F1 or Alt+H opens contextual help."),
                i18n::tr("Set FARMA_HOME to choose the profile directory."),
                i18n::tr("Run farma --version to print the installed version.")
            );
            println!(
                "{}",
                i18n::tr("Run farma --doctor to check video and PDF preview tools.")
            );
            println!("{}", i18n::tr(DIRECT_USAGE));
            println!("{}", i18n::tr(safe::USAGE));
            return Ok(());
        }
        Some("-V" | "--version") => {
            println!("farma {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--doctor") if env::args_os().len() == 2 => {
            if !preview::doctor()? {
                std::process::exit(1);
            }
            return Ok(());
        }
        Some(flag)
            if flag == "-v"
                || flag == "-e"
                || flag
                    .strip_prefix("-e")
                    .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit())) =>
        {
            let invalid = || io::Error::new(io::ErrorKind::InvalidInput, i18n::tr(DIRECT_USAGE));
            let position = flag.strip_prefix("-e");
            if let Some(s) = position.filter(|s| !s.is_empty()) {
                let (line, column) = s.split_once(':').unwrap_or((s, "1"));
                if [line, column]
                    .iter()
                    .any(|p| p.parse::<usize>().unwrap_or(0) == 0)
                {
                    return Err(invalid());
                }
            }
            direct = Some(position.map(str::to_owned));
            args.next();
            if args.len() != 1 {
                return Err(invalid());
            }
        }
        Some("--safe") => return safe::command(),
        Some("--") => {
            args.next();
        }
        Some(agent_runs::FLAG) if env::args_os().len() == 2 => return agent_runs::worker(),
        Some(processes::FLAG) if env::args_os().len() == 2 => return processes::worker(),
        Some("--kubernetes-provider") if env::args_os().len() == 2 => return kubernetes::worker(),
        Some("--docker-provider") if env::args_os().len() == 2 => return docker::worker(),
        Some("--search-results-provider") if env::args_os().len() == 2 => {
            return plugins::search_provider_worker();
        }
        Some("--archive-worker") if env::args_os().len() == 2 => return archive::worker(),
        _ => {}
    }
    let [left, right] = [args.next(), args.next()];
    if args.next().is_some() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, i18n::tr(USAGE)));
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            i18n::tr("A terminal is required."),
        ));
    }
    let mut left = left;
    let opened = direct
        .map(|position| {
            open_direct(
                left.take().expect("checked file argument"),
                position.as_deref(),
            )
        })
        .transpose()?;
    run_ui(left, right, opened).await
}

fn open_direct(file: OsString, position: Option<&str>) -> io::Result<Opened> {
    let path = std::path::absolute(file)?;
    Ok(if let Some(position) = position {
        let mut editor = match Editor::open(path.clone()) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Editor::new_file(path)?,
            result => result?,
        };
        if !position.is_empty() {
            editor.go_to_line(position);
        }
        Opened::Editor(Box::new(editor))
    } else {
        Opened::Viewer(ViewerFile::open(path)?)
    })
}

async fn run_ui(
    left: Option<std::ffi::OsString>,
    right: Option<std::ffi::OsString>,
    opened: Option<Opened>,
) -> io::Result<()> {
    let profile = Profile::load()?;
    let [remembered_left, remembered_right] = &profile.state.panels;
    let panels = if opened.is_some() {
        std::array::from_fn(|_| Panel::inactive())
    } else {
        [
            starting_panel(left, remembered_left.as_ref())?,
            starting_panel(right, remembered_right.as_ref())?,
        ]
    };
    let footers = Footers::new(&profile.settings.keymap);
    let status = profile
        .warning
        .as_deref()
        .map(status_line)
        .unwrap_or_default();
    let mut quick_view = QuickView::new();
    if profile.settings.quick_view {
        quick_view.set_mode(ViewMode::Preview);
    }
    let mut console = console::Console::default();
    console.persist_history(profile.settings.remember_commands);
    let mut app = App {
        standalone: opened.is_some(),
        parked: Vec::new(),
        recorded_editor: None,
        console,
        profile,
        footers,
        menu: None,
        menu_path: Vec::new(),
        customization: None,
        find: None,
        temp_panels: [None, None],
        fast_find: None,
        folder_menu: None,
        last_folders: [None, None],
        updates: updates::Updates::new(),

        console_panel: 0,
        controls: panel_controls::Controls::default(),
        dialog_state: dialog_ui::State::default(),
        help: None,
        recording: None,
        plugins: None,
        provider_browser: None,
        comparing: None,
        batch: None,
        differences: None,
        panels,
        active: 0,
        dialog: None,
        job: None,
        viewer: None,
        editor: None,
        opening: None,
        quick_view,
        graphics: quick_view::images::Graphics::new(),
        tree: None,
        launchers: Vec::new(),
        zip_index: None,
        status,
    };
    if let Some(document) = opened {
        app.finish_open(Ok(document));
    }
    let mut terminal = ratatui::try_init().inspect_err(|_| {
        let _ = ratatui::try_restore();
    })?;
    let paste = BracketedPaste;
    if let Err(error) = execute!(io::stdout(), EnableBracketedPaste, EnableMouseCapture) {
        drop(paste);
        let _ = ratatui::try_restore();
        return Err(error);
    }
    let result = run(&mut terminal, &mut app).await;
    let graphics = app.graphics.clear();
    drop(paste);
    let restore = ratatui::try_restore();
    app.shutdown();
    result.and(graphics).and(restore)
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

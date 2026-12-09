mod copy;
mod panels;

use std::env;
use std::fmt::Write as _;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{SyncSender, TryRecvError};
use std::time::Duration;

use crossterm::event::{Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use futures_util::StreamExt;
use ratatui::layout::{Constraint, Layout};
use ratatui::prelude::Frame;
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};
use tokio::signal::unix::{SignalKind, signal};
use tokio::time::{Instant, sleep_until};

use copy::{Decision, Event as CopyEvent, Job, Report};
use panels::{Panel, display_path};

const USAGE: &str = "Usage: farma [--] [LEFT [RIGHT]]";
const KEYS: &str =
    "Tab Switch  ↑/↓ Move  Enter Open  Backspace Up  Space Mark  F5 Copy  Esc Cancel  F10 Quit";
const COPY_REFRESH: Duration = Duration::from_millis(50);

enum Dialog {
    Copy {
        sources: Vec<PathBuf>,
        destination: PathBuf,
    },
    Collision {
        target: PathBuf,
        respond: SyncSender<Decision>,
    },
}

struct App {
    panels: [Panel; 2],
    active: usize,
    dialog: Option<Dialog>,
    job: Option<Job>,
    status: String,
}

impl App {
    fn draw(&mut self, frame: &mut Frame) {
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
            |job| {
                let action = if job.cancel.load(Relaxed) {
                    "Cancelling copy"
                } else {
                    "Copying"
                };
                format!("{action} · {} bytes written", job.bytes.load(Relaxed))
            },
        );
        frame.render_widget(
            Paragraph::new(status_text).wrap(Wrap { trim: false }),
            status,
        );
        frame.render_widget(Paragraph::new(KEYS), keys);

        let (title, text) = match &self.dialog {
            Some(Dialog::Copy {
                sources,
                destination,
            }) => (
                "Copy selection",
                format!(
                    "Copy {} item(s) to {}\n\nEnter Copy   Esc Back",
                    sources.len(),
                    display_path(destination)
                ),
            ),
            Some(Dialog::Collision { target, .. }) => (
                "Destination exists",
                format!(
                    "{}\n\nO Replace/merge   S Skip   Esc Cancel",
                    display_path(target)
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
        if key.code == KeyCode::F(10)
            || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL))
            || (key.code == KeyCode::Char('q') && self.dialog.is_none())
        {
            return false;
        }
        if self.dialog.is_some() {
            self.dialog_key(key.code);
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
                let result = self.panels[self.active].enter();
                self.navigation_result(result);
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
            KeyCode::F(5) if self.job.is_none() => {
                let sources = self.panels[self.active].sources();
                if sources.is_empty() {
                    self.status = "Select a file or directory to copy.".into();
                } else {
                    self.dialog = Some(Dialog::Copy {
                        sources,
                        destination: self.panels[self.active ^ 1].path.clone(),
                    });
                }
            }
            KeyCode::Esc => self.cancel_copy(),
            _ => {}
        }
        true
    }

    fn navigation_result(&mut self, result: io::Result<()>) {
        if let Err(error) = result {
            self.status = status_line(&error.to_string());
        }
    }

    fn dialog_key(&mut self, key: KeyCode) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        match dialog {
            Dialog::Copy {
                sources,
                destination,
            } if matches!(key, KeyCode::Enter | KeyCode::Char('y' | 'Y')) => {
                match copy::start(sources, destination) {
                    Ok(job) => self.job = Some(job),
                    Err(error) => self.status = format!("Could not start copy: {error}"),
                }
            }
            Dialog::Copy { .. } if matches!(key, KeyCode::Esc | KeyCode::Char('n' | 'N')) => {}
            Dialog::Collision { respond, .. } if matches!(key, KeyCode::Char('o' | 'O')) => {
                let _ = respond.send(Decision::Overwrite);
            }
            Dialog::Collision { respond, .. } if matches!(key, KeyCode::Char('s' | 'S')) => {
                let _ = respond.send(Decision::Skip);
            }
            Dialog::Collision { respond, .. }
                if matches!(key, KeyCode::Esc | KeyCode::Char('c' | 'C')) =>
            {
                self.cancel_copy();
                let _ = respond.send(Decision::Cancel);
            }
            other => self.dialog = Some(other),
        }
    }

    fn cancel_copy(&self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Relaxed);
        }
    }

    fn poll_copy(&mut self) {
        let Some(job) = &self.job else {
            return;
        };
        match job.events.try_recv() {
            Ok(CopyEvent::Conflict { target, respond }) if !job.cancel.load(Relaxed) => {
                self.dialog = Some(Dialog::Collision { target, respond });
            }
            Ok(CopyEvent::Conflict { respond, .. }) => {
                let _ = respond.send(Decision::Cancel);
            }
            Ok(CopyEvent::Finished(report)) => self.finish_copy(Some(report)),
            Err(TryRecvError::Disconnected) => self.finish_copy(None),
            Err(TryRecvError::Empty) => {}
        }
    }

    fn finish_copy(&mut self, report: Option<Report>) {
        self.dialog = None;
        if let Some(job) = self.job.take() {
            let _ = job.thread.join();
        }
        let [left, right] = &mut self.panels;
        let refresh_error = left.refresh().and(right.refresh()).err();
        self.status = if let Some(report) = report {
            let action = if report.cancelled {
                "cancelled"
            } else {
                "finished"
            };
            let mut status = format!(
                "Copy {action} · {} copied · {} skipped · {} errors",
                report.copied,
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
            "Copy worker stopped unexpectedly. Review the destination.".into()
        };
    }

    fn shutdown(&mut self) {
        self.cancel_copy();
        self.dialog = None;
        if let Some(job) = self.job.take() {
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
    let mut next_progress = Instant::now() + COPY_REFRESH;
    loop {
        terminal.draw(|frame| app.draw(frame))?;
        tokio::select! {
            event = input.next() => match event.transpose()? {
                Some(Event::Key(key)) => {
                    if !app.key(key) {
                        return Ok(());
                    }
                },
                Some(_) => {},
                None => return Ok(()),
            },
            () = sleep_until(next_progress), if app.job.is_some() => {
                app.poll_copy();
                next_progress = Instant::now() + COPY_REFRESH;
            },
            _ = terminate.recv() => return Ok(()),
            _ = interrupt.recv() => return Ok(()),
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
        status: "Use F5 to copy to the other panel.".into(),
    };
    let mut terminal = ratatui::try_init().inspect_err(|_| {
        let _ = ratatui::try_restore();
    })?;
    let result = run(&mut terminal, &mut app).await;
    let restore = ratatui::try_restore();
    app.shutdown();
    result.and(restore)
}

use std::io::{self, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use crossterm::cursor::Show;
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
use crossterm::execute;
use crossterm::style::ResetColor;
use crossterm::terminal::{EnterAlternateScreen, enable_raw_mode};
use rustix::io::Errno;
use rustix::process::{
    Pid, Signal, WaitOptions, getpgrp, getpid, kill_process, kill_process_group, waitpid,
};
use rustix::termios::{OptionalActions, tcgetattr, tcgetpgrp, tcsetattr, tcsetpgrp};
use tokio::signal::unix::{SignalKind, signal};

pub(crate) struct Foreground {
    pub(super) directory: PathBuf,
    pub(super) command: Option<String>,
    pub(super) arguments: Vec<std::ffi::OsString>,
    pub(super) label: Option<String>,
}

impl Foreground {
    pub(crate) async fn run(
        &self,
        terminal: &mut ratatui::DefaultTerminal,
    ) -> io::Result<ExitStatus> {
        execute!(
            io::stdout(),
            DisableMouseCapture,
            DisableBracketedPaste,
            ResetColor,
            Show
        )?;
        ratatui::try_restore()?;
        let result = match tcgetattr(io::stdin()) {
            Ok(cooked) => {
                let result = self.launch().await;
                tcsetattr(io::stdin(), OptionalActions::Now, &cooked)
                    .map_err(io::Error::from)
                    .and(result)
            }
            Err(error) => Err(error.into()),
        };
        // Reuse the terminal. Calling ratatui::try_init again adds another panic hook.
        enable_raw_mode()?;
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            ResetColor,
            EnableMouseCapture,
            EnableBracketedPaste
        )?;
        // Repaint at the current size without consuming input for a cursor-position query.
        terminal.resize(terminal.size()?.into())?;
        result
    }

    async fn launch(&self) -> io::Result<ExitStatus> {
        let mut process = if let Some(line) = &self.command {
            writeln!(
                io::stdout(),
                "{}>{}",
                crate::panels::display_path(&self.directory),
                self.label.as_deref().unwrap_or(line)
            )?;
            let mut shell = Command::new("/bin/sh");
            shell.args(["-c", line, "/bin/sh"]).args(&self.arguments);
            shell
        } else {
            let executable = std::env::var_os("SHELL").filter(|name| Path::new(name).is_absolute());
            let mut shell = Command::new(executable.unwrap_or_else(|| "/bin/sh".into()));
            shell.arg("-i");
            shell
        };
        process.current_dir(&self.directory);
        let parent = match tcgetpgrp(io::stdin()) {
            Ok(group) if group == getpgrp() => Some(group),
            Ok(_) => {
                return Err(io::Error::other(crate::i18n::tr(
                    "Farma is not the foreground process",
                )));
            }
            // Some PTY harnesses provide a terminal without assigning a controlling session.
            Err(Errno::NOTTY) => None,
            Err(error) => return Err(error.into()),
        };
        let mut changed = signal(SignalKind::child())?;
        let mut terminate = signal(SignalKind::terminate())?;
        let mut child = process.process_group(0).spawn()?;
        let pid = Pid::from_child(&child);
        let result = async {
            if parent.is_some() {
                set_foreground(pid)?;
            }
            // A shell that tried to read before the handoff may have received SIGTTIN.
            let _ = kill_process_group(pid, Signal::CONT);
            loop {
                match waitpid(Some(pid), WaitOptions::UNTRACED | WaitOptions::NOHANG) {
                    Ok(Some((_, status))) if status.stopped() => {
                        if let Some(parent) = parent
                            && status.stopping_signal() == Some(libc::SIGTSTP)
                        {
                            set_foreground(parent)?;
                            kill_process(getpid(), Signal::TSTP)?;
                            set_foreground(pid)?;
                        }
                        kill_process_group(pid, Signal::CONT)?;
                    }
                    Ok(Some((_, status))) => return Ok(ExitStatus::from_raw(status.as_raw())),
                    Ok(None) => tokio::select! {
                        _ = changed.recv() => {}
                        _ = terminate.recv() => {
                            // Interactive shells may have put their own child in the foreground.
                            if let (Some(parent), Ok(group)) = (parent, tcgetpgrp(io::stdin()))
                                && group != parent {
                                let _ = kill_process_group(group, Signal::KILL);
                            }
                            let _ = kill_process_group(pid, Signal::KILL);
                        }
                    },
                    Err(Errno::INTR) => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        .await;
        if result.is_err() {
            let _ = kill_process_group(pid, Signal::KILL);
            let _ = child.wait();
        }
        if let Some(parent) = parent {
            set_foreground(parent)?;
        }
        result
    }
}

#[allow(unsafe_code)]
fn set_foreground(group: Pid) -> io::Result<()> {
    // A background tcsetpgrp caller receives SIGTTOU unless it blocks it while reclaiming the tty.
    // SAFETY: both sets have libc's size/alignment; sigemptyset initializes the first and
    // pthread_sigmask initializes the second before it is read. The mask affects only this thread.
    unsafe {
        let mut block = std::mem::MaybeUninit::uninit();
        libc::sigemptyset(block.as_mut_ptr());
        libc::sigaddset(block.as_mut_ptr(), libc::SIGTTOU);
        let mut previous = std::mem::MaybeUninit::uninit();
        let error = libc::pthread_sigmask(libc::SIG_BLOCK, block.as_ptr(), previous.as_mut_ptr());
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error));
        }
        let result = tcsetpgrp(io::stdin(), group);
        let error =
            libc::pthread_sigmask(libc::SIG_SETMASK, previous.as_ptr(), std::ptr::null_mut());
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error));
        }
        Ok(result?)
    }
}

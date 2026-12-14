//! Only explicit clipboard commands start a desktop helper. No shell, OSC or
//! clipboard contents in command arguments, diagnostics or profile files.
use crate::{App, document::MAX_TEXT_BYTES, i18n::tr};
use std::{
    io::{self, Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(2);

fn helper(copy: bool) -> Command {
    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new(if copy { "pbcopy" } else { "pbpaste" });
        cmd.env("LC_ALL", "en_US.UTF-8");
        cmd
    }
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            if copy {
                return Command::new("wl-copy");
            }
            let mut cmd = Command::new("wl-paste");
            cmd.args(["--no-newline", "--type", "text"]);
            return cmd;
        }
        let mut cmd = Command::new("xclip");
        cmd.args(["-selection", "clipboard", if copy { "-in" } else { "-out" }]);
        cmd
    }
}

fn transfer(input: Option<&str>) -> io::Result<String> {
    let deadline = Instant::now() + TIMEOUT;
    let (mut local, peer) = UnixStream::pair()?;
    let remaining = || {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(io::ErrorKind::TimedOut)
    };
    let mut command = helper(input.is_some());
    command.stderr(Stdio::null());
    if input.is_some() {
        command.stdin(OwnedFd::from(peer)).stdout(Stdio::null());
    } else {
        command.stdin(Stdio::null()).stdout(OwnedFd::from(peer));
    }
    let mut child = command.spawn()?;
    drop(command);
    let result = (|| {
        let mut text = String::new();
        if let Some(value) = input {
            let mut bytes = value.as_bytes();
            while !bytes.is_empty() {
                local.set_write_timeout(Some(remaining()?))?;
                let n = match local.write(bytes) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => result?,
                };
                if n == 0 {
                    return Err(io::ErrorKind::WriteZero.into());
                }
                bytes = &bytes[n..];
            }
        } else {
            let mut buf = [0; 8192];
            let mut bytes = Vec::new();
            loop {
                local.set_read_timeout(Some(remaining()?))?;
                // SIGCHLD can interrupt the final read just as the helper exits.
                let n = match local.read(&mut buf) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => result?,
                };
                if n == 0 {
                    break;
                }
                if bytes.len() + n > MAX_TEXT_BYTES {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                bytes.extend_from_slice(&buf[..n]);
            }
            text = String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData)?;
            if text.is_empty() {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        drop(local);
        while Instant::now() < deadline {
            let state = match child.try_wait() {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if let Some(status) = state {
                return if status.success() {
                    Ok(text)
                } else {
                    Err(io::ErrorKind::Other.into())
                };
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Err(io::ErrorKind::TimedOut.into())
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

pub(crate) fn copy(text: &str) -> Result<&'static str, &'static str> {
    if text.is_empty() {
        return Err(tr("Select text first."));
    }
    if text.len() > MAX_TEXT_BYTES {
        return Err(tr("Editor size limit reached."));
    }
    transfer(Some(text)).map_err(|_| tr("Clipboard unavailable"))?;
    crate::editor::clear_block_clipboard();
    Ok(tr("Copied to clipboard"))
}

pub(crate) fn paste() -> Result<String, &'static str> {
    transfer(None).map_err(|_| tr("Clipboard empty or unavailable"))
}

impl App {
    pub(crate) fn clipboard_key(&mut self, key: crossterm::event::KeyEvent) -> bool {
        use crossterm::event::{KeyCode, KeyModifiers as M};
        if key.code != KeyCode::Insert {
            return false;
        }
        let result = match key.modifiers {
            M::CONTROL if self.console.editing() => copy(self.console.command_text()),
            m if m == M::CONTROL || m == M::CONTROL | M::SHIFT => self.copy_names(false),
            m if m == M::ALT | M::SHIFT => self.copy_names(true),
            M::SHIFT => paste().map(|text| {
                self.console.paste(&text);
                ""
            }),
            _ => return false,
        };
        self.status = result.unwrap_or_else(std::convert::identity).into();
        true
    }

    fn copy_names(&self, full: bool) -> Result<&'static str, &'static str> {
        let panel = &self.panels[self.active];
        let archive = panel.archive();
        let mut lines = String::new();
        let mut add = |path: &std::path::Path, member: Option<&std::path::Path>| {
            if !lines.is_empty() {
                lines.push('\n');
            }
            let name = member.unwrap_or(path);
            let leaf = if full {
                name.as_os_str()
            } else {
                name.file_name().unwrap_or_default()
            };
            let invalid = || tr("Cannot copy this path as text");
            let valid = |s: &&str| !s.contains(['\n', '\r']);
            if full && member.is_some() {
                lines.push_str(path.to_str().filter(valid).ok_or_else(invalid)?);
                lines.push_str("!/");
            }
            lines.push_str(leaf.to_str().filter(valid).ok_or_else(invalid)?);
            if lines.len() > MAX_TEXT_BYTES {
                return Err(invalid());
            }
            Ok(())
        };
        let collected = if let Some(temp) = &self.temp_panels[self.active] {
            temp.selected_locations().try_for_each(|location| {
                let (path, member) = location.parts();
                add(path, member)
            })
        } else {
            panel
                .listed_sources()
                .try_for_each(|(path, _)| match &archive {
                    Some(a) => add(a.path(), Some(&path)),
                    None => add(&path, None),
                })
        };
        collected.and_then(|()| {
            if lines.is_empty() {
                Err(tr("Select a panel entry first."))
            } else {
                copy(&lines)
            }
        })
    }
}

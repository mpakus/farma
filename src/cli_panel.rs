//! Shared transport and bounded snapshots for the built-in CLI panel workers.
use crate::i18n::{format, tr};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{self, Read},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Command, Stdio},
    thread,
};
const LOG_BYTES: usize = 1024 * 1024;
const LIST_BYTES: usize = 8 * 1024 * 1024;
fn tail(mut input: impl Read, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = VecDeque::new();
    let mut buf = [0; 8192];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            return Ok(bytes.into());
        }
        let keep = &buf[n.saturating_sub(limit)..n];
        bytes.drain(..(bytes.len() + keep.len()).saturating_sub(limit));
        bytes.extend(keep);
    }
}

fn diagnostic(bytes: &[u8]) -> String {
    let message = String::from_utf8_lossy(bytes);
    let line = message
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    crate::panels::display_path(std::path::Path::new(line))
        .chars()
        .take(165)
        .collect()
}

#[derive(Clone, Copy)]
pub(crate) struct Cli {
    pub name: &'static str,
    pub missing: &'static str,
    pub failure: &'static str,
    pub invalid: fn() -> io::Error,
}

impl Cli {
    pub(crate) fn run(self, args: &[&str], logs: bool, merge_stderr: bool) -> io::Result<Vec<u8>> {
        let (reader, writer) = UnixStream::pair()?;
        // Resolve the CLI explicitly. Some binary translation runtimes report a missing
        // executable as a child's exit code 127 instead of an ENOENT spawn error.
        let path = std::env::var_os("PATH").unwrap_or_default();
        let executable = std::env::split_paths(&path)
            .map(|dir| dir.join(self.name))
            .find(|candidate| {
                candidate.is_file()
                    && rustix::fs::access(candidate, rustix::fs::Access::EXEC_OK).is_ok()
            })
            .ok_or_else(|| io::Error::other(tr(self.missing)))?;
        let mut cmd = Command::new(executable);
        // Inherit the provider's process group so Esc also terminates the CLI.
        let stderr = if merge_stderr {
            Stdio::from(OwnedFd::from(writer.try_clone()?))
        } else {
            Stdio::piped()
        };
        cmd.args(args)
            .stdin(Stdio::null())
            .stderr(stderr)
            .stdout(OwnedFd::from(writer));
        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                io::Error::other(tr(self.missing))
            } else {
                e
            }
        })?;
        drop(cmd);
        let errors = child
            .stderr
            .take()
            .map(|stream| thread::spawn(move || tail(stream, 4096)));
        let output = if logs {
            tail(reader, LOG_BYTES)
        } else {
            let mut data = Vec::new();
            reader
                .take(LIST_BYTES as u64 + 1)
                .read_to_end(&mut data)
                .and_then(|_| {
                    if data.len() > LIST_BYTES {
                        Err((self.invalid)())
                    } else {
                        Ok(data)
                    }
                })
        };
        if output.is_err() {
            let _ = child.kill();
        }
        let status = child.wait()?;
        let stderr = errors
            .map(|t| t.join().map_err(|_| (self.invalid)())?)
            .transpose()?;
        let output = output?;
        if !status.success() {
            let reason = diagnostic(stderr.as_deref().unwrap_or(&output));
            return Err(io::Error::other(format(
                self.failure,
                &[&if reason.is_empty() {
                    status.to_string()
                } else {
                    reason
                }],
            )));
        }
        Ok(output)
    }
}

pub(crate) fn entry(id: &str, name: &str, directory: bool) -> Value {
    json!({"id":id,"name":name,"directory":directory})
}

pub(crate) fn worker(
    list: impl Fn(&str) -> io::Result<Vec<Value>>,
    read: impl Fn(&str) -> io::Result<Vec<u8>>,
    invalid: fn() -> io::Error,
) -> io::Result<()> {
    let mut listing = None;
    let mut content = None;
    crate::plugins::provider_loop(|request| {
        let p = &request["params"];
        let number = |k: &str| {
            p[k].as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(invalid)
        };
        let offset = number("offset")?;
        let limit = number("limit")?;
        match request["method"].as_str() {
            Some("panel.list") if (1..=128).contains(&limit) => {
                let dir = p["dir"].as_str().ok_or_else(invalid)?;
                if offset == 0 {
                    listing = Some((dir.to_owned(), list(dir)?));
                }
                let (_, rows) = listing
                    .as_ref()
                    .filter(|(key, _)| key == dir)
                    .ok_or_else(invalid)?;
                let end = rows.len().min(offset.saturating_add(limit));
                Ok(
                    json!({"entries":rows.get(offset..end).ok_or_else(invalid)?,"more":end<rows.len()}),
                )
            }
            Some("panel.read") if (1..=65536).contains(&limit) => {
                let id = p["id"].as_str().ok_or_else(invalid)?;
                if offset == 0 {
                    content = Some((id.to_owned(), read(id)?));
                }
                let (_, bytes) = content
                    .as_ref()
                    .filter(|(key, _)| key == id)
                    .ok_or_else(invalid)?;
                let end = bytes.len().min(offset.saturating_add(limit));
                Ok(
                    json!({"data":STANDARD.encode(bytes.get(offset..end).ok_or_else(invalid)?),"eof":end==bytes.len()}),
                )
            }
            _ => Err(invalid()),
        }
    })
}

//! Read-only Docker panel. A host session owns one listing or file snapshot.
use crate::i18n::{format, tr};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{self, BufRead, Read},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Command, Stdio},
    thread,
};

pub(crate) const ID: &str = "org.farma.docker";
const LOG_BYTES: usize = 1024 * 1024;
const LIST_BYTES: usize = 8 * 1024 * 1024;
const ROW: &str = "[{{json .ID}},{{json .Names}}]";
const SUMMARY: &str =
    "[{{json .ID}},{{json .Names}},{{json .Image}},{{json .State}},{{json .Ports}}]";

fn invalid() -> io::Error {
    io::Error::other(tr("Invalid or oversized Docker response."))
}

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

fn docker(context: Option<&str>, args: &[&str], logs: bool) -> io::Result<Vec<u8>> {
    let (reader, writer) = UnixStream::pair()?;
    // Resolve the CLI explicitly. Some binary translation runtimes report a missing
    // executable as a child's exit code 127 instead of an ENOENT spawn error.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let executable = std::env::split_paths(&path)
        .map(|dir| dir.join("docker"))
        .find(|candidate| {
            candidate.is_file()
                && rustix::fs::access(candidate, rustix::fs::Access::EXEC_OK).is_ok()
        })
        .ok_or_else(|| io::Error::other(tr("Install the Docker CLI to use this panel.")))?;
    let mut cmd = Command::new(executable);
    if let Some(context) = context {
        cmd.args(["--context", context]);
    }
    // Inherit the provider's process group so Esc also terminates the Docker CLI.
    let stderr = if logs {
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
            io::Error::other(tr("Install the Docker CLI to use this panel."))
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
                    Err(invalid())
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
        .map(|t| t.join().map_err(|_| invalid())?)
        .transpose()?;
    let output = output?;
    if !status.success() {
        let reason = diagnostic(stderr.as_deref().unwrap_or(&output));
        return Err(io::Error::other(format(
            "Docker command failed: {0}",
            &[&if reason.is_empty() {
                status.to_string()
            } else {
                reason
            }],
        )));
    }
    Ok(output)
}

fn entry(id: &str, name: &str, directory: bool) -> Value {
    json!({"id":id,"name":name,"directory":directory})
}

fn valid_id(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn valid_context(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 180
        && !value.contains('/')
        && !value.chars().any(char::is_control)
}

fn list(dir: &str) -> io::Result<Vec<Value>> {
    let mut entries = Vec::new();
    if dir.is_empty() {
        let data = docker(
            None,
            &["context", "ls", "--format", "{{json .Name}}"],
            false,
        )?;
        for line in data.lines() {
            let ctx: String = serde_json::from_str(&line?).map_err(|_| invalid())?;
            if !valid_context(&ctx) || entries.len() >= 10_000 {
                return Err(invalid());
            }
            entries.push(entry(&ctx, &ctx, true));
        }
    } else if let Some((ctx, id)) = dir.split_once('/') {
        if !valid_context(ctx) || !valid_id(id) {
            return Err(invalid());
        }
        return Ok(vec![
            entry(&format!("{dir}/status"), tr("Container status"), false),
            entry(&format!("{dir}/logs"), tr("Recent logs"), false),
        ]);
    } else {
        if !valid_context(dir) {
            return Err(invalid());
        }
        let data = docker(
            Some(dir),
            &["container", "ls", "--all", "--no-trunc", "--format", ROW],
            false,
        )?;
        for line in data.lines() {
            let [id, name]: [String; 2] = serde_json::from_str(&line?).map_err(|_| invalid())?;
            if !valid_id(&id) || entries.len() >= 10_000 {
                return Err(invalid());
            }
            entries.push(entry(&format!("{dir}/{id}"), &name, true));
        }
    }
    Ok(entries)
}

fn read(id: &str) -> io::Result<Vec<u8>> {
    let mut components = id.split('/');
    let (Some(ctx), Some(cid), Some(kind), None) = (
        components.next(),
        components.next(),
        components.next(),
        components.next(),
    ) else {
        return Err(invalid());
    };
    if !valid_context(ctx) || !valid_id(cid) {
        return Err(invalid());
    }
    match kind {
        "logs" => docker(
            Some(ctx),
            &["container", "logs", "--tail", "200", cid],
            true,
        ),
        "status" => {
            let filter = format!("id={cid}");
            let data = docker(
                Some(ctx),
                &[
                    "container",
                    "ls",
                    "--all",
                    "--no-trunc",
                    "--filter",
                    &filter,
                    "--format",
                    SUMMARY,
                ],
                false,
            )?;
            if data.is_empty() {
                return Err(io::Error::other(tr(
                    "The container no longer exists in this context.",
                )));
            }
            let [found, name, image, state, ports]: [String; 5] =
                serde_json::from_slice(&data).map_err(|_| invalid())?;
            if found != cid {
                return Err(invalid());
            }
            Ok(format(
                "Context: {0}\nContainer: {1}\nID: {2}\nImage: {3}\nState: {4}\nPorts: {5}\n",
                &[&ctx, &name, &cid, &image, &state, &ports],
            )
            .into_bytes())
        }
        _ => Err(invalid()),
    }
}

pub(crate) fn worker() -> io::Result<()> {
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

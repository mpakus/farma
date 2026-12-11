//! Read-only Docker panel.
use crate::{
    cli_panel::{Cli, entry},
    i18n::{format, tr},
};
use serde_json::Value;
use std::io::{self, BufRead};

pub(crate) const ID: &str = "org.farma.docker";
const ROW: &str = "[{{json .ID}},{{json .Names}}]";
const SUMMARY: &str =
    "[{{json .ID}},{{json .Names}},{{json .Image}},{{json .State}},{{json .Ports}}]";

fn invalid() -> io::Error {
    io::Error::other(tr("Invalid or oversized Docker response."))
}

fn docker(context: Option<&str>, args: &[&str], logs: bool) -> io::Result<Vec<u8>> {
    let mut command = Vec::new();
    if let Some(context) = context {
        command.extend(["--context", context]);
    }
    command.extend_from_slice(args);
    Cli {
        name: "docker",
        missing: "Install the Docker CLI to use this panel.",
        failure: "Docker command failed: {0}",
        invalid,
    }
    .run(&command, logs, logs)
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
    crate::cli_panel::worker(list, read, invalid)
}

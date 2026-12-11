//! Read-only kubectl panel. Pod names are scoped by context, namespace and UID.
use crate::{
    cli_panel::{Cli, entry},
    i18n::{format, tr},
};
use serde_json::Value;
use std::io;

pub(crate) const ID: &str = "org.farma.kubernetes";
const CLI: Cli = Cli {
    name: "kubectl",
    missing: "Install kubectl to use this panel.",
    failure: "kubectl failed: {0}",
    invalid,
};
const NAMES: &str = r#"jsonpath={range .items[*]}{.metadata.name}{"\n"}{end}"#;
const PODS: &str = r#"jsonpath={range .items[*]}{.metadata.name}{"\t"}{.metadata.uid}{"\n"}{end}"#;

fn invalid() -> io::Error {
    io::Error::other(tr("Invalid or oversized Kubernetes response."))
}
fn changed() -> io::Error {
    io::Error::other(tr(
        "The pod or container changed. Reopen it from the pod list.",
    ))
}

fn resource(s: &str) -> bool {
    s.len() <= 253
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-.".contains(&b))
}

fn key(id: &str) -> io::Result<Vec<String>> {
    if id.is_empty() {
        return Ok(Vec::new());
    }
    let parts: Vec<String> = serde_json::from_str(id).map_err(|_| invalid())?;
    let Some((ctx, rest)) = parts.split_first() else {
        return Err(invalid());
    };
    if ctx.is_empty()
        || ctx.chars().count() > 512
        || ctx.chars().any(char::is_control)
        || parts.len() > 6
        || rest
            .iter()
            .enumerate()
            .any(|(i, v)| !(resource(v) || i == 3 && v == "@conditions"))
    {
        return Err(invalid());
    }
    Ok(parts)
}

fn row(parent: &[String], suffix: &[&str], name: &str, directory: bool) -> io::Result<Value> {
    let parts: Vec<_> = parent
        .iter()
        .map(String::as_str)
        .chain(suffix.iter().copied())
        .collect();
    Ok(entry(&serde_json::to_string(&parts)?, name, directory))
}

fn query(parts: &[String], args: &[&str], logs: bool) -> io::Result<Vec<u8>> {
    let mut command = Vec::new();
    if let Some(ctx) = parts.first() {
        command.extend(["--context", ctx]);
    }
    if let Some(ns) = parts.get(1) {
        command.extend(["--namespace", ns]);
    }
    command.extend_from_slice(args);
    CLI.run(&command, logs, false)
}

fn text(data: Vec<u8>) -> io::Result<String> {
    String::from_utf8(data).map_err(|_| invalid())
}

fn list(id: &str) -> io::Result<Vec<Value>> {
    let parts = key(id)?;
    match parts.as_slice() {
        [] | [_] | [_, _] => {
            let args: &[&str] = match parts.len() {
                0 => &["config", "get-contexts", "-o", "name"],
                1 => &["get", "namespaces", "-o", NAMES],
                _ => &["get", "pods", "-o", PODS],
            };
            let data = text(query(&parts, args, false)?)?;
            let mut rows = Vec::new();
            for line in data.lines() {
                let fields: Vec<_> = line.split('\t').collect();
                let name = fields[0];
                if rows.len() >= 10_000
                    || name.is_empty()
                    || fields.len() != if parts.len() == 2 { 2 } else { 1 }
                    || (!parts.is_empty() && !fields.iter().all(|s| resource(s)))
                {
                    return Err(invalid());
                }
                rows.push(row(&parts, &fields, name, true)?);
            }
            Ok(rows)
        }
        [_, _, _, _] => {
            let pod = pod(&parts)?;
            let mut rows = vec![row(&parts, &["@conditions"], tr("Pod conditions"), false)?];
            for name in pod.containers {
                rows.push(row(&parts, &[&name], &name, true)?);
            }
            Ok(rows)
        }
        [_, _, _, _, name] if resource(name) => Ok(vec![
            row(&parts, &["current"], tr("Current logs"), false)?,
            row(&parts, &["previous"], tr("Previous logs"), false)?,
        ]),
        _ => Err(invalid()),
    }
}

struct Pod {
    conditions: Vec<String>,
    containers: Vec<String>,
    instances: Vec<(String, String)>,
}

// Project individual fields in kubectl. Kubeconfig credentials, environment
// variables and unrelated object annotations never enter the panel protocol.
fn projection() -> String {
    let mut spec = String::from(
        r#"jsonpath={.metadata.uid}{"\n"}{range .status.conditions[*]}{"T\t"}{.type}{"\t"}{.status}{"\t"}{.reason}{"\n"}{end}"#,
    );
    for kind in ["containers", "initContainers", "ephemeralContainers"] {
        spec.push_str(&r#"{range .spec.FIELD[*]}{"C\t"}{.name}{"\n"}{end}"#.replace("FIELD", kind));
    }
    for kind in [
        "containerStatuses",
        "initContainerStatuses",
        "ephemeralContainerStatuses",
    ] {
        spec.push_str(&r#"{range .status.FIELD[*]}{"S\t"}{.name}{"\t"}{.restartCount}{"\t"}{.containerID}{"\t"}{.lastState.terminated.containerID}{"\n"}{end}"#.replace("FIELD",kind));
    }
    spec
}

fn pod(parts: &[String]) -> io::Result<Pod> {
    let output = text(query(
        parts,
        &["get", "pod", &parts[2], "-o", &projection()],
        false,
    )?)?;
    let mut lines = output.lines();
    if lines.next() != Some(&parts[3]) {
        return Err(changed());
    }
    let mut details = Pod {
        conditions: Vec::new(),
        containers: Vec::new(),
        instances: Vec::new(),
    };
    for line in lines {
        let cols: Vec<_> = line.split('\t').collect();
        match cols.as_slice() {
            ["T", kind, value, reason] => details
                .conditions
                .push(format!("{kind}: {value} {reason}").trim_end().to_owned()),
            ["C", name] if resource(name) => details.containers.push((*name).to_owned()),
            ["S", name, count, current, previous] if resource(name) => details.instances.push((
                (*name).to_owned(),
                format!("{count}\t{current}\t{previous}"),
            )),
            _ => return Err(invalid()),
        }
    }
    Ok(details)
}

fn read(id: &str) -> io::Result<Vec<u8>> {
    let parts = key(id)?;
    match parts.as_slice() {
        [ctx, ns, name, uid, kind] if kind == "@conditions" => {
            let pod = pod(&parts)?;
            let conditions = pod.conditions.join("\n");
            Ok(format(
                "Context: {0}\nNamespace: {1}\nPod: {2}\nUID: {3}\nConditions:\n{4}\n",
                &[ctx, ns, name, uid, &conditions],
            )
            .into_bytes())
        }
        [_, _, name, _, container, kind]
            if resource(container) && matches!(kind.as_str(), "current" | "previous") =>
        {
            let before = pod(&parts)?;
            if !before.containers.contains(container) {
                return Err(changed());
            }
            let mut args = vec![
                "logs",
                name.as_str(),
                "-c",
                container.as_str(),
                "--tail=200",
                "--limit-bytes=1048576",
            ];
            if kind == "previous" {
                args.push("--previous");
            }
            let bytes = query(&parts, &args, true)?;
            let after = pod(&parts)?;
            if !after.containers.contains(container)
                || before.instances.iter().find(|(n, _)| n == container)
                    != after.instances.iter().find(|(n, _)| n == container)
            {
                return Err(changed());
            }
            Ok(bytes)
        }
        _ => Err(invalid()),
    }
}

pub(crate) fn worker() -> io::Result<()> {
    crate::cli_panel::worker(list, read, invalid)
}

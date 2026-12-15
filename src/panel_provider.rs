//! Framed, cancellable reads from independently installed panel providers.
use super::{Provider, clean_line};
use crate::{
    editor_plugins::wire::{Format, Process},
    i18n,
    search_worker::SearchHit,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Seek, Write},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{Duration, Instant},
};

pub(crate) const SEARCH_ID: &str = "org.farma.search-results";
const PAGE: usize = 128;
const MAX_ENTRIES: usize = 10_000;
const CHUNK: usize = 64 * 1024;
const MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct PanelProvider {
    pub(super) working_directory: std::path::PathBuf,
    pub(super) program: Provider,
    pub(crate) name: String,
    pub(crate) id: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct PanelItem {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) directory: bool,
    // Only the built-in browser can attach a listing snapshot. External IDs stay opaque.
    #[serde(skip)]
    pub(crate) sftp: Option<Box<crate::sftp::Attributes>>,
}

#[derive(Deserialize)]
struct Page {
    entries: Vec<PanelItem>,
    more: bool,
}

fn invalid() -> io::Error {
    io::Error::other(i18n::tr("Invalid or oversized panel provider reply."))
}

struct Session<'a> {
    process: Process,
    cancel: &'a AtomicBool,
    expires: Instant,
    sequence: usize,
    kubernetes: bool,
    id_limit: usize,
}

impl<'a> Session<'a> {
    fn open(provider: &PanelProvider, cancel: &'a AtomicBool) -> io::Result<Self> {
        let program = &provider.program;
        let mut process = Process::spawn_in(
            &program.program()?,
            Format::Plugin,
            Some(&provider.working_directory),
        )?;
        let stopped = || cancel.load(Relaxed);
        let deadline = Instant::now() + Duration::from_secs(2);
        process.send(&json!({"method":"hello","major":1}), deadline, &stopped)?;
        if process.receive(deadline, &stopped)?["major"].as_u64() != Some(1) {
            return Err(io::Error::other(i18n::tr("incompatible plugin handshake")));
        }
        Ok(Self {
            process,
            cancel,
            expires: Instant::now() + Duration::from_secs(30),
            sequence: 0,
            kubernetes: provider.id == crate::kubernetes::ID,
            id_limit: match provider.id.as_str() {
                crate::kubernetes::ID => 4096,
                crate::agent_runs::ID => 512,
                _ => 256,
            },
        })
    }

    fn call(&mut self, method: &str, params: &Value) -> io::Result<Value> {
        self.sequence += 1;
        let id = format!("h{}", self.sequence);
        let deadline = self
            .expires
            .min(Instant::now() + Duration::from_secs(if self.kubernetes { 12 } else { 2 }));
        let stopped = || self.cancel.load(Relaxed);
        self.process.send(
            &json!({"method":method,"id":id,"params":params}),
            deadline,
            &stopped,
        )?;
        let mut reply = self.process.receive(deadline, &stopped)?;
        if reply["id"] != id {
            return Err(invalid());
        }
        if let Some(err) = reply.get("error") {
            let text = err["message"]
                .as_str()
                .filter(|s| !s.is_empty() && clean_line(s, 256))
                .unwrap_or(i18n::tr("plugin reported an error"));
            return Err(io::Error::other(text.to_owned()));
        }
        Ok(reply["result"].take())
    }

    fn page(&mut self, params: &Value) -> io::Result<Page> {
        let page: Page =
            serde_json::from_value(self.call("panel.list", params)?).map_err(|_| invalid())?;
        if page.entries.len() > PAGE
            || (page.more && page.entries.is_empty())
            || page.entries.iter().any(|e| {
                e.id.is_empty()
                    || !clean_line(&e.id, self.id_limit)
                    || e.name.trim().is_empty()
                    || !clean_line(&e.name, 512)
            })
        {
            return Err(invalid());
        }
        Ok(page)
    }
}

impl PanelProvider {
    pub(crate) fn is_sftp(&self) -> bool {
        self.id == crate::sftp::ID && self.program.args == [crate::sftp::FLAG]
    }

    pub(crate) fn is_process_inspector(&self) -> bool {
        self.program.args == [crate::processes::FLAG]
    }

    pub(crate) fn bind_inbox(&mut self, directory: Option<&std::path::Path>) -> io::Result<()> {
        // External packages with the same ID keep their own working directory.
        if self.program.args == [crate::agent_runs::FLAG] {
            directory
                .ok_or_else(|| {
                    io::Error::other(i18n::tr("Open a local folder of exported runs first."))
                })?
                .clone_into(&mut self.working_directory);
        }
        Ok(())
    }

    pub(crate) fn list(&self, dir: &str, cancel: &AtomicBool) -> io::Result<Vec<PanelItem>> {
        let mut session = Session::open(self, cancel)?;
        let mut listing = Vec::new();
        let mut ids = HashSet::new();
        loop {
            let page = session.page(&json!({"dir":dir,"offset":listing.len(),"limit":PAGE}))?;
            if listing.len() + page.entries.len() > MAX_ENTRIES
                || !page.entries.iter().all(|e| ids.insert(e.id.clone()))
            {
                return Err(invalid());
            }
            listing.extend(page.entries);
            if !page.more {
                return Ok(listing);
            }
        }
    }

    pub(crate) fn read(&self, id: &str, cancel: &AtomicBool) -> io::Result<File> {
        let mut session = Session::open(self, cancel)?;
        let mut file = tempfile::tempfile()?;
        let mut offset = 0;
        loop {
            let result = session.call(
                "panel.read",
                &json!({"id":id,"offset":offset,"limit":CHUNK}),
            )?;
            let encoded = result["data"]
                .as_str()
                .filter(|s| s.len() <= CHUNK.div_ceil(3) * 4)
                .ok_or_else(invalid)?;
            let eof = result["eof"].as_bool().ok_or_else(invalid)?;
            let data = STANDARD.decode(encoded).map_err(|_| invalid())?;
            if data.len() > CHUNK || (!eof && data.is_empty()) || offset + data.len() > MAX_BYTES {
                return Err(invalid());
            }
            file.write_all(&data)?;
            offset += data.len();
            if eof {
                file.rewind()?;
                return Ok(file);
            }
        }
    }
}

/// Retain lossless Unix paths and pinned archive identities on the host. Providers receive only labels and IDs.
pub(crate) fn search_order(
    provider: Option<&PanelProvider>,
    hits: &[SearchHit],
    cancel: &AtomicBool,
) -> io::Result<Vec<usize>> {
    let Some(provider) = provider else {
        return Ok((0..hits.len()).collect());
    };
    let mut session = Session::open(provider, cancel)?;
    let mut order = Vec::with_capacity(hits.len());
    let mut seen = vec![false; hits.len()];
    for (page, chunk) in hits.chunks(PAGE).enumerate() {
        let entries: Vec<_> = chunk
            .iter()
            .enumerate()
            .map(|(i, hit)| {
                let name: String = hit.location.label().chars().take(512).collect();
                json!({"id":(page * PAGE + i).to_string(),"name":name,"directory":hit.directory})
            })
            .collect();
        let response =
            session.page(&json!({"dir":"","offset":page * PAGE,"limit":PAGE,"sources":entries}))?;
        if response.more || response.entries.len() != entries.len() {
            return Err(invalid());
        }
        for item in response.entries {
            let id: usize = item.id.parse().map_err(|_| invalid())?;
            if id / PAGE != page || id >= hits.len() || std::mem::replace(&mut seen[id], true) {
                return Err(invalid());
            }
            order.push(id);
        }
    }
    Ok(order)
}

/// First-party provider invoked by the installed shell launcher using the same framed protocol.
pub(crate) fn search_provider_worker() -> io::Result<()> {
    provider_loop(|request| {
        let entries = request
            .get_mut("params")
            .and_then(|params| params.get_mut("sources"))
            .ok_or_else(invalid)?
            .take();
        if request["method"] != "panel.list" || entries.as_array().is_none_or(|e| e.len() > PAGE) {
            return Err(invalid());
        }
        Ok(json!({"entries":entries,"more":false}))
    })
}

pub(crate) fn provider_loop(
    mut handle: impl FnMut(&mut Value) -> io::Result<Value>,
) -> io::Result<()> {
    use std::io::BufReader;
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = io::stdout().lock();
    let mut send = |reply| -> io::Result<()> {
        let payload = serde_json::to_vec(&reply)?;
        output.write_all(&Format::Plugin.packet(&payload)?)?;
        output.flush()
    };
    let hello = Format::Plugin.read(&mut input)?;
    if hello["method"] != "hello" || hello["major"] != 1 {
        return Err(invalid());
    }
    send(json!({"major":1}))?;
    loop {
        let mut request = match Format::Plugin.read(&mut input) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            other => other?,
        };
        let reply = match handle(&mut request) {
            Ok(result) => json!({"id":request["id"],"result":result}),
            Err(error) => json!({"id":request["id"],"error":{"message":error.to_string()}}),
        };
        send(reply)?;
    }
}

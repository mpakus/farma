use crate::i18n;
use std::fmt::Write as _;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Completion, MAX_ITEMS, Program, wire, word_range};

pub(super) struct Request {
    pub revision: u64,
    pub offset: usize,
    pub text: String,
    pub cancel: Arc<AtomicBool>,
}

pub(super) struct Reply {
    pub revision: u64,
    pub offset: usize,
    pub cancel: Arc<AtomicBool>,
    pub result: io::Result<Vec<Completion>>,
}

pub(super) struct Worker {
    pub requests: SyncSender<Request>,
    replies: Option<Receiver<Reply>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub(super) fn start(program: Program, path: PathBuf) -> io::Result<Self> {
        let (requests, input) = mpsc::sync_channel::<Request>(1);
        let (output, replies) = mpsc::sync_channel(2);
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("farma-lsp".to_owned())
            .spawn(move || {
                work(&program, &path, &input, &output, &stopping);
            })?;
        Ok(Self {
            requests,
            replies: Some(replies),
            stop,
            thread: Some(thread),
        })
    }

    pub(super) fn replies(&self) -> &Receiver<Reply> {
        self.replies.as_ref().expect("LSP reply channel")
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.replies.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn work(
    program: &Program,
    path: &Path,
    input: &Receiver<Request>,
    output: &SyncSender<Reply>,
    stopping: &AtomicBool,
) {
    let mut session = None;
    while !stopping.load(Ordering::Relaxed) {
        let request = match input.recv_timeout(wire::TICK) {
            Ok(request) => request,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let stop = || stopping.load(Ordering::Relaxed) || request.cancel.load(Ordering::Relaxed);
        if stop() {
            continue;
        }
        let result = (|| {
            if session.is_none() {
                session = Some(Session::start(program, path, &stop)?);
            }
            session
                .as_mut()
                .expect("initialized LSP")
                .complete(&request, &stop)
        })();
        if result.is_err() {
            session = None;
        }
        if !stop() {
            super::remember(&super::LSP_STATUS, result.as_ref().map(|_| ()));
        }
        if !stop()
            && output
                .send(Reply {
                    revision: request.revision,
                    offset: request.offset,
                    cancel: request.cancel,
                    result,
                })
                .is_err()
        {
            return;
        }
    }
}

struct Session {
    process: wire::Process,
    uri: String,
    language_id: String,
    version: u32,
    request_id: u64,
}

impl Session {
    fn start(program: &Program, path: &Path, stop: &impl Fn() -> bool) -> io::Result<Self> {
        let parent = path.parent().unwrap_or(Path::new("/"));
        let root = parent
            .ancestors()
            .find(|dir| dir.join("Cargo.toml").is_file())
            .unwrap_or(parent);
        let mut session = Self {
            process: wire::Process::spawn(program, wire::Format::Lsp)?,
            uri: file_uri(path),
            language_id: language_id(path),
            version: 0,
            request_id: 1,
        };
        let deadline = Instant::now() + Duration::from_secs(8);
        let initialized = session.call("initialize", &json!({
            "processId": std::process::id(),
            "rootUri": file_uri(root),
            "workspaceFolders": [{"uri": file_uri(root), "name": root.file_name().unwrap_or_default().to_string_lossy()}],
            "capabilities": {
                "general": {"positionEncodings": ["utf-16"]},
                "textDocument": {"completion": {"completionItem": {"snippetSupport": false}}}
            },
            "initializationOptions": {
                "checkOnSave": false,
                "cargo": {"buildScripts": {"enable": false}},
                "procMacro": {"enable": false}
            }
        }), deadline, stop)?;
        let encoding = initialized["capabilities"]["positionEncoding"]
            .as_str()
            .unwrap_or("utf-16");
        if encoding != "utf-16" {
            return Err(io::Error::other(i18n::tr(
                "unsupported language server position encoding",
            )));
        }
        session.notify("initialized", &json!({}), deadline, stop)?;
        Ok(session)
    }

    fn complete(
        &mut self,
        request: &Request,
        stop: &impl Fn() -> bool,
    ) -> io::Result<Vec<Completion>> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let retry_until = if self.version == 0 {
            Instant::now() + Duration::from_secs(3)
        } else {
            Instant::now()
        };
        self.version = self.version.saturating_add(1);
        if self.version == 1 {
            self.notify(
                "textDocument/didOpen",
                &json!({
                    "textDocument": {
                        "uri": self.uri, "languageId": self.language_id,
                        "version": self.version, "text": request.text
                    }
                }),
                deadline,
                stop,
            )?;
        } else {
            self.notify(
                "textDocument/didChange",
                &json!({
                    "textDocument": {"uri": self.uri, "version": self.version},
                    "contentChanges": [{"text": request.text}]
                }),
                deadline,
                stop,
            )?;
        }
        let params = json!({
            "textDocument": {"uri": self.uri},
            "position": byte_position(&request.text, request.offset),
            "context": {"triggerKind": 1}
        });
        loop {
            let result = self.call("textDocument/completion", &params, deadline, stop)?;
            // A newly opened project may return null before the server has indexed it.
            // Keep the first explicit completion request alive for a bounded warm-up.
            if Instant::now() >= retry_until
                || completion_list(&result).is_some_and(|items| !items.is_empty())
            {
                return Ok(completion_items(&result, &request.text, request.offset));
            }
            for _ in 0..15 {
                if stop() {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        i18n::tr("completion cancelled"),
                    ));
                }
                thread::sleep(wire::TICK);
            }
        }
    }

    fn notify(
        &mut self,
        method: &str,
        params: &Value,
        deadline: Instant,
        stop: &impl Fn() -> bool,
    ) -> io::Result<()> {
        self.process.send(
            &json!({"jsonrpc": "2.0", "method": method, "params": params}),
            deadline,
            stop,
        )
    }

    fn call(
        &mut self,
        method: &str,
        params: &Value,
        deadline: Instant,
        stop: &impl Fn() -> bool,
    ) -> io::Result<Value> {
        let id = self.request_id;
        self.request_id += 1;
        self.process.send(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
            deadline,
            stop,
        )?;
        loop {
            let mut reply = self.process.receive(deadline, stop)?;
            if let Some(method) = reply["method"].as_str() {
                if !reply["id"].is_null() {
                    let response = match method {
                        "window/workDoneProgress/create" | "client/registerCapability" => {
                            json!({"jsonrpc": "2.0", "id": reply["id"], "result": null})
                        }
                        "workspace/configuration" => {
                            let count = reply["params"]["items"]
                                .as_array()
                                .map_or(0, Vec::len)
                                .min(128);
                            json!({"jsonrpc": "2.0", "id": reply["id"], "result": vec![Value::Null; count]})
                        }
                        _ => json!({"jsonrpc": "2.0", "id": reply["id"], "error": {
                            "code": -32601, "message": "Method not supported"
                        }}),
                    };
                    self.process.send(&response, deadline, stop)?;
                }
                continue;
            }
            if reply["id"] == id {
                if !reply["error"].is_null() {
                    return Err(io::Error::other(i18n::format(
                        "language server rejected {0}",
                        &[&method],
                    )));
                }
                return Ok(reply["result"].take());
            }
        }
    }
}

fn language_id(path: &Path) -> String {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("rs") => "rust",
        Some("js" | "mjs" | "cjs") => "javascript",
        Some("ts") => "typescript",
        Some("py") => "python",
        Some("rb") => "ruby",
        Some("md") => "markdown",
        Some(ext) => ext,
        None => "plaintext",
    }
    .to_owned()
}

fn file_uri(path: &Path) -> String {
    let mut result = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            result.push(char::from(byte));
        } else {
            let _ = write!(result, "%{byte:02X}");
        }
    }
    result
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct Position {
    line: usize,
    character: usize,
}

#[derive(Deserialize)]
struct EditRange {
    start: Position,
    end: Position,
}

fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut remaining = Some(text);
    let mut offset = 0;
    std::iter::from_fn(move || {
        let line = remaining?;
        let length = line.find(['\r', '\n']).unwrap_or(line.len());
        let start = offset;
        remaining = if length == line.len() {
            None
        } else {
            let delimiter = if line[length..].starts_with("\r\n") {
                2
            } else {
                1
            };
            offset += length + delimiter;
            Some(&line[length + delimiter..])
        };
        Some((start, &line[..length]))
    })
}

fn byte_position(text: &str, offset: usize) -> Position {
    let (line, start, end) = lines(text)
        .enumerate()
        .take_while(|(_, (start, _))| *start <= offset)
        .last()
        .map_or((0, 0, 0), |(line, (start, contents))| {
            (line, start, start + contents.len())
        });
    Position {
        line,
        character: text[start..offset.min(end)].encode_utf16().count(),
    }
}

fn position_byte(text: &str, position: Position) -> Option<usize> {
    let (start, line) = lines(text).nth(position.line)?;
    let mut units = 0;
    for (offset, character) in line.char_indices() {
        if units == position.character {
            return Some(start + offset);
        }
        units += character.len_utf16();
        if units > position.character {
            return None;
        }
    }
    (units == position.character).then_some(start + line.len())
}

fn completion_list(response: &Value) -> Option<&[Value]> {
    response
        .as_array()
        .or_else(|| response["items"].as_array())
        .map(Vec::as_slice)
}

fn completion_items(response: &Value, text: &str, offset: usize) -> Vec<Completion> {
    let Some(items) = completion_list(response) else {
        return Vec::new();
    };
    let cursor = byte_position(text, offset);
    items
        .iter()
        .filter_map(|item| {
            if item["insertTextFormat"] == 2
                || item["additionalTextEdits"]
                    .as_array()
                    .is_some_and(|edits| !edits.is_empty())
                || !item["command"].is_null()
            {
                return None;
            }
            let label = item["label"].as_str()?;
            let edit = &item["textEdit"];
            let (insert, range) = if edit.is_null() {
                (
                    item["insertText"].as_str().unwrap_or(label),
                    word_range(text, offset),
                )
            } else {
                let value = edit.get("range").or_else(|| edit.get("insert"))?;
                let range = EditRange::deserialize(value).ok()?;
                if range.start.line != cursor.line || range.end.line != cursor.line {
                    return None;
                }
                let start = position_byte(text, range.start)?;
                let end = position_byte(text, range.end)?;
                (edit["newText"].as_str()?, start..end)
            };
            if label.is_empty()
                || label.len() > 256
                || label.chars().any(char::is_control)
                || insert.len() > 4096
                || insert
                    .chars()
                    .any(|ch| ch.is_control() && !matches!(ch, '\r' | '\n' | '\t'))
                || range.start > offset
                || range.end < offset
            {
                return None;
            }
            Some(Completion {
                label: label.to_owned(),
                insert: insert.to_owned(),
                range,
            })
        })
        .take(MAX_ITEMS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_rejects_half_a_surrogate_and_handles_crlf() {
        let text = "first\r\n😀pri";
        let cursor = byte_position(text, text.len());
        assert_eq!((cursor.line, cursor.character), (1, 5));
        let items = completion_items(
            &json!([
                {"label": "bad", "textEdit": {"range": {"start": {"line": 1, "character": 1}, "end": cursor}, "newText": "bad"}},
                {"label": "print", "textEdit": {"range": {"start": {"line": 1, "character": 2}, "end": cursor}, "newText": "print"}}
            ]),
            text,
            text.len(),
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].insert, "print");
        assert_eq!(&text[items[0].range.clone()], "pri");
    }

    #[test]
    fn uri_escapes_non_ascii_and_url_delimiters() {
        assert_eq!(
            file_uri(Path::new("/tmp/project 1/élan#.rs")),
            "file:///tmp/project%201/%C3%A9lan%23.rs"
        );
    }
}

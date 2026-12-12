use crate::i18n;
pub(crate) mod actions;
mod lsp;
mod syntax;
pub(crate) mod wire;

use std::env;
use std::fmt::Write as _;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::syntax::{Highlight, HighlightKind};
use ropey::Rope;
use serde::Deserialize;
use serde_json::json;

const MAX_PLUGIN_TEXT: usize = 256 * 1024;
const MAX_EDITOR_TEXT: usize = 2 * 1024 * 1024;
const MAX_ITEMS: usize = 32;
const MAX_SPANS: usize = 4096;

pub(crate) type ServiceStatus = Arc<Mutex<Option<String>>>;
pub(crate) static HIGHLIGHT_STATUS: LazyLock<ServiceStatus> = LazyLock::new(Arc::default);
pub(crate) static ACTION_STATUS: LazyLock<ServiceStatus> = LazyLock::new(Arc::default);
pub(crate) static LSP_STATUS: LazyLock<ServiceStatus> = LazyLock::new(Arc::default);

pub(crate) fn remember(slot: &ServiceStatus, outcome: Result<(), &io::Error>) {
    let status = match outcome {
        Ok(()) => i18n::tr("Last request succeeded").into(),
        Err(e) if e.kind() == io::ErrorKind::Interrupted => return,
        Err(e) => {
            let reason: String = e.to_string().chars().take(200).collect();
            i18n::format(
                "Last request failed · {0}",
                &[&crate::panels::display_path(Path::new(&reason))],
            )
        }
    };
    *slot.lock().expect("editor service status") = Some(status);
}

#[derive(Clone, Debug)]
pub(crate) struct Completion {
    pub label: String,
    pub insert: String,
    pub range: Range<usize>,
}

pub(crate) struct CompletionReply {
    pub revision: u64,
    pub offset: usize,
    pub items: Vec<Completion>,
}

#[derive(Clone)]
pub(crate) struct Program {
    pub(crate) executable: PathBuf,
    pub(crate) args: Vec<String>,
}

impl Program {
    pub(crate) fn configured(key: &str) -> io::Result<Option<Self>> {
        let Some(executable) = env::var_os(key).map(PathBuf::from) else {
            return Ok(None);
        };
        if executable.as_os_str().is_empty() {
            return Ok(None);
        }
        if !executable.is_absolute() {
            return Err(io::Error::other(i18n::format(
                "{0} requires an absolute executable path",
                &[&key],
            )));
        }
        let args = match env::var(format!("{key}_ARGS")) {
            Ok(text) if text.len() <= 16 * 1024 => serde_json::from_str::<Vec<String>>(&text)
                .map_err(|_| {
                    io::Error::other(i18n::format(
                        "{0}_ARGS requires a JSON string array",
                        &[&key],
                    ))
                })?,
            Ok(_) | Err(env::VarError::NotUnicode(_)) => {
                return Err(io::Error::other(i18n::format(
                    "{0}_ARGS is invalid",
                    &[&key],
                )));
            }
            Err(env::VarError::NotPresent) => Vec::new(),
        };
        Ok(Some(Self { executable, args }))
    }
}

pub(crate) struct EditorPlugins {
    path: PathBuf,
    syntax: Option<syntax::EditorSyntax>,
    highlighter: Option<Program>,
    highlight_job: Option<HighlightJob>,
    highlighted: Option<(View, Vec<Highlight>)>,
    lsp: Option<Program>,
    server: Option<lsp::Worker>,
    completion: Option<(u64, usize, Arc<AtomicBool>)>,
    status: String,
}

impl EditorPlugins {
    pub(crate) fn new(path: &Path, buffer: &Rope) -> Self {
        let syntax = syntax::EditorSyntax::detect(path, buffer).and_then(syntax::EditorSyntax::new);
        let highlighter = Program::configured("FARMA_HIGHLIGHTER");
        let lsp = Program::configured("FARMA_LSP");
        let mut status = i18n::tr("Buffer completion").to_owned();
        for (name, plugin) in [
            (i18n::tr("highlighter configured"), &highlighter),
            (i18n::tr("LSP configured"), &lsp),
        ] {
            match plugin {
                Ok(Some(_)) => {
                    let _ = write!(status, " · {name}");
                }
                Err(error) => {
                    let _ = write!(status, " · {error}");
                }
                Ok(None) => {}
            }
        }
        Self {
            path: path.to_owned(),
            syntax,
            highlighter: highlighter.ok().flatten(),
            highlight_job: None,
            highlighted: None,
            lsp: lsp.ok().flatten(),
            server: None,
            completion: None,
            status,
        }
    }

    pub(crate) fn status(&self) -> &str {
        &self.status
    }

    pub(crate) fn syntax_name(&self) -> Option<&'static str> {
        self.syntax.as_ref().map(|syntax| syntax.language.name())
    }

    pub(crate) fn changed(&mut self, buffer: &Rope, row: usize) {
        if row == 0 {
            let language = syntax::EditorSyntax::detect(&self.path, buffer);
            if language.map(crate::syntax::Syntax::name) != self.syntax_name() {
                self.syntax = language.and_then(syntax::EditorSyntax::new);
            }
        }
        if let Some(syntax) = &mut self.syntax {
            syntax.changed(row);
        }
        if let Some(job) = &self.highlight_job {
            job.stop.store(true, Ordering::Relaxed);
        }
        self.highlighted = None;
    }

    pub(crate) fn highlight(
        &mut self,
        buffer: &Rope,
        revision: u64,
        rows: Range<usize>,
    ) -> &[Highlight] {
        let visible = buffer.line_to_byte(rows.start)..buffer.line_to_byte(rows.end);
        let view = View { revision, visible };
        if let Some((current, spans)) = &self.highlighted
            && *current == view
        {
            if let Some(syntax) = &self.syntax {
                syntax.cancel();
            }
            return spans;
        }
        if let Some(job) = &self.highlight_job {
            if job.view != view {
                job.stop.store(true, Ordering::Relaxed);
            }
        } else if !view.visible.is_empty()
            && buffer.len_bytes() <= MAX_PLUGIN_TEXT
            && let Some(program) = &self.highlighter
        {
            match HighlightJob::start(program.clone(), &self.path, buffer.to_string(), view) {
                Ok(job) => self.highlight_job = Some(job),
                Err(error) => {
                    remember(&HIGHLIGHT_STATUS, Err(&error));
                    self.status = i18n::format("Highlighter unavailable · {0}", &[&error]);
                    self.highlighter = None;
                }
            }
        }
        self.syntax
            .as_mut()
            .map_or(&[], |syntax| syntax.highlight(buffer, rows))
    }

    pub(crate) fn complete(&mut self, text: &str, offset: usize, revision: u64) -> Vec<Completion> {
        self.cancel();
        if text.len() > MAX_EDITOR_TEXT || !text.is_char_boundary(offset) {
            i18n::tr("Completion paused for large buffers").clone_into(&mut self.status);
            return Vec::new();
        }
        let fallback = buffer_completion(text, offset);
        if text.len() > MAX_PLUGIN_TEXT {
            i18n::tr("Buffer completion · LSP paused for large buffers")
                .clone_into(&mut self.status);
            return fallback;
        }
        if self.server.is_none()
            && let Some(program) = &self.lsp
        {
            match lsp::Worker::start(program.clone(), self.path.clone()) {
                Ok(worker) => self.server = Some(worker),
                Err(error) => {
                    remember(&LSP_STATUS, Err(&error));
                    self.status = i18n::format("LSP unavailable · {0}", &[&error]);
                }
            }
        }
        if let Some(worker) = &self.server {
            let cancel = Arc::new(AtomicBool::new(false));
            let request = lsp::Request {
                revision,
                offset,
                text: text.to_owned(),
                cancel: Arc::clone(&cancel),
            };
            if worker.requests.try_send(request).is_ok() {
                self.completion = Some((revision, offset, cancel));
                i18n::tr("LSP completing · Buffer suggestions available")
                    .clone_into(&mut self.status);
            } else {
                i18n::tr("Language server busy · Buffer completion").clone_into(&mut self.status);
            }
        }
        fallback
    }

    pub(crate) fn cancel(&mut self) {
        if let Some((_, _, cancel)) = self.completion.take() {
            cancel.store(true, Ordering::Relaxed);
            i18n::tr("Buffer completion").clone_into(&mut self.status);
        }
    }

    pub(crate) fn has_pending(&self) -> bool {
        self.highlight_job.is_some()
            || self.has_completion_pending()
            || self
                .syntax
                .as_ref()
                .is_some_and(syntax::EditorSyntax::has_pending)
    }

    pub(crate) fn has_completion_pending(&self) -> bool {
        self.completion.is_some()
    }

    pub(crate) fn poll(&mut self) -> Option<CompletionReply> {
        if let Some(syntax) = &mut self.syntax {
            syntax.poll();
        }
        self.poll_highlighter();
        let server = self.server.as_ref()?;
        loop {
            let event = match server.replies().try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    remember(
                        &LSP_STATUS,
                        Err(&io::Error::other(i18n::tr("language server stopped"))),
                    );
                    let pending = self.completion.take();
                    self.server = None;
                    i18n::tr("Language server stopped · Buffer completion")
                        .clone_into(&mut self.status);
                    return pending.map(|(revision, offset, _)| CompletionReply {
                        revision,
                        offset,
                        items: Vec::new(),
                    });
                }
            };
            if !self
                .completion
                .as_ref()
                .is_some_and(|(revision, offset, cancel)| {
                    *revision == event.revision
                        && *offset == event.offset
                        && Arc::ptr_eq(cancel, &event.cancel)
                })
            {
                continue;
            }
            self.completion = None;
            let items = match event.result {
                Ok(items) if !items.is_empty() => {
                    i18n::tr("LSP completion").clone_into(&mut self.status);
                    items
                }
                Ok(_) => {
                    i18n::tr("LSP returned no suggestions · Buffer completion")
                        .clone_into(&mut self.status);
                    Vec::new()
                }
                Err(error) => {
                    self.status =
                        i18n::format("LSP unavailable · {0} · Buffer completion", &[&error]);
                    Vec::new()
                }
            };
            return Some(CompletionReply {
                revision: event.revision,
                offset: event.offset,
                items,
            });
        }
    }

    fn poll_highlighter(&mut self) {
        let Some(job) = &self.highlight_job else {
            return;
        };
        let result = match job.replies.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                let error = io::Error::other(i18n::tr("process stopped"));
                remember(&HIGHLIGHT_STATUS, Err(&error));
                Err(error)
            }
        };
        let job = self.highlight_job.take().expect("active highlight job");
        if job.stop.load(Ordering::Relaxed) {
            return;
        }
        match result {
            Ok(spans) => {
                self.highlighted = Some((job.view.clone(), spans));
                if self.completion.is_none() && self.status != i18n::tr("LSP completion") {
                    i18n::tr("External highlighter · Buffer completion")
                        .clone_into(&mut self.status);
                }
            }
            Err(error) => {
                self.status = i18n::format("Highlighter unavailable · {0}", &[&error]);
                self.highlighter = None;
            }
        }
    }
}

fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn word_range(text: &str, offset: usize) -> Range<usize> {
    let start = text[..offset]
        .rfind(|character| !is_word(character))
        .map_or(0, |byte| {
            byte + text[byte..].chars().next().map_or(0, char::len_utf8)
        });
    let end = text[offset..]
        .find(|character| !is_word(character))
        .map_or(text.len(), |byte| offset + byte);
    start..end
}

fn buffer_completion(text: &str, offset: usize) -> Vec<Completion> {
    let word = word_range(text, offset);
    let prefix = &text[word.start..offset];
    if prefix.is_empty() {
        return Vec::new();
    }
    let mut distinct = std::collections::BTreeSet::new();
    for candidate in text.split(|character| !is_word(character)) {
        if candidate.len() <= 256
            && candidate.len() > prefix.len()
            && candidate.starts_with(prefix)
            && candidate != &text[word.clone()]
        {
            distinct.insert(candidate);
            if distinct.len() == MAX_ITEMS {
                break;
            }
        }
    }
    distinct
        .into_iter()
        .map(|candidate| Completion {
            label: candidate.to_owned(),
            insert: candidate.to_owned(),
            range: word.clone(),
        })
        .collect()
}

#[derive(Clone, PartialEq, Eq)]
struct View {
    revision: u64,
    visible: Range<usize>,
}

struct HighlightJob {
    view: View,
    stop: Arc<AtomicBool>,
    replies: Receiver<io::Result<Vec<Highlight>>>,
    thread: Option<JoinHandle<()>>,
}

impl HighlightJob {
    fn start(program: Program, path: &Path, text: String, view: View) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&stop);
        let (send, replies) = mpsc::sync_channel(1);
        let document = (path.to_string_lossy().into_owned(), text, view.clone());
        let thread = thread::Builder::new()
            .name("farma-highlighter".to_owned())
            .spawn(move || {
                let reply =
                    external_highlight(&program, &document.0, &document.1, &document.2, &cancel);
                if !cancel.load(Ordering::Relaxed) {
                    remember(&HIGHLIGHT_STATUS, reply.as_ref().map(|_| ()));
                }
                let _ = send.send(reply);
            })?;
        Ok(Self {
            view,
            stop,
            replies,
            thread: Some(thread),
        })
    }
}

impl Drop for HighlightJob {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn external_highlight(
    program: &Program,
    path: &str,
    text: &str,
    view: &View,
    stop: &AtomicBool,
) -> io::Result<Vec<Highlight>> {
    #[derive(Deserialize)]
    struct ResultFrame {
        revision: u64,
        spans: Vec<ProtocolSpan>,
    }
    #[derive(Deserialize)]
    struct ProtocolSpan {
        start_byte: usize,
        end_byte: usize,
        kind: HighlightKind,
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut process = wire::Process::spawn(program, wire::Format::Plugin)?;
    let stopped = || stop.load(Ordering::Relaxed);
    process.send(&json!({"method": "hello", "major": 1}), deadline, &stopped)?;
    if process.receive(deadline, &stopped)?["major"] != 1 {
        return Err(io::Error::other(i18n::tr("incompatible protocol")));
    }
    process.send(
        &json!({
            "method": "editor.highlight",
            "revision": view.revision,
            "path": path,
            "text": text,
            "start_byte": view.visible.start,
            "end_byte": view.visible.end,
        }),
        deadline,
        &stopped,
    )?;
    let reply: ResultFrame = serde_json::from_value(process.receive(deadline, &stopped)?)
        .map_err(|_| io::Error::other(i18n::tr("invalid highlight response")))?;
    if reply.revision != view.revision || reply.spans.len() > MAX_SPANS {
        return Err(io::Error::other(i18n::tr(
            "invalid highlight revision or span count",
        )));
    }
    let spans: Vec<_> = reply
        .spans
        .into_iter()
        .map(|span| Highlight {
            range: span.start_byte..span.end_byte,
            kind: span.kind,
        })
        .collect();
    if spans.iter().any(|span| {
        span.range.is_empty()
            || !text.is_char_boundary(span.range.start)
            || !text.is_char_boundary(span.range.end)
    }) || spans
        .windows(2)
        .any(|pair| pair[0].range.end > pair[1].range.start)
    {
        return Err(io::Error::other(i18n::tr("invalid highlight byte ranges")));
    }
    Ok(spans
        .into_iter()
        .filter(|span| span.range.end > view.visible.start && span.range.start < view.visible.end)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_uses_unicode_prefix_and_replaces_the_whole_word() {
        let text = "café capital capstone capzzz";
        let offset = text.len() - 3;
        let suggestions = buffer_completion(text, offset);
        assert_eq!(suggestions.len(), 2);
        assert_eq!(suggestions[0].label, "capital");
        assert_eq!(&text[suggestions[0].range.clone()], "capzzz");
        let text = "café cafeteria caféine caf";
        let suggestions = buffer_completion(text, text.len());
        assert!(suggestions.iter().any(|item| item.label == "caféine"));
    }
}

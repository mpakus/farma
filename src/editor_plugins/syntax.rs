use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;

use ropey::Rope;

use crate::syntax::{Highlight, LineState, MAX_LINE_BYTES, Syntax};

const CHECKPOINT_BYTES: usize = 16 * 1024;

struct Request {
    buffer: Rope,
    rows: Range<usize>,
    changed_from: Option<usize>,
    cancel: Arc<AtomicBool>,
}

pub(super) struct EditorSyntax {
    pub(super) language: Syntax,
    requests: Sender<Request>,
    replies: Receiver<Vec<Highlight>>,
    active: Option<(Range<usize>, Arc<AtomicBool>)>,
    cached: Option<(Range<usize>, Vec<Highlight>)>,
    changed_from: Option<usize>,
}

impl EditorSyntax {
    pub(super) fn detect(path: &Path, buffer: &Rope) -> Option<Syntax> {
        let line = buffer.line(0);
        let prefix = line.slice(..line.len_chars().min(256));
        Syntax::detect(path, &Cow::from(prefix))
    }

    pub(super) fn new(language: Syntax) -> Option<Self> {
        let (requests, work) = mpsc::channel();
        let (done, replies) = mpsc::channel();
        thread::Builder::new()
            .name("farma-editor-syntax".to_owned())
            .spawn(move || {
                let mut checkpoints = BTreeMap::new();
                for request in work {
                    let spans = color_rows(language, &mut checkpoints, &request);
                    if done.send(spans).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            language,
            requests,
            replies,
            active: None,
            cached: None,
            changed_from: None,
        })
    }

    pub(super) fn changed(&mut self, row: usize) {
        self.cancel();
        self.cached = None;
        self.changed_from = Some(self.changed_from.map_or(row, |old| old.min(row)));
    }

    pub(super) fn cancel(&self) {
        if let Some((_, cancel)) = &self.active {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn has_pending(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn poll(&mut self) {
        if self.active.is_none() {
            return;
        }
        match self.replies.try_recv() {
            Ok(spans) => {
                let (rows, cancel) = self.active.take().expect("active syntax request");
                if !cancel.load(Ordering::Relaxed) {
                    self.cached = Some((rows, spans));
                }
            }
            Err(TryRecvError::Disconnected) => self.active = None,
            Err(TryRecvError::Empty) => {}
        }
    }

    pub(super) fn highlight(&mut self, buffer: &Rope, rows: Range<usize>) -> &[Highlight] {
        self.poll();
        if let Some((cached, spans)) = &self.cached
            && *cached == rows
        {
            self.cancel();
            return spans;
        }
        if let Some((active, cancel)) = &self.active {
            if *active != rows {
                cancel.store(true, Ordering::Relaxed);
            }
        } else {
            let cancel = Arc::new(AtomicBool::new(false));
            let request = Request {
                buffer: buffer.clone(),
                rows: rows.clone(),
                changed_from: self.changed_from.take(),
                cancel: Arc::clone(&cancel),
            };
            if self.requests.send(request).is_ok() {
                self.active = Some((rows, cancel));
            }
        }
        &[]
    }
}

impl Drop for EditorSyntax {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn color_rows(
    language: Syntax,
    checkpoints: &mut BTreeMap<usize, LineState>,
    request: &Request,
) -> Vec<Highlight> {
    if let Some(row) = request.changed_from {
        // A checkpoint is the parser state *before* its line.
        checkpoints.split_off(&(row + 1));
    }
    let (first, mut state) = checkpoints
        .range(..=request.rows.start)
        .next_back()
        .map_or_else(
            || (0, language.state()),
            |(&row, state)| (row, state.clone()),
        );
    let buffer = &request.buffer;
    let mut byte = buffer.line_to_byte(first);
    let mut highlights = Vec::new();
    for (row, line) in (first..request.rows.end).zip(buffer.lines_at(first)) {
        if request.cancel.load(Ordering::Relaxed) {
            break;
        }
        let end = byte + line.len_bytes();
        if line.len_bytes() <= MAX_LINE_BYTES {
            let spans = state.highlight_line(&Cow::from(line));
            if row >= request.rows.start {
                highlights.extend(spans.into_iter().map(|mut span| {
                    span.range = (byte + span.range.start)..(byte + span.range.end);
                    span
                }));
            }
        } else {
            state = language.state();
        }
        if byte / CHECKPOINT_BYTES != end / CHECKPOINT_BYTES {
            checkpoints.insert(row + 1, state.clone());
        }
        byte = end;
    }
    highlights
}

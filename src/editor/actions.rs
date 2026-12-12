use super::{Editor, i18n};
use crate::editor_plugins::actions::{self, Action, Proposal};
use std::io;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
};

pub(super) struct Pending {
    cancel: Arc<AtomicBool>,
    reply: Receiver<io::Result<Proposal>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Editor {
    pub(crate) fn run_action(&mut self, action: Action) {
        self.cancel_completion();
        self.typing = false;
        self.status.clear();
        if self.block.is_some() {
            self.status = i18n::tr("Use a linear selection.").into();
            return;
        }
        let range = self.range();
        if action == Action::External {
            if range.is_empty() {
                self.status = i18n::tr("Select text first.").into();
                return;
            }
            if range.len() > 256 * 1024 {
                self.status = i18n::tr("plugin request too large").into();
                return;
            }
            let text = self.buffer.byte_slice(range.clone()).to_string();
            let revision = self.revision;
            let cancel = Arc::new(AtomicBool::new(false));
            let stop = Arc::clone(&cancel);
            let (tx, reply) = mpsc::channel();
            match std::thread::Builder::new()
                .name("farma-editor-action".into())
                .spawn(move || {
                    let _ = tx.send(actions::external(&text, range, revision, &stop));
                }) {
                Ok(_) => {
                    self.action = Some(Pending { cancel, reply });
                    self.status = i18n::tr("Running extension · Esc Cancel").into();
                }
                Err(e) => self.status = e.to_string(),
            }
            return;
        }
        let result = actions::propose(
            action,
            &self.buffer.to_string(),
            self.cursor,
            range,
            self.revision,
            self.document.newline(),
        );
        self.finish_action(result);
    }

    pub(super) fn poll_action(&mut self) {
        let Some(action) = &self.action else {
            return;
        };
        let reply = match action.reply.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(io::Error::other(i18n::tr("process stopped"))),
        };
        self.action = None;
        crate::editor_plugins::remember(
            &crate::editor_plugins::ACTION_STATUS,
            reply.as_ref().map(|_| ()),
        );
        self.finish_action(reply);
    }

    fn finish_action(&mut self, result: io::Result<Proposal>) {
        self.status.clear();
        match result {
            Ok(proposal) => self.apply_proposal(proposal),
            Err(error) => self.status = error.to_string(),
        }
    }

    pub(super) fn apply_proposal(&mut self, proposal: Proposal) {
        let range = proposal.start_byte..proposal.end_byte;
        if proposal.revision != self.revision
            || range.start > range.end
            || range.end > self.buffer.len_bytes()
            || [range.start, range.end].into_iter().any(|at| {
                let index = self.buffer.byte_to_char(at);
                self.buffer.char_to_byte(index) != at
                    || (index > 0
                        && self.buffer.get_char(index - 1) == Some('\r')
                        && self.buffer.get_char(index) == Some('\n'))
            })
        {
            self.status = i18n::tr("Invalid editor action.").into();
            return;
        }
        if let Some(text) = proposal.replacement {
            self.edit(range, &text, false);
        } else {
            self.move_to(range.end, (!range.is_empty()).then_some(range.start));
        }
    }
}

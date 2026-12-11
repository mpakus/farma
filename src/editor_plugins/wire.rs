use crate::i18n;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, poll};
use rustix::fs::{OFlags, fcntl_setfl};
use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::Value;

use super::Program;

pub(super) const TICK: Duration = Duration::from_millis(10);

#[derive(Clone, Copy)]
pub(crate) enum Format {
    Plugin,
    Lsp,
}

impl Format {
    fn frame_limit(self) -> usize {
        match self {
            Self::Plugin => 1024 * 1024,
            Self::Lsp => 4 * 1024 * 1024,
        }
    }

    pub(crate) fn packet(self, payload: &[u8]) -> io::Result<Vec<u8>> {
        if payload.len() > self.frame_limit() {
            return Err(io::Error::other(i18n::tr("plugin request too large")));
        }
        let length = u32::try_from(payload.len()).map_err(io::Error::other)?;
        let mut bytes = match self {
            Self::Plugin => length.to_be_bytes().to_vec(),
            Self::Lsp => format!("Content-Length: {length}\r\n\r\n").into_bytes(),
        };
        bytes.extend_from_slice(payload);
        Ok(bytes)
    }

    pub(crate) fn read(self, input: &mut BufReader<impl Read>) -> io::Result<Value> {
        let length = match self {
            Self::Plugin => {
                let mut header = [0; 4];
                input.read_exact(&mut header)?;
                u32::from_be_bytes(header) as usize
            }
            Self::Lsp => read_content_length(input)?,
        };
        if length == 0 || length > self.frame_limit() {
            return Err(io::Error::other(i18n::tr("invalid plugin message length")));
        }
        let mut bytes = vec![0; length];
        input.read_exact(&mut bytes)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| io::Error::other(i18n::tr("invalid plugin JSON")))
    }
}

fn read_content_length(input: &mut impl BufRead) -> io::Result<usize> {
    let mut length = None;
    let mut bounded = input.take(4096);
    let mut line = String::new();
    loop {
        line.clear();
        if bounded.read_line(&mut line)? == 0 || !line.ends_with("\r\n") {
            return Err(io::Error::other(i18n::tr(
                "invalid language server frame header",
            )));
        }
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            if length.is_some() {
                return Err(io::Error::other(i18n::tr(
                    "multiple language server content lengths",
                )));
            }
            length = value.trim().parse::<usize>().ok();
        }
    }
    length.ok_or_else(|| io::Error::other(i18n::tr("missing language server content length")))
}

pub(crate) struct Process {
    child: Child,
    input: Option<ChildStdin>,
    replies: Option<Receiver<io::Result<Value>>>,
    reader: Option<JoinHandle<()>>,
    reader_wake: Option<UnixStream>,
    format: Format,
}

// Closing the peer also interrupts an incomplete frame whose writer survived the process group.
struct ReplyPipe<R> {
    output: R,
    wake: UnixStream,
}

impl<R: Read + AsFd> Read for ReplyPipe<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut fds = [
            PollFd::new(&self.output, PollFlags::IN),
            PollFd::new(&self.wake, PollFlags::IN),
        ];
        rustix::io::retry_on_intr(|| poll(&mut fds, None))?;
        if fds[1].revents().is_empty() {
            self.output.read(buffer)
        } else {
            Ok(0)
        }
    }
}

impl Process {
    pub(crate) fn spawn(program: &Program, format: Format) -> io::Result<Self> {
        Self::spawn_in(program, format, None)
    }

    pub(crate) fn spawn_in(
        program: &Program,
        format: Format,
        directory: Option<&Path>,
    ) -> io::Result<Self> {
        let mut command = Command::new(&program.executable);
        if let Some(dir) = directory {
            command.current_dir(dir);
            if let Ok(host) = std::env::current_exe() {
                command.env("FARMA_PANEL_HOST", host);
            }
        }
        let child = command
            .args(&program.args)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut process = Self {
            child,
            input: None,
            replies: None,
            reader: None,
            reader_wake: None,
            format,
        };
        let input = process.child.stdin.take().expect("piped input");
        fcntl_setfl(&input, OFlags::NONBLOCK)?;
        process.input = Some(input);
        let output = process.child.stdout.take().expect("piped output");
        let (waker, wake) = UnixStream::pair()?;
        process.reader_wake = Some(waker);
        let (send, receive) = mpsc::sync_channel(2);
        let reader = thread::Builder::new()
            .name("farma-plugin-replies".to_owned())
            .spawn(move || {
                let mut output = BufReader::new(ReplyPipe { output, wake });
                loop {
                    let result = format.read(&mut output);
                    let failed = result.is_err();
                    if send.send(result).is_err() || failed {
                        break;
                    }
                }
            })?;
        process.replies = Some(receive);
        process.reader = Some(reader);
        Ok(process)
    }

    pub(crate) fn send(
        &mut self,
        value: &Value,
        deadline: Instant,
        stop: &impl Fn() -> bool,
    ) -> io::Result<()> {
        let data = serde_json::to_vec(value).map_err(io::Error::other)?;
        let packet = self.format.packet(&data)?;
        let mut remaining = packet.as_slice();
        let input = self.input.as_mut().expect("plugin input");
        while !remaining.is_empty() {
            check(deadline, stop)?;
            match input.write(remaining) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        i18n::tr("plugin pipe closed"),
                    ));
                }
                Ok(written) => remaining = &remaining[written..],
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(TICK),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub(crate) fn receive(&self, deadline: Instant, stop: &impl Fn() -> bool) -> io::Result<Value> {
        let replies = self.replies.as_ref().expect("plugin output");
        loop {
            check(deadline, stop)?;
            match replies.recv_timeout(TICK) {
                Ok(reply) => return reply,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::other(i18n::tr("plugin stopped")));
                }
            }
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.input.take();
        self.replies.take();
        self.reader_wake.take();
        if let Ok(raw) = i32::try_from(self.child.id())
            && let Some(group) = Pid::from_raw(raw)
        {
            let _ = kill_process_group(group, Signal::KILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn check(deadline: Instant, stop: &impl Fn() -> bool) -> io::Result<()> {
    if stop() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            i18n::tr("plugin request cancelled"),
        ));
    }
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            i18n::tr("plugin did not respond in time"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn closing_the_reader_interrupts_a_partial_frame_with_its_writer_still_open() {
        let (mut writer, output) = UnixStream::pair().unwrap();
        let (waker, wake) = UnixStream::pair().unwrap();
        writer.write_all(&[0, 0]).unwrap();
        let (reply, done) = mpsc::sync_channel(1);
        let reader = thread::spawn(move || {
            let mut input = BufReader::new(ReplyPipe { output, wake });
            reply.send(Format::Plugin.read(&mut input)).unwrap();
        });
        drop(waker);
        let error = done
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        reader.join().unwrap();
    }

    #[test]
    fn a_cancelled_child_is_reaped() {
        let process = Process::spawn(
            &Program {
                executable: PathBuf::from("/bin/sleep"),
                args: vec!["60".to_owned()],
            },
            Format::Lsp,
        )
        .unwrap();
        let pid = Pid::from_raw(i32::try_from(process.child.id()).unwrap()).unwrap();
        let interrupted = process
            .receive(Instant::now() + Duration::from_secs(1), &|| true)
            .unwrap_err();
        assert_eq!(interrupted.kind(), io::ErrorKind::Interrupted);
        drop(process);
        assert_eq!(
            rustix::process::test_kill_process(pid),
            Err(rustix::io::Errno::SRCH)
        );
    }
}

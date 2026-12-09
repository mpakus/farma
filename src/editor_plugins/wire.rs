use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustix::fs::{OFlags, fcntl_setfl};
use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::Value;

use super::Program;

pub(super) const TICK: Duration = Duration::from_millis(10);

#[derive(Clone, Copy)]
pub(super) enum Format {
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

    fn packet(self, payload: &[u8]) -> io::Result<Vec<u8>> {
        if payload.len() > self.frame_limit() {
            return Err(io::Error::other("plugin request too large"));
        }
        let length = u32::try_from(payload.len()).map_err(io::Error::other)?;
        let mut bytes = match self {
            Self::Plugin => length.to_be_bytes().to_vec(),
            Self::Lsp => format!("Content-Length: {length}\r\n\r\n").into_bytes(),
        };
        bytes.extend_from_slice(payload);
        Ok(bytes)
    }

    fn read(self, input: &mut BufReader<impl Read>) -> io::Result<Value> {
        let length = match self {
            Self::Plugin => {
                let mut header = [0; 4];
                input.read_exact(&mut header)?;
                u32::from_be_bytes(header) as usize
            }
            Self::Lsp => read_content_length(input)?,
        };
        if length == 0 || length > self.frame_limit() {
            return Err(io::Error::other("invalid plugin message length"));
        }
        let mut bytes = vec![0; length];
        input.read_exact(&mut bytes)?;
        serde_json::from_slice(&bytes).map_err(|_| io::Error::other("invalid plugin JSON"))
    }
}

fn read_content_length(input: &mut impl BufRead) -> io::Result<usize> {
    let mut length = None;
    let mut bounded = input.take(4096);
    let mut line = String::new();
    loop {
        line.clear();
        if bounded.read_line(&mut line)? == 0 || !line.ends_with("\r\n") {
            return Err(io::Error::other("invalid language server frame header"));
        }
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            if length.is_some() {
                return Err(io::Error::other("multiple language server content lengths"));
            }
            length = value.trim().parse::<usize>().ok();
        }
    }
    length.ok_or_else(|| io::Error::other("missing language server content length"))
}

pub(super) struct Process {
    child: Child,
    input: Option<ChildStdin>,
    replies: Option<Receiver<io::Result<Value>>>,
    reader: Option<JoinHandle<()>>,
    format: Format,
}

impl Process {
    pub(super) fn spawn(program: &Program, format: Format) -> io::Result<Self> {
        let child = Command::new(&program.executable)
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
            format,
        };
        let input = process.child.stdin.take().expect("piped input");
        fcntl_setfl(&input, OFlags::NONBLOCK)?;
        process.input = Some(input);
        let output = process.child.stdout.take().expect("piped output");
        let (send, receive) = mpsc::sync_channel(2);
        let reader = thread::Builder::new()
            .name("farma-plugin-replies".to_owned())
            .spawn(move || {
                let mut output = BufReader::new(output);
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

    pub(super) fn send(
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
                        "plugin pipe closed",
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

    pub(super) fn receive(&self, deadline: Instant, stop: &impl Fn() -> bool) -> io::Result<Value> {
        let replies = self.replies.as_ref().expect("plugin output");
        loop {
            check(deadline, stop)?;
            match replies.recv_timeout(TICK) {
                Ok(reply) => return reply,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::other("plugin stopped"));
                }
            }
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.input.take();
        self.replies.take();
        if let Ok(raw) = i32::try_from(self.child.id())
            && let Some(group) = Pid::from_raw(raw)
        {
            let _ = kill_process_group(group, Signal::KILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        // A child that moved out of its process group may retain its pipe.
        // The reader owns only that pipe and is allowed to drain independently.
        if let Some(reader) = self.reader.take()
            && reader.is_finished()
        {
            let _ = reader.join();
        }
    }
}

fn check(deadline: Instant, stop: &impl Fn() -> bool) -> io::Result<()> {
    if stop() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "plugin request cancelled",
        ));
    }
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "plugin did not respond in time",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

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

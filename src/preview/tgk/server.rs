//! TGK's headless JSON-lines API. Only normalized pixels ever reach the terminal.
use super::super::{Budget, MIB, Thumbnail, image_limits, thumbnail, tools::Running};
use super::{program, unavailable};
use base64::Engine as _;
use image::{ImageReader, metadata::Orientation};
use rustix::fs::{OFlags, fcntl_setfl};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Cursor, Write};
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::thread;
use std::time::Duration;
use tempfile::TempDir;

const PNG_LIMIT: usize = 6 * 1024 * 1024;
const LINE_LIMIT: u64 = 9 * MIB;

pub(super) struct Pipe {
    process: Running,
    stdout: BufReader<ChildStdout>,
    #[cfg(target_os = "macos")]
    pid: u32,
}

impl Pipe {
    pub(super) fn start(command: &mut Command) -> io::Result<Self> {
        let mut process = Running::stream(command)?;
        let stdout = process.child().stdout.take().ok_or_else(unavailable)?;
        fcntl_setfl(&stdout, OFlags::NONBLOCK)?;
        Ok(Self {
            #[cfg(target_os = "macos")]
            pid: process.child().id(),
            process,
            stdout: BufReader::new(stdout),
        })
    }

    // Read at most one line, or an exact byte count for a video chunk.
    pub(super) fn read(
        &mut self,
        buf: &mut Vec<u8>,
        limit: u64,
        line: bool,
        budget: &Budget<'_>,
    ) -> io::Result<()> {
        let start = buf.len();
        loop {
            budget.check()?;
            #[cfg(target_os = "macos")]
            crate::resident_memory::check(
                self.pid,
                512 * MIB,
                "decoder exceeded the preview memory limit",
            )?;
            let available = match self.stdout.fill_buf() {
                Ok([]) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(data) => data,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(4));
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            let remaining =
                usize::try_from(limit).map_err(|_| unavailable())? - (buf.len() - start);
            let available = &available[..available.len().min(remaining)];
            let end = if line {
                memchr::memchr(b'\n', available).map(|i| i + 1)
            } else {
                None
            };
            let take = end.unwrap_or(available.len());
            buf.extend_from_slice(&available[..take]);
            self.stdout.consume(take);
            if end.is_some() || (!line && take == remaining) {
                return Ok(());
            }
            if take == remaining {
                return Err(unavailable());
            }
        }
    }
}

pub(super) struct Server {
    pipe: Pipe,
    input: ChildStdin,
    cell: (u32, u32),
    shown: Option<(u32, u32)>,
    edge: u32,
    sequence: u64,
}

fn size(data: &Value) -> Option<(u32, u32)> {
    let dimension = |k: &str| u32::try_from(data[k].as_u64()?).ok().filter(|d| *d > 0);
    Some((dimension("width")?, dimension("height")?))
}

impl Server {
    pub(super) fn start(dir: &TempDir, edge: u32, budget: &Budget<'_>) -> io::Result<Self> {
        budget.check()?;
        let mut command = Command::new(program().ok_or_else(unavailable)?);
        command
            .args(["serve", "--cache", "cache"])
            // TGK reports SVG layout in CSS pixels. Keep the raster in the
            // same units so removing cell padding cannot crop a Retina frame.
            .env("TGK_SCALE", "1")
            .current_dir(dir.path())
            .stdin(Stdio::piped());
        let mut pipe = Pipe::start(&mut command)?;
        let input = pipe.process.child().stdin.take().ok_or_else(unavailable)?;
        fcntl_setfl(&input, OFlags::NONBLOCK)?;
        let mut server = Self {
            pipe,
            input,
            cell: (1, 1),
            shown: None,
            edge,
            sequence: 0,
        };
        let hello = server.event(budget)?;
        let version = hello["protocol"]
            .as_str()
            .and_then(|s| s.strip_prefix("1."))
            .and_then(|s| s.parse::<u32>().ok());
        if hello["event"] != "hello" || version.is_none_or(|n| n < 3) {
            return Err(unavailable());
        }
        server.cell = size(&hello["cell"]).ok_or_else(unavailable)?;
        server.send(&json!({"op":"frames","as":"png","limit":PNG_LIMIT}))?;
        Ok(server)
    }

    fn send(&mut self, request: &Value) -> io::Result<()> {
        // Requests only name fixed scratch files. Never block on a stalled reader.
        writeln!(self.input, "{request}")
    }

    fn event(&mut self, budget: &Budget<'_>) -> io::Result<Value> {
        let mut line = Vec::new();
        self.pipe.read(&mut line, LINE_LIMIT, true, budget)?;
        serde_json::from_slice(&line).map_err(io::Error::other)
    }

    pub(super) fn open(&mut self, name: &str) -> io::Result<()> {
        self.shown = None;
        self.send(&json!({
            "op": "open", "view": "farma", "spec": {"image": name},
            "cols": (self.edge / self.cell.0).max(1),
            "rows": (self.edge / self.cell.1).max(1)
        }))
    }

    pub(super) fn advance(&mut self) -> io::Result<()> {
        self.send(
            &json!({"op":"ack","view":"farma","frame":self.sequence,"shown":true,"credit":true}),
        )
    }

    pub(super) fn frame(&mut self, budget: &Budget<'_>) -> io::Result<Thumbnail> {
        loop {
            let event = self.event(budget)?;
            if event["event"] == "error" {
                return Err(unavailable());
            }
            if event["view"] != "farma" {
                continue;
            }
            match event["event"].as_str() {
                Some("layout") => self.shown = size(&event["shown"]),
                Some("frame") => {
                    self.sequence = event["frame"].as_u64().ok_or_else(unavailable)?;
                    let data = event["png"].as_str().ok_or_else(unavailable)?;
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .map_err(io::Error::other)?;
                    if bytes.len() > PNG_LIMIT {
                        return Err(unavailable());
                    }
                    let mut reader =
                        ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
                    reader.limits(image_limits(self.edge, 16 * MIB));
                    let mut image = reader.decode().map_err(io::Error::other)?;
                    // TGK pads right and bottom to integral cells.
                    if let Some((w, h)) = self.shown
                        && (w, h) != (image.width(), image.height())
                        && w <= image.width()
                        && h <= image.height()
                    {
                        image = image.crop_imm(0, 0, w, h);
                    }
                    budget.check()?;
                    return thumbnail(
                        image,
                        self.edge,
                        Orientation::NoTransforms,
                        crate::quick_view::images::native_enabled(),
                    );
                }
                _ => {}
            }
        }
    }
}

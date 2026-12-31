//! Decode a single local stream. Each PNG passes through the same TGK session,
//! with one outstanding request and one reusable, private frame file.
use super::super::{Budget, PREVIEW_TIME, Thumbnail, tools, video::Container};
use super::server::{Pipe, Server};
use super::unavailable;
use std::fs::File;
use std::io::{self, Seek};
use std::process::Command;
use std::time::{Duration, Instant};

const EDGE: u32 = 480;
const MAX_BYTES: usize = 1024 * 1024;

fn read_png(pipe: &mut Pipe, budget: &Budget<'_>) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    pipe.read(&mut buf, 8, false, budget)?;
    if buf != b"\x89PNG\r\n\x1a\n" {
        return Err(unavailable());
    }
    loop {
        let start = buf.len();
        pipe.read(&mut buf, 8, false, budget)?;
        let length = u32::from_be_bytes(buf[start..start + 4].try_into().expect("chunk size"));
        if buf.len() + 4 > MAX_BYTES || length as usize > MAX_BYTES - buf.len() - 4 {
            return Err(unavailable());
        }
        pipe.read(&mut buf, u64::from(length) + 4, false, budget)?;
        if &buf[start + 4..start + 8] == b"IEND" {
            return Ok(buf);
        }
    }
}

pub(super) fn play(
    mut file: File,
    format: Container,
    seconds: f64,
    edge: u32,
    budget: &Budget<'_>,
    mut publish: impl FnMut(Thumbnail, f64) -> io::Result<()>,
) -> io::Result<()> {
    let edge = edge.min(EDGE);
    let dir = tools::scratch()?;
    let mut server = Server::start(&dir, edge, budget)?;
    file.rewind()?;
    let mut cmd = Command::new(tools::resolve("FFMPEG", "ffmpeg")?);
    let filter = format!(
        "fps=10,scale='min(iw,{edge})':'min(ih,{edge})':force_original_aspect_ratio=decrease"
    );
    cmd.current_dir(dir.path()).stdin(file).args([
        "-v",
        "error",
        "-nostdin",
        "-max_alloc",
        "134217728",
        "-filter_threads",
        "1",
        "-max_pixels",
        "16000000",
        "-ss",
        &format!("{seconds:.6}"),
    ]);
    format.input_options(&mut cmd).args([
        "-i",
        "/dev/fd/0",
        "-map",
        "0:v:0",
        "-an",
        "-sn",
        "-dn",
        "-vf",
        &filter,
        "-threads",
        "1",
        "-c:v",
        "png",
        "-compression_level",
        "1",
        "-pix_fmt",
        "rgb24",
        "-f",
        "image2pipe",
        "pipe:1",
    ]);
    let mut decoder = Pipe::start(&mut cmd)?;
    let mut due = Instant::now();
    let mut index = 0_u32;
    let mut next = Budget {
        cancel: budget.cancel,
        deadline: budget.deadline,
    };
    loop {
        let bytes = read_png(&mut decoder, &next)?;
        std::fs::write(dir.path().join("frame.png"), bytes)?;
        server.open("frame.png")?;
        let frame = server.frame(&next)?;
        while Instant::now() < due {
            next.check()?;
            std::thread::sleep(Duration::from_millis(5));
        }
        publish(frame, seconds + f64::from(index) / 10.0)?;
        index += 1;
        due = (due + Duration::from_millis(100)).max(Instant::now());
        next.deadline = Instant::now() + PREVIEW_TIME;
    }
}

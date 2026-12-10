use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use crate::i18n;

pub(crate) const OPENER: &str = if cfg!(target_os = "macos") {
    "open"
} else {
    "xdg-open"
};

#[derive(Debug)]
pub(crate) struct Launcher {
    program: OsString,
    child: Child,
}

impl Launcher {
    pub(crate) fn start(program: &OsStr, path: &Path) -> io::Result<Self> {
        let child = Command::new(program)
            .arg(std::path::absolute(path)?)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| launcher_error(program, &error))?;
        Ok(Self {
            program: program.to_owned(),
            child,
        })
    }

    pub(crate) fn finished(&mut self) -> io::Result<bool> {
        match self
            .child
            .try_wait()
            .map_err(|error| launcher_error(&self.program, &error))?
        {
            None => Ok(false),
            Some(status) if status.success() => Ok(true),
            Some(status) => Err(io::Error::other(i18n::format(
                "Could not open file with {0}: {1}",
                &[&self.program.to_string_lossy(), &status],
            ))),
        }
    }
}

fn launcher_error(program: &OsStr, error: &io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        i18n::format(
            "Could not open file with {0}: {1}",
            &[&program.to_string_lossy(), error],
        ),
    )
}

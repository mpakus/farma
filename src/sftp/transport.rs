use super::{config, disconnected, invalid};
use crate::{
    i18n::tr,
    safe::{self, Secret},
};
use rustix::{
    fs::{OFlags, fcntl_setfl},
    process::{Pid, Signal, kill_process_group},
};
use std::{
    env,
    ffi::OsString,
    io::{self, Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub(crate) struct Endpoint {
    host: String,
    user: String,
    port: u16,
}

impl Endpoint {
    pub(crate) fn binding(&self) -> String {
        format!("{}@{}:{}", self.user, self.host, self.port)
    }
}

fn command() -> io::Result<Command> {
    let mut cmd = Command::new("/usr/bin/ssh");
    cmd.arg("-F")
        .arg(config()?)
        .args([
            "-T",
            "-oStrictHostKeyChecking=yes",
            "-oUpdateHostKeys=no",
            "-oVerifyHostKeyDNS=no",
            "-oControlMaster=no",
            "-oControlPath=none",
            "-oClearAllForwardings=yes",
            "-oForwardAgent=no",
            "-oForwardX11=no",
            "-oPermitLocalCommand=no",
            "-oRemoteCommand=none",
            "-oConnectTimeout=10",
            "-oServerAliveInterval=10",
            "-oServerAliveCountMax=2",
            "-oForkAfterAuthentication=no",
            "-oRequestTTY=no",
            "-oLogLevel=ERROR",
        ])
        .env_remove("SSH_ASKPASS")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok(cmd)
}

pub(crate) fn endpoint(name: &str) -> io::Result<Endpoint> {
    if !super::alias(name) {
        return Err(invalid());
    }
    let mut proc = Transport::spawn(command()?.args(["-G", "--", name]), None)?;
    let mut data = Vec::new();
    let cancel = AtomicBool::new(false);
    proc.deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let mut buf = [0; 4096];
        let n = proc.io(&cancel, |c| c.stdout.as_mut().unwrap().read(&mut buf))?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        if data.len() > 256 * 1024 {
            return Err(invalid());
        }
    }
    let text = std::str::from_utf8(&data).map_err(|_| invalid())?;
    // A proxy can spawn its own authentication helper. Never offer a
    // destination password there or silently bypass a configured jump host.
    if text
        .lines()
        .any(|line| line.starts_with("proxyjump ") || line.starts_with("proxycommand "))
    {
        return Err(io::Error::other(tr(
            "Use SSH keys for profiles with a proxy.",
        )));
    }
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(k))
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 255
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-:".contains(&b))
            })
            .ok_or_else(disconnected)
    };
    Ok(Endpoint {
        host: get("hostname ")?.into(),
        user: get("user ")?.into(),
        port: get("port ")?.parse().map_err(|_| invalid())?,
    })
}

// The helper gets only a private socket name. Only a process in the spawned
// SSH process group can receive the one-shot response.
struct Ask {
    _dir: tempfile::TempDir,
    listener: UnixListener,
    password: Secret,
}

impl Ask {
    fn new(cmd: &mut Command, password: Secret) -> io::Result<Self> {
        let dir = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")?;
        let path = dir.path().join("ask");
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        cmd.env("SSH_ASKPASS", env::current_exe()?)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("FARMA_ASKPASS_SOCKET", path);
        Ok(Self {
            _dir: dir,
            listener,
            password,
        })
    }

    fn serve(&self, child: u32) -> io::Result<bool> {
        let (mut peer, _) = match self.listener.accept() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            other => other?,
        };
        let pid = peer_pid(&peer)?;
        if rustix::process::getpgid(Some(pid))?
            .as_raw_pid()
            .cast_unsigned()
            != child
        {
            return Err(disconnected());
        }
        peer.set_write_timeout(Some(Duration::from_millis(250)))?;
        peer.write_all(self.password.as_bytes())?;
        Ok(true)
    }
}

#[cfg(target_os = "linux")]
fn peer_pid(peer: &UnixStream) -> io::Result<Pid> {
    Ok(rustix::net::sockopt::socket_peercred(peer)?.pid)
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn peer_pid(peer: &UnixStream) -> io::Result<Pid> {
    use std::os::fd::AsRawFd;
    let mut pid: libc::pid_t = 0;
    let mut size = libc::socklen_t::try_from(size_of_val(&pid)).map_err(|_| invalid())?;
    // SAFETY: both outputs point to local values of the declared types, and
    // the borrowed stream owns a live socket for the duration of getsockopt.
    if unsafe {
        libc::getsockopt(
            peer.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &raw mut size,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Pid::from_raw(pid).ok_or_else(disconnected)
}

pub(crate) fn askpass(socket: OsString) -> io::Result<()> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(1025));
    let stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.take(1025).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > 1024 {
        return Err(disconnected());
    }
    let mut out = io::stdout().lock();
    out.write_all(&bytes)?;
    out.write_all(b"\n")
}

pub(super) struct Transport {
    child: Child,
    ask: Option<Ask>,
    pub deadline: Instant,
    pub drain_on_cancel: bool,
}

impl Transport {
    fn spawn(cmd: &mut Command, ask: Option<Ask>) -> io::Result<Self> {
        let t = Self {
            child: cmd
                .spawn()
                .map_err(|_| io::Error::other(tr("OpenSSH is required for SFTP.")))?,
            ask,
            deadline: Instant::now() + Duration::from_secs(12),
            drain_on_cancel: false,
        };
        fcntl_setfl(t.child.stdin.as_ref().unwrap(), OFlags::NONBLOCK)?;
        fcntl_setfl(t.child.stdout.as_ref().unwrap(), OFlags::NONBLOCK)?;
        Ok(t)
    }

    pub fn connect(name: &str, master: Option<Secret>) -> io::Result<Self> {
        let mut cmd = command()?;
        let ask = if let Some(master) = master {
            let ep = endpoint(name)?;
            let password = safe::unlock(name, &ep.binding(), &master)?;
            cmd.arg(format!("-oHostName={}", ep.host))
                .arg(format!("-oUser={}", ep.user))
                .arg(format!("-p{}", ep.port))
                .args([
                    "-oProxyCommand=none",
                    "-oCanonicalizeHostname=no",
                    "-oBatchMode=no",
                    "-oNumberOfPasswordPrompts=1",
                    "-oPreferredAuthentications=password",
                    "-oPasswordAuthentication=yes",
                    "-oKbdInteractiveAuthentication=no",
                ]);
            Some(Ask::new(&mut cmd, password)?)
        } else {
            cmd.args(["-oBatchMode=yes", "-oPreferredAuthentications=publickey"]);
            None
        };
        cmd.args(["-s", "--", name, "sftp"]);
        Self::spawn(&mut cmd, ask)
    }

    fn io(
        &mut self,
        cancel: &AtomicBool,
        mut op: impl FnMut(&mut Child) -> io::Result<usize>,
    ) -> io::Result<usize> {
        loop {
            if cancel.load(Ordering::Relaxed) {
                if !self.drain_on_cancel {
                    return Err(disconnected());
                }
                // Finish the outstanding upload packet so CLOSE and REMOVE can use this session.
                self.deadline = self.deadline.min(Instant::now() + Duration::from_secs(2));
            }
            if Instant::now() >= self.deadline {
                return Err(disconnected());
            }
            if let Some(ask) = &self.ask
                && ask.serve(self.child.id())?
            {
                self.ask = None;
            }
            match op(&mut self.child) {
                Ok(n) => return Ok(n),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(_) => return Err(disconnected()),
            }
        }
    }

    fn exact(&mut self, mut buf: &mut [u8], cancel: &AtomicBool) -> io::Result<()> {
        while !buf.is_empty() {
            let n = self.io(cancel, |c| c.stdout.as_mut().unwrap().read(buf))?;
            if n == 0 {
                return Err(disconnected());
            }
            buf = &mut buf[n..];
        }
        Ok(())
    }

    pub fn exchange(&mut self, packet: &[u8], cancel: &AtomicBool) -> io::Result<Vec<u8>> {
        let mut pending = packet;
        while !pending.is_empty() {
            let n = self.io(cancel, |c| c.stdin.as_mut().unwrap().write(pending))?;
            if n == 0 {
                return Err(disconnected());
            }
            pending = &pending[n..];
        }
        let mut len = [0; 4];
        self.exact(&mut len, cancel)?;
        let len = u32::from_be_bytes(len) as usize;
        if !(5..=262_144).contains(&len) {
            return Err(invalid());
        }
        let mut reply = vec![0; len];
        self.exact(&mut reply, cancel)?;
        self.ask = None;
        Ok(reply)
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        if let Ok(n) = i32::try_from(self.child.id())
            && let Some(group) = Pid::from_raw(n)
        {
            let _ = kill_process_group(group, Signal::KILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

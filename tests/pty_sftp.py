"""SFTP and Safe through F11. Pass --live with AsyncSSH for a loopback-only server."""
import asyncio
import json
import os
from pathlib import Path
import secrets
import select
import subprocess
import socket
import sys
import tempfile
import time
from unittest.mock import patch

import pty_smoke
from pty_smoke import PARENT, launch
from pty_docker import choose, ENTER, ESC, QUIT, F3

F4, F8 = b"\x1bOS", b"\x1b[19~"
PASSWORD = secrets.token_hex(16).encode()
MASTER = secrets.token_hex(20).encode()


def config(root, port):
    path = root / "ssh.config"
    path.write_text(f"""Host demo
  HostName 127.0.0.1
  User tester
  Port {port}
  StrictHostKeyChecking no
  UserKnownHostsFile "{root / 'known'}"
  GlobalKnownHostsFile /dev/null
  IdentityFile "{root / 'key'}"
  IdentitiesOnly yes
  IdentityAgent none
Host * !ignored -option me@host
""")
    return {"FARMA_SSH_CONFIG": str(path), "FARMA_HOME": str(root / "profile")}


def panel(term):
    term.wait_panels()
    choose(term, "SFTP")
    term.send(ENTER)
    screen = term.wait_for("demo/")
    assert all(s not in screen for s in ("ignored/", "-option/", "me@host/"))


def close(term):
    term.send(ESC)
    term.wait_panels(absent="demo/")
    term.send(QUIT)
    assert PASSWORD not in term.output and MASTER not in term.output


def setup(binary, root):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        sock.listen()
        sock.settimeout(6)
        env = config(root, sock.getsockname()[1])
        with launch(binary, root, root, env=env) as t:
            panel(t)
            t.send(ENTER)
            with sock.accept()[0]:
                t.send(ESC)
                t.wait_for("Open cancelled.")
            t.send(ENTER)
            sock.accept()[0].close()
            t.wait_for("SFTP disconnected")
            t.send(F4)
            t.wait_for("New remote password")
            t.send(b"\x1b[200~" + PASSWORD + b"\x1b[201~" + ENTER)
            t.wait_for("Safe passphrase")
            t.send(MASTER + ENTER)
            t.wait_for("Repeat Safe passphrase")
            t.send(MASTER + ENTER)
            t.wait_for("Safe updated.", timeout=40)
            close(t)
        store = root / "profile/safe.json"
        snapshot = store.read_bytes()
        assert store.stat().st_mode & 0o077 == 0
        assert b"demo" not in snapshot and b"tester" not in snapshot
        with launch(binary, root, root, env=env) as t:
            panel(t)
            t.send(ENTER)
            t.wait_for("Unlock Safe")
            t.send(b"wrong passphrase" + ENTER)
            t.wait_for("Cannot unlock", timeout=40)
            t.send(F8)
            t.wait_for("Enter Safe passphrase")
            t.send(ESC)
            t.wait_for("demo/", absent="Farma Safe")
            close(t)
        assert snapshot == store.read_bytes()
        config(root, 1)
        with launch(binary,root,root,env=env) as t:
            panel(t)
            t.send(ENTER)
            t.wait_for("Unlock Safe")
            t.send(MASTER + ENTER)
            t.wait_for("Cannot unlock", timeout=40)
            close(t)
        assert snapshot == store.read_bytes()
        for f in (root / "profile").rglob("*"):
            if f.is_file():
                assert PASSWORD not in f.read_bytes() and MASTER not in f.read_bytes()
        with patch.object(pty_smoke, "COLS", 54), launch(binary,root,root,env={**env,"LC_ALL":"ja_JP.UTF-8"}) as t:
            t.wait_for("設定")
            choose(t,"SFTP")
            t.send(ENTER)
            t.wait_for("demo/")
            t.send(ENTER)
            t.wait_for("金庫を開く")
            t.send(ESC)
            t.wait_for("demo/", absent="金庫を開く")
            t.send(ESC)
            t.wait_for("設定", absent="demo/")
            t.send(QUIT)
    print("SFTP profiles, dropped connection, cancellation, encrypted Safe, wrong passphrase and Japanese controls passed.")


def cli(binary, root):
    """The command accepts no secret arguments and refuses redirected input."""
    env = {**os.environ, **config(root, 22), "LC_ALL": "C"}
    cmd = [binary, "--safe", "set", "ftp", "demo"]
    assert subprocess.run(cmd, env=env, input=b"", capture_output=True).returncode
    store = root / "profile/safe.json"
    for protocol in ("ftp", "ftps", "ssh", "sftp"):
        master, slave = os.openpty()
        log = bytearray()
        try:
            with subprocess.Popen([*cmd[:3], protocol, "demo"], stdin=slave,
                                  stdout=slave, stderr=slave, start_new_session=True, env=env) as proc:
                try:
                    for label, value in ((b"New remote password", PASSWORD),
                                         (b"Safe passphrase", MASTER),
                                         (b"Repeat Safe passphrase", MASTER),
                                         (b"Safe updated.", None)):
                        while label not in log:
                            assert select.select([master], [], [], 30)[0], protocol
                            log.extend(os.read(master, 4096))
                        if value:
                            os.write(master, value + ENTER)
                    assert proc.wait(timeout=5) == 0
                finally:
                    if proc.poll() is None:
                        proc.kill()
        finally:
            os.close(master)
            os.close(slave)
        for secret in (PASSWORD, MASTER):
            assert secret not in log and secret not in store.read_bytes()
    assert len(json.loads(store.read_text())) == 4
    print("No-echo Safe CLI, redirected-input refusal and separate FTP, FTPS, SSH and SFTP records passed.")


async def live(binary, root):
    import asyncssh
    home = root / "remote"
    (home / "日本").mkdir(parents=True)
    note = home / "日本/hello [1].txt"
    note.write_text("Hello from SFTP\n" + "x\n"*40000)
    (home / "link").symlink_to(note)
    key = asyncssh.generate_private_key("ssh-ed25519")
    key.write_private_key(root / "key")
    os.chmod(root / "key", 0o600)
    hostkey = asyncssh.generate_private_key("ssh-ed25519")
    methods = []
    connections = []

    class Server(asyncssh.SSHServer):
        def connection_made(self, connection):
            connections.append(connection)

        def public_key_auth_supported(self):
            return True

        def validate_public_key(self, user, presented):
            if user == "tester" and presented == key.convert_to_public():
                methods.append("key")
                return True
            return False

        def password_auth_supported(self):
            return True

        def validate_password(self, user, passwd):
            if user == "tester" and passwd.encode() == PASSWORD:
                methods.append("password")
                return True
            return False

    server = await asyncssh.create_server(Server, "127.0.0.1", 0, server_host_keys=[hostkey],
                                          sftp_factory=lambda chan: asyncssh.SFTPServer(chan, chroot=str(home)))
    port = server.get_port()
    env = config(root, port)
    known = root / "known"

    def pin(k):
        known.write_bytes(f"[127.0.0.1]:{port} ".encode() + k.export_public_key())

    def run():
        pin(hostkey)
        with launch(binary, root, root, env=env) as t:
            panel(t)
            start = time.monotonic()
            t.send(ENTER)
            screen = t.wait_for("日本/")
            print(f"Loopback SSH + SFTP listing in {1000*(time.monotonic()-start):.0f} ms")
            assert "link/" not in screen
            t.send(ENTER)
            t.wait_for("hello [1].txt")
            t.send(F3)
            t.wait_for("Hello from SFTP")
            assert len(connections) == 1
            t.send(ESC)
            t.wait_for("hello [1].txt", absent="Hello from SFTP")
            t.send(PARENT)
            t.wait_for("日本/")
            t.send(PARENT)
            t.wait_for("demo/")
            pin(asyncssh.generate_private_key("ssh-ed25519"))
            before = known.read_bytes()
            t.send(ENTER)
            t.wait_for("SFTP disconnected")
            assert known.read_bytes() == before
            pin(hostkey)
            t.send(F4)
            t.wait_for("New remote password")
            t.send(PASSWORD + ENTER + MASTER + ENTER + MASTER + ENTER)
            t.wait_for("Safe updated.", timeout=40)
            close(t)
        with launch(binary, root, root, env=env) as t:
            panel(t)
            t.send(ENTER)
            t.wait_for("Unlock Safe")
            t.send(MASTER + ENTER)
            t.wait_for("日本/", timeout=40)
            assert methods[-1] == "password"
            t.send(PARENT)
            t.wait_for("demo/")
            t.send(F8)
            t.wait_for("Enter Safe passphrase")
            t.send(MASTER + ENTER)
            t.wait_for("Safe updated.", timeout=40)
            close(t)
        assert json.loads((root / "profile/safe.json").read_text()) == {}
        assert note.read_text().startswith("Hello from SFTP\n")
        print("Live SFTP key and Safe password, nested Unicode names, changed host key, session reuse, F3 and removal passed.")

    async with server:
        await asyncio.to_thread(run)


if __name__ == "__main__":
    exe = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        if "--cli" in sys.argv:
            cli(exe, root)
        elif "--live" in sys.argv:
            asyncio.run(live(exe, root))
        else:
            setup(exe, root)

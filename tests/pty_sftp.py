"""SFTP and Safe through F11. Pass --live with AsyncSSH for a loopback-only server."""
import asyncio
import hashlib
import zipfile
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
import threading
from unittest.mock import patch

import pty_smoke
from pty_smoke import DOWN, END, F5, HOME, INSERT, PARENT, launch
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


def downloads(binary, root, env, paused, resume):
    """Hold the second READ open so changes happen after bytes have been staged."""
    left, dst, remote = (root / n for n in ("left", "downloads", "remote/batch"))
    for folder in (left, dst, remote):
        folder.mkdir()
    a, b, c = names = ("a [雪].dat", "b.bin", "cursor.txt")
    data = [bytes(range(256)) * 400, b"\0B", b"cursor"]
    for name, content in zip(names, data):
        (remote / name).write_bytes(content)

    def open_batch(t):
        panel(t)
        t.send(ENTER)
        t.wait_for("batch/")
        t.send(F5)
        t.wait_for("Select a regular file")
        t.send(ENTER)
        t.wait_for("F5 Download", absent="Select a regular file")
        t.wait_for(c)

    def start(t, count=1, path=None):
        t.send(F5)
        t.wait_for(f"Download {count} file(s) to")
        if path:
            t.send(b"\x1b[Z\x15\x1b[200~" + str(path).encode() + b"\x1b[201~")
            t.wait_for(path.name)
        t.send(ENTER)

    with launch(binary, left, dst, env=env) as t:
        open_batch(t)
        t.send(INSERT + INSERT + F5)
        t.wait_for("Download 2 file(s) to")
        t.send(ESC)
        t.wait_for("F5 Download", absent="Download 2 file")
        assert not list(dst.iterdir())
        start(t, 2)
        t.wait_for("Copy finished · 2 copied")
        assert sorted(p.name for p in dst.iterdir()) == [a, b]
        assert [(dst / n).read_bytes() for n in (a, b)] == data[:2]
        sub = dst / "other folder"
        sub.mkdir()
        start(t, path=sub)
        t.wait_for("Copy finished · 1 copied")
        assert (sub / c).read_bytes() == data[2]
        t.send(HOME)
        for choice in (ESC, b"s", b"r", b"a", b"o"):
            start(t)
            t.wait_for("Destination exists")
            t.send(choice)
            if choice == b"r":
                t.wait_for("New name")
                t.send(b"renamed.dat" + ENTER)
            if choice == ESC:
                t.wait_for("Copy cancelled")
            elif choice == b"s":
                t.wait_for("1 skipped")
            else:
                t.wait_for("Copy finished · 1 copied")
            assert (dst / a).read_bytes() == data[0] * (2 if choice == b"a" else 1)
        assert (dst / "renamed.dat").read_bytes() == data[0]
        start(t)
        t.wait_for("Destination exists")
        (dst / a).rename(dst / "kept")
        (dst / a).write_bytes(b"replacement")
        t.send(b"o")
        t.wait_for("1 errors")
        assert (dst / a).read_bytes() == b"replacement"
        t.send(INSERT + INSERT)
        start(t, 2)
        t.wait_for("Destination exists")
        t.send(b"mr")
        t.wait_for("2 copied")
        assert (dst / "a [雪] (1).dat").read_bytes() == data[0]
        assert (dst / "b (1).bin").read_bytes() == data[1]
        close(t)

    for case in ("stale", "mtime", "replace", "cancel", "arrival", "symlink", "truncate"):
        out = root / case
        out.mkdir()
        target, source = out / a, remote / a
        source.write_bytes(data[0])
        os.utime(source, (1500000000, 1500000000))
        if case != "arrival":
            target.write_bytes(b"original")
        with launch(binary, left, out, env=env) as t:
            open_batch(t)
            if case == "symlink":
                target.unlink()
                target.symlink_to(dst / "kept")
                start(t)
                t.wait_for("Expected a regular file.")
                assert target.is_symlink() and (dst / "kept").read_bytes() == data[0]
                close(t)
                continue
            paused.clear()
            resume.clear()
            try:
                start(t)
                if case != "arrival":
                    t.wait_for("Destination exists")
                    if case == "stale":
                        source.write_bytes(b"changed before approval")
                    t.send(b"o")
                if case != "stale":
                    assert paused.wait(8), case
                    assert list(out.glob(".farma-copy-*")), case
                    if case == "mtime":
                        os.utime(source, (1600000000, 1600000000))
                    elif case == "replace":
                        source.rename(remote / "old")
                        source.write_bytes(b"new path")
                    elif case == "truncate":
                        source.write_bytes(b"short")
                    elif case == "arrival":
                        target.write_bytes(b"late arrival")
                    elif case == "cancel":
                        t.send(ESC)
                        t.wait_for("Copy cancelled · 0 copied · 0 skipped · 0 errors", timeout=4)
            finally:
                resume.set()
            if case != "cancel":
                t.wait_for("1 errors")
                if case != "arrival":
                    t.wait_for("SFTP source changed")
            assert target.read_bytes() == (b"late arrival" if case == "arrival" else b"original")
            assert not list(out.glob(".farma-copy-*"))
            if case == "cancel":
                t.send(PARENT)
                t.wait_for("demo/")
            close(t)
    partial = root / "partial"
    partial.mkdir()
    (remote / a).write_bytes(data[0])
    (remote / "0-empty").touch()
    with launch(binary, left, partial, env=env) as t:
        open_batch(t)
        t.send(INSERT + INSERT)
        paused.clear()
        resume.clear()
        try:
            start(t, 2)
            assert paused.wait(8)
            t.send(b"\x03")
            t.wait_for("Copy cancelled · 1 copied · 0 skipped · 0 errors", timeout=4)
        finally:
            resume.set()
        assert list(partial.iterdir()) == [partial / "0-empty"]
        assert not (partial / "0-empty").read_bytes()
        close(t)

    packed = root / "packed"
    packed.mkdir()
    archive = packed / "files.zip"
    with zipfile.ZipFile(archive, "w") as z:
        z.writestr("inside.txt", "unchanged")
    original = archive.read_bytes()
    with launch(binary, left, packed, env=env) as t:
        t.wait_panels()
        t.send(b"\t" + HOME + DOWN + ENTER)
        t.wait_for("inside.txt")
        t.send(b"\t")
        panel(t)
        t.send(ENTER)
        t.wait_for("batch/")
        t.send(ENTER)
        t.wait_for("0-empty")
        t.send(F5)
        t.wait_for("Choose a local destination folder.")
        close(t)
    assert archive.read_bytes() == original

    with patch.object(pty_smoke, "COLS", 54), launch(
            binary, left, dst, env={**env, "LC_ALL": "ja_JP.UTF-8"}) as t:
        t.wait_for("設定")
        choose(t, "SFTP")
        t.send(ENTER)
        t.wait_for("demo/")
        t.send(ENTER)
        t.wait_for("batch/")
        t.send(ENTER)
        t.wait_for("0-empty")
        t.send(F5)
        t.wait_for("ダウンロード先")
        t.send(ESC)
        t.wait_for("0-empty", absent="ダウンロード先")
        t.send(ESC)
        t.wait_for("設定", absent="0-empty")
        t.send(QUIT)

    # Stream past the F3 snapshot limit. A reload picks up the new file.
    with launch(binary, left, dst, env=env) as t:
        open_batch(t)
        large = remote / "z-big"
        with large.open("wb") as f:
            f.seek(64 * 1024 * 1024)
            f.write(b"end")
        t.send(b"\x12")
        t.wait_for("z-big")
        t.send(END)
        start(t)
        t.wait_for("Copy finished · 1 copied", timeout=75)
        with large.open("rb") as src, (dst / large.name).open("rb") as result:
            assert hashlib.file_digest(src, "sha256").digest() == hashlib.file_digest(result, "sha256").digest()
        close(t)
    print("SFTP F5 selection, collision choices, stale destination, source changes, cancellation and cleanup passed.")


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

    paused, resume = threading.Event(), threading.Event()
    resume.set()

    fault = {}

    class Files(asyncssh.SFTPServer):
        async def write(self, file_obj, offset, data):
            if offset == 32768:
                if fault.get("case") == "write_fail":
                    raise asyncssh.SFTPFailure("write rejected")
                if not resume.is_set() and fault.get("case") != "cancel_backup":
                    paused.set()
                    await asyncio.to_thread(resume.wait, 12)
            return super().write(file_obj, offset, data)

        def remove(self, path):
            if path.endswith(b".bak") and fault.get("case") == "keep_backup":
                raise asyncssh.SFTPFailure("cleanup rejected")
            return super().remove(path)

        async def rename(self, oldpath, newpath):
            if oldpath.endswith(b".part") and fault.get("case") in ("publish_fail", "rollback_conflict"):
                assert fault["backed_up"]
                if fault["case"] == "rollback_conflict":
                    (home / newpath.decode()).write_bytes(b"replacement")
                raise asyncssh.SFTPFailure("publish rejected")
            result = super().rename(oldpath, newpath)
            if newpath.endswith(b".bak"):
                fault["backed_up"] = True
                if fault.get("case") == "cancel_backup":
                    paused.set()
                    await asyncio.to_thread(resume.wait, 12)
            return result

        async def read(self, file_obj, offset, size):
            if offset == 32768 and not resume.is_set():
                paused.set()
                await asyncio.to_thread(resume.wait, 12)
            return super().read(file_obj, offset, size)

    server = await asyncssh.create_server(Server, "127.0.0.1", 0, server_host_keys=[hostkey],
                                          sftp_factory=lambda chan: Files(chan, chroot=str(home)))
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

        if "--uploads" not in sys.argv:
            downloads(binary, root, env, paused, resume)
        from pty_sftp_upload import uploads
        uploads(binary, root, env, paused, resume, fault, panel, close)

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

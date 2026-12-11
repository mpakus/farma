"""Exercise the default Docker panel, its CLI arguments and per-operation snapshots."""
import base64
import fcntl
from contextlib import contextmanager
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import time
from unittest.mock import patch

import pty_smoke
from pty_smoke import DOWN, HOME, PARENT, launch

F11, F3, ENTER, ESC, QUIT = b"\x1b[23~", b"\x1bOR", b"\r", b"\x1b", b"\x1b[21~"

FIXTURE = r'''
import fcntl, json, os, pathlib, sys, time
root = pathlib.Path(os.environ["QA_DOCKER"])
args = sys.argv[1:]
with (root / "calls").open("a") as log:
    print(json.dumps(args), file=log)
if args == ["context","ls","--format","{{json .Name}}"]:
    for name in ["alpha", "beta", "offline", "slow"]:
        print(json.dumps(name))
    sys.exit()
assert args[:1] == ["--context"]
ctx = args[1]
assert args[2] == "container"
cid = ("a" if ctx == "alpha" else "b") * 64
if ctx == "offline":
    print("daemon unavailable", file=sys.stderr)
    sys.exit(1)
if ctx == "slow":
    lock = (root / "slow.lock").open("w")
    fcntl.flock(lock, fcntl.LOCK_EX)
    (root / "started").touch()
    time.sleep(25)
if args[3] == "logs":
    assert args[4:] == ["--tail","200",cid]
    sys.stdout.buffer.write((root / "log").read_bytes())
    sys.stdout.flush()
    print("stderr tail", file=sys.stderr)
elif "--filter" in args:
    assert args[3:8] == ["ls","--all","--no-trunc","--filter","id="+cid]
    if not (root / "gone").exists():
        print(json.dumps([cid, "web", ctx + "-image", "exited", "8080/tcp"]))
else:
    assert args[3:7] == ["ls","--all","--no-trunc","--format"]
    print(json.dumps([cid, "web"]))
    if (root / "many").exists():
        for i in range(130):
            print(json.dumps([f"{i:064x}", f"other{i}"]))
'''


@contextmanager
def session(binary, env, flag="--docker-provider", *, cwd=None):
    proc = subprocess.Popen([binary, flag], stdin=subprocess.PIPE,
                            stdout=subprocess.PIPE, env={**os.environ, **env}, cwd=cwd)
    def request(message):
        data = json.dumps(message).encode()
        proc.stdin.write(struct.pack(">I", len(data)) + data)
        proc.stdin.flush()
        length, = struct.unpack(">I", proc.stdout.read(4))
        return json.loads(proc.stdout.read(length))
    try:
        assert request({"method": "hello", "major": 1}) == {"major": 1}
        def call(method, **params):
            reply = request({"id": "test", "method": "panel."+method, "params": params})
            assert reply["id"] == "test", reply
            return reply
        yield call
    finally:
        proc.stdin.close()
        try:
            assert proc.wait(timeout=4) == 0
        finally:
            proc.kill()
            proc.wait()
            proc.stdout.close()


def protocol(binary, env, root):
    cid = "a" * 64
    (root / "many").touch()
    with session(binary, env) as call:
        page = call("list", dir="alpha", offset=0, limit=128)["result"]
        assert len(page["entries"]) == 128 and page["more"]
        (root / "many").unlink()
        page = call("list", dir="alpha", offset=128, limit=128)["result"]
        assert len(page["entries"]) == 3 and not page["more"]
    old = b"start" + b"x" * 120000 + b"end\n"
    (root / "log").write_bytes(old)
    with session(binary, env) as call:
        def chunk(offset):
            return call("read", id=f"alpha/{cid}/logs", offset=offset, limit=65536)["result"]
        first = chunk(0)
        assert not first["eof"]
        (root / "log").write_bytes(b"new\n")
        second = chunk(65536)
        assert second["eof"]
        assert base64.b64decode(first["data"]) + base64.b64decode(second["data"]) == old + b"stderr tail\n"
    (root / "log").write_bytes(b"z" * (1024 * 1024 + 30) + b"end\n")
    with session(binary, env) as call:
        buf = bytearray()
        while True:
            part = call("read", id=f"alpha/{cid}/logs", offset=len(buf), limit=65536)["result"]
            buf.extend(base64.b64decode(part["data"]))
            if part["eof"]:
                break
        assert len(buf) == 1024 * 1024 and buf.endswith(b"end\nstderr tail\n")
    (root / "gone").touch()
    with session(binary, env) as call:
        reply = call("read", id=f"alpha/{cid}/status", offset=0, limit=65536)
        assert "no longer exists" in reply["error"]["message"]
    (root / "gone").unlink()


def choose(term, name="Docker", plugin_id=None):
    term.send(F11)
    screen = term.wait_for(name + " · panel.list")
    # User providers and packaged providers precede the built-in worker.
    rows = [row for row in screen.splitlines() if " · panel.list" in row or " · preview.render" in row]
    index = next(i for i, row in enumerate(rows) if name + " ·" in row)
    term.send(HOME + DOWN * index)
    term.wait_for(plugin_id or "org.farma." + name.lower())


def terminal(binary, env, root):
    (root / "original.txt").touch()
    (root / "log").write_text("known log\n")
    with launch(binary, root, root, env=env) as term:
        term.wait_for("original.txt")
        choose(term)
        assert not (root / "calls").exists()
        term.send(ENTER)
        term.wait_for("offline/")
        for index, context in enumerate(("alpha", "beta")):
            term.send(HOME + DOWN * index + ENTER)
            term.wait_for("web/")
            term.send(ENTER)
            term.wait_for("Recent logs")
            term.send(F3)
            term.wait_for("Image: " + context + "-image")
            term.wait_for("8080/tcp")
            term.send(F3 + DOWN + F3)
            term.wait_for("known log")
            term.wait_for("stderr tail")
            term.send(F3 + PARENT)
            term.wait_for("web/", absent="Recent logs")
            term.send(PARENT)
            term.wait_for("offline/")
        term.send(HOME + DOWN * 2 + ENTER)
        term.wait_for("daemon unavailable")
        term.send(DOWN + ENTER)
        started = root / "started"
        deadline = time.monotonic() + 5
        while not started.exists() and time.monotonic() < deadline:
            time.sleep(0.02)
        assert started.exists()
        term.send(ESC)
        term.wait_for("Open cancelled.")
        # The lock is released by the CLI's exit even on a container with unreaped zombies.
        with (root / "slow.lock").open() as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        term.send(ESC)
        term.wait_for("original.txt", absent="offline/")
        term.send(QUIT)


def main(binary):
    binary = Path(binary).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-docker-") as tmp:
        root = Path(tmp)
        helper = root / "docker"
        helper.write_text("#!" + sys.executable + "\n" + FIXTURE)
        helper.chmod(0o755)
        env = {"QA_DOCKER": tmp, "PATH": tmp, "LC_ALL": "C", "FARMA_HOME": str(root / "profile")}
        terminal(binary, env, root)
        protocol(binary, env, root)
        helper.unlink()
        with patch.object(pty_smoke, "COLS", 58):
            with launch(binary, root, root, env={**env, "LC_ALL": "ja_JP.UTF-8"}) as term:
                term.wait_for("設定")
                choose(term)
                term.send(ENTER)
                term.wait_for("Docker CLI をインストール")
                term.send(ESC)
                term.wait_for("設定", absent="Ctrl+PageUp")
                term.send(QUIT)
    print("Default F11 Docker explorer, context identity, paging, bounded log snapshots, cancellation and Japanese diagnostics passed.")


def live(binary, context, container):
    """Read an operator-created container whose logs contain farma-docker-live."""
    binary = Path(binary).resolve(strict=True)
    def names(args, field):
        data = subprocess.check_output(["docker", *args, "--format", "{{json ." + field + "}}"], text=True)
        return [json.loads(line) for line in data.splitlines()]
    contexts = names(["context", "ls"], "Name")
    containers = names(["--context", context, "container", "ls", "--all", "--no-trunc"], "Names")
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        with launch(binary, root, root) as term:
            term.wait_panels()
            choose(term)
            term.send(ENTER)
            term.wait_for(context + "/")
            term.send(HOME + DOWN * contexts.index(context) + ENTER)
            term.wait_for(container + "/")
            term.send(HOME + DOWN * containers.index(container) + ENTER)
            term.wait_for("Container status")
            term.send(F3)
            term.wait_for("Container: " + container)
            term.send(F3)
            term.wait_for("Recent logs", absent="Text viewer")
            term.send(DOWN + F3)
            term.wait_for("farma-docker-live")
            term.send(F3)
            term.wait_for("Recent logs", absent="Text viewer")
            term.send(ESC)
            term.wait_panels(absent="Recent logs")
            term.send(QUIT)
    print("F11 and F3 read live Docker container status and logs.")


if __name__ == "__main__":
    if len(sys.argv) == 5 and sys.argv[2] == "--live":
        live(sys.argv[1], *sys.argv[3:])
    else:
        main(sys.argv[1])

"""Check F11 and live process identity using only a disposable child."""
import base64
from contextlib import contextmanager
import os
from pathlib import Path
import pwd
import re
import subprocess
import sys
import tempfile
from unittest.mock import patch

import pty_smoke
from pty_docker import choose, session, ENTER, ESC, F3, QUIT
from pty_smoke import DOWN, F5, HOME, launch

FLAG = "--processes-provider"
SECRET = "farma-test-private-argument"
CHILD = """
import time
while time.process_time() < .15:
    pass
print(time.process_time(), flush=True)
time.sleep(90)
"""


@contextmanager
def fixture():
    with subprocess.Popen(
        [sys.executable, "-c", CHILD, SECRET],
        env={**os.environ, "FARMA_PRIVATE": SECRET},
        stdout=subprocess.PIPE, text=True,
    ) as child:
        try:
            yield child, float(child.stdout.readline())
        finally:
            if child.poll() is None:
                child.terminate()
            child.wait(timeout=5)


def protocol(binary, folder):
    env = {"FARMA_HOME": str(folder), "LC_ALL": "C", "PATH": str(folder)}
    with fixture() as (child, cpu), session(binary, env, FLAG) as call:
        def page(offset):
            return call("list", dir="", offset=offset, limit=2)["result"]

        rows = page(0)
        with fixture() as (later, _):
            entries = rows["entries"]
            while rows["more"]:
                rows = page(len(entries))
                entries.extend(rows["entries"])
            assert len({e["id"] for e in entries}) == len(entries)
            assert all(not e["id"].startswith(f"{later.pid}:") for e in entries)
        row = next(e for e in entries if e["id"].startswith(f"{child.pid}:"))
        assert not row["directory"] and SECRET not in row["name"]
        key = row["id"]

        # Like the host, read in a new provider process. Use our own live PID
        # with a different start timestamp to simulate a recycled process ID.
        with session(binary, env, FLAG) as reader:
            def read(identity):
                return reader("read", id=identity, offset=0, limit=65536)

            report = base64.b64decode(read(key)["result"]["data"]).decode()
            assert SECRET not in report
            assert f"PID: {child.pid}\n" in report and f"Parent PID: {os.getpid()}\n" in report
            assert f"Owner: {pwd.getpwuid(os.geteuid()).pw_name} ({os.geteuid()})" in report
            assert re.search(r"Executable: .+", report)
            assert re.search(r"Elapsed: \d+:\d\d:\d\d", report)
            assert re.search(r"Resident memory: [1-9]\d* KiB", report)
            assert re.search(r"Threads: [1-9]\d*", report)
            match = re.search(r"CPU time: (\d+):(\d+):(\d+\.\d+)", report)
            hours, minutes, seconds = map(float, match.groups())
            measured = hours * 3600 + minutes * 60 + seconds
            assert cpu * .7 < measured < cpu * 2 + .02, (cpu, measured)
            stale = f"{child.pid}:{int(key.split(':')[1]) + 1}"
            assert "expired" in read(stale)["error"]["message"]
            child.terminate()
            child.wait(timeout=5)
            assert "expired" in read(key)["error"]["message"]


def terminal(binary, folder, japanese=False):
    locale = "ja_JP.UTF-8" if japanese else "C"
    name = "プロセス" if japanese else "Processes"
    with launch(binary, folder, folder, env={"LC_ALL": locale, "PATH": str(folder)}) as term:
        term.wait_for("設定" if japanese else "Options")
        choose(term, name, "org.farma.processes")
        with fixture() as (child, _):
            term.send(ENTER)
            prefix = f"║{child.pid} · "
            screen = term.wait_for(prefix)
            rows = [line for line in screen.splitlines() if re.match(r"^║\d+ · ", line)]
            index = next(i for i, row in enumerate(rows) if row.startswith(prefix))
            initial = rows[index][len(prefix)].lower()
            term.send(initial.encode())
            term.wait_for(f"{name} / {initial}")
            term.wait_for(prefix)
            term.send(b"\x7f")
            term.wait_for(prefix, absent=f"{name} / {initial}")
            term.send(HOME + DOWN * index + F3)
            term.wait_for(f"PID: {child.pid}")
            term.wait_for("常駐メモリ" if japanese else "Resident memory")
            term.send(F3)
            term.wait_for(prefix)
        term.send(str(child.pid).encode())
        term.wait_for(f"{name} / {child.pid}")
        term.send(F3)
        term.wait_for("プロセス情報が古く" if japanese else "Process entry expired.")
        term.send(F5)
        term.wait_for(f"{name} / {child.pid}", absent=prefix)
        term.send(ESC)
        term.wait_for("F5", absent=f"{name} / {child.pid}")
        term.send(ESC)
        term.wait_for("設定" if japanese else "Options", absent=prefix)
        term.send(QUIT)


if __name__ == "__main__":
    executable = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp:
        protocol(executable, Path(tmp))
        terminal(executable, Path(tmp))
        with patch.object(pty_smoke, "COLS", 58):
            terminal(executable, Path(tmp), japanese=True)
    print("Process snapshots, CPU accounting, stale PID, live exit, F3 and narrow Japanese UI passed.")

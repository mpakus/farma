"""Exercise exported runs in the terminal and the framed read-only provider."""
import base64
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import zipfile
from unittest.mock import patch

import pty_smoke
from pty_docker import choose, session, ENTER, ESC, F3, QUIT
from pty_smoke import DOWN, HOME, PARENT, launch

PLUGIN = "org.farma.agent-runs"
EXAMPLE = Path(__file__).resolve().parents[1] / "docs/agent-runs/example"


def view(term, expected):
    term.send(F3)
    term.wait_for(expected)
    term.send(F3)
    term.wait_for("Proposed diff", absent=expected)


def terminal(binary, root, other):
    # Use a different working directory and a passive panel with no runs.
    with launch(binary, other, root, cwd=other, env={"PATH": str(other)}) as term:
        term.wait_panels()
        term.send(b"\t")
        choose(term, "AI agent runs", PLUGIN)
        term.send(ENTER)
        term.wait_for("02 · Fix the greeting/")
        term.wait_for("03 · Invalid or incomplete run.json.")
        term.send(ENTER)
        term.wait_for("Proposed diff")
        for text in ("Show the user's name", "Agent: I changed", "src/greeting.rs", "Hello, {name}"):
            view(term, text)
            term.send(DOWN)
        term.send(PARENT)
        term.wait_for("01 · Fix the greeting/")
        term.send(HOME + DOWN + ENTER)
        term.wait_for("Proposed diff")
        view(term, "second task")
        term.send(DOWN + F3)
        term.wait_for("Run artifact missing")
        # A multi-chunk read stays pending while the terminal decodes Esc.
        with (root / "02/missing.diff").open("wb") as patch_file:
            patch_file.truncate(32 * 1024 * 1024)
        term.send(F3 + ESC)
        term.wait_for("Open cancelled.")
        term.send(ESC)
        term.wait_panels(absent="Ctrl+PageUp")
        term.send(QUIT)

    with zipfile.ZipFile(other / "runs.zip", "w") as archive:
        archive.writestr("member.txt", "archive")
    with launch(binary, other, root) as term:
        term.wait_for("runs")
        term.send(HOME + DOWN + ENTER)
        term.wait_for("member")
        choose(term, "AI agent runs", PLUGIN)
        term.send(ENTER)
        term.wait_for("Open a local folder of exported runs first.")
        term.send(QUIT)

    with patch.object(pty_smoke, "COLS", 58), launch(
        binary, root, other, env={"LC_ALL": "ja_JP.UTF-8"}
    ) as term:
        term.wait_for("設定")
        choose(term, "AI エージェントの実行履歴", PLUGIN)
        term.send(ENTER)
        term.wait_for("01 · Fix the greeting/")
        term.send(ENTER)
        term.wait_for("変更案")
        term.send(ESC)
        term.wait_for("設定", absent="変更案")
        term.send(QUIT)


def protocol(binary, root, other):
    run = root / "01"
    outside = other / "private.txt"
    outside.write_text("private")
    (root / "outside").symlink_to(other)
    (run / "link").symlink_to(outside)
    (run / "nested").symlink_to(other)
    os.link(outside, run / "hardlink")
    os.mkfifo(run / "pipe")
    with (run / "oversize").open("wb") as f:
        f.truncate(64 * 1024 * 1024 + 1)
    with session(binary, {"LC_ALL": "C"}, "--agent-runs-provider", cwd=root) as call:
        def listing(folder):
            return call("list", dir=folder, offset=0, limit=128)

        def read(item, offset=0):
            return call("read", id=item, offset=offset, limit=65536)

        rows = listing("")["result"]["entries"]
        assert len(rows) == 3 and rows[0]["id"] != rows[1]["id"]
        assert "error" in listing(rows[2]["id"])
        folder = rows[0]["id"]
        artifacts = listing(folder)["result"]["entries"]
        assert [a["name"] for a in artifacts] == ["Task", "Transcript", "Changed files", "Proposed diff"]
        task = artifacts[0]["id"]
        manifest = run / "run.json"

        def set_task(path):
            manifest.write_text(json.dumps({"version": 1, "title": "task", "task": path}))

        for path in ("../02/task.md", str(outside), "link", "nested/private.txt",
                     "hardlink", "pipe", "oversize", ".", ""):
            set_task(path)
            reply = read(task)
            assert "error" in reply and "result" not in reply, (path, reply)
        (run / "logs").mkdir()
        log = run / "logs/記録.txt"
        log.write_bytes(b"x" * 65536 + b"end")
        set_task("logs/記録.txt")
        assert not read(task)["result"]["eof"]
        log.write_text("updated")
        assert base64.b64decode(read(task, 65536)["result"]["data"]) == b"end"
        assert base64.b64decode(read(task)["result"]["data"]) == b"updated"
        run.rename(root / "old")
        shutil.copytree(EXAMPLE, run)
        assert "error" in read(task)
        assert "error" in listing(folder)
        (run / "run.json").unlink()
        (run / "run.json").symlink_to(root / "02/run.json")
        assert "error" in listing(listing("")["result"]["entries"][0]["id"])


def main(binary):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / "exports"
        other = Path(tmp) / "other"
        other.mkdir()
        shutil.copytree(EXAMPLE, root / "01")
        second = root / "02"
        second.mkdir()
        (second / "task.md").write_text("second task")
        (second / "run.json").write_text(json.dumps({
            "version": 1, "title": "Fix the greeting", "task": "task.md", "diff": "missing.diff"
        }))
        (root / "03").mkdir()
        (root / "03/run.json").write_text('{"version":')
        terminal(binary, root, other)
        protocol(binary, root, other)
    print("Agent inbox navigation, duplicate titles, partial runs, confinement, snapshots and Japanese UI passed.")


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve(strict=True))

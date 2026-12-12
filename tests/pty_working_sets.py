"""Persistent temporary panels through F2, Alt+Shift+F2 and the bundled F11 command."""
import json
import os
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_docker import choose
from pty_search import ALT_F7, ENTER, ESC, F2, F3, F4, F5, F10, TAB
from pty_smoke import DOWN, HOME, launch
from pty_temp_panel import PANEL, TITLE, snapshot

DELETE = b"\x1b[3~"
SAVE = b"\x1b[1;4Q"
SET = "Working set · Reports"


def listing(t):
    choose(t, "Working sets", "org.farma.working-sets")
    t.send(ENTER)
    t.wait_for("Del Forget")


def reopen(t):
    listing(t)
    t.send(ENTER)
    return t.wait_for(SET)


def row(order, name):
    return HOME + DOWN * order.index(name)


def quit_panel(t):
    t.send(ESC)
    t.wait_panels(absent=SET)
    t.send(F10)


def save_and_restore(binary, left, right, profile):
    env = {"FARMA_HOME": str(profile)}
    store = profile / "working-sets.json"
    sub = left / "results"
    sub.mkdir()
    # APFS disallows invalid UTF-8. Use a literal escape on macOS and
    # the corresponding raw byte on the Linux filesystem.
    raw = r"raw-\xff.log" if sys.platform == "darwin" else os.fsdecode(b"raw-\xff.log")
    (sub / raw).write_text("raw payload")
    for name in ("moved", "replaced", "stable"):
        (sub / f"{name}.log").write_text(f"{name} payload")
    archive = left / "input.zip"
    with zipfile.ZipFile(archive, "w") as z:
        z.writestr("inner/雪.log", "zip payload")
    raw_label = r"results/raw-\\xff.log" if sys.platform == "darwin" else r"results/raw-\xff.log"
    labels = [raw_label, "results/moved.log", "results/replaced.log", "results/stable.log", "inner/雪.log"]
    with launch(binary, left, right, env=env) as t:
        t.wait_panels()
        screen = snapshot(t, "*.log", 5, archives=True)
        order = sorted(labels, key=screen.index)
        t.send(row(order, raw_label) + b" " + row(order, labels[-1]) + b" " + row(order, raw_label))
        t.wait_for("5 results · 2 marked")
        t.send(F2)
        t.wait_for("Save working set")
        t.send(b"discard" + ESC)
        t.wait_for(TITLE, absent="Save working set")
        assert not store.exists()
        t.send(SAVE)
        t.wait_for("Save working set")
        t.send(b"Reports" + ENTER)
        t.wait_for("Working set saved · Reports")
        quit_panel(t)

    assert store.stat().st_mode & 0o077 == 0
    before = store.read_bytes()
    with launch(binary, left, right, env=env) as t:
        t.wait_panels()
        reopen(t)
        screen = t.wait_for("5 results · 2 marked")
        assert sorted(labels, key=screen.index) == order
        t.send(F3)
        t.wait_for("raw payload")
        t.send(F3)
        t.wait_for(SET, absent="Text viewer")
        t.send(row(order, labels[-1]) + F3)
        t.wait_for("zip payload")
        t.send(F3)
        t.wait_for(SET, absent="Text viewer")
        t.send(row(order, labels[3]) + F5 + ENTER)
        t.wait_for("2 copied")
        assert {p.name: p.read_text() for p in right.iterdir()} == {raw: "raw payload", "雪.log": "zip payload"}
        t.send(F2)
        t.wait_for("Save working set")
        t.send(ENTER)
        t.wait_for("Replace working set")
        t.send(ENTER)  # cancel is the default
        t.wait_for(SET, absent="Replace working set")
        quit_panel(t)
    assert store.read_bytes() == before

    (sub / "moved.log").rename(sub / "elsewhere.log")
    (sub / "replaced.log").rename(sub / "old")
    (sub / "replaced.log").write_text("unrelated local file")
    with zipfile.ZipFile(archive, "w") as z:
        z.writestr("inner/雪.log", "unrelated member")
    with launch(binary, left, right, env=env) as t:
        t.wait_panels()
        t.send(TAB)
        reopen(t)
        screen = t.wait_for("5 results · 2 marked")
        assert "[Missing] results/moved.log" in screen
        assert "[Changed] results/replaced.log" in screen
        assert "[Changed]" in next(s for s in screen.splitlines() if "inner/雪.log" in s)
        t.send(row(order, labels[2]) + F4)
        t.wait_for("Unavailable result")
        t.send(row(order, labels[3]) + F3)
        t.wait_for("stable payload")
        t.send(F3)
        t.wait_for(SET, absent="Text viewer")
        t.send(F5)
        t.wait_for("Unavailable result")
        assert not (left / raw).exists()
        t.send(b"\x1b[15;2~" + ENTER)  # Shift+F5 ignores unavailable marks
        t.wait_for("1 copied")
        assert (left / "stable.log").read_text() == "stable payload"
        t.send(row(order, labels[-1]) + b" ")
        t.wait_for("5 results · 1 marked")
        t.send(F5)
        t.wait_for("Copy selection")
        t.send(ENTER)
        t.wait_for("1 copied", absent="Copy selection")
        assert (left / raw).read_text() == "raw payload"
        assert (sub / "replaced.log").read_text() == "unrelated local file"
        quit_panel(t)
    assert store.read_bytes() == before

    with launch(binary, left, right, env=env) as first, launch(binary, left, right, env=env) as second:
        first.wait_panels()
        second.wait_panels()
        listing(first)
        first.send(DELETE)
        first.wait_for("Forget working set")
        reopen(second)
        second.send(b" " + F2)
        second.wait_for("Save working set")
        second.send(ENTER)
        second.wait_for("Replace working set")
        second.send(DOWN + ENTER)
        second.wait_for("Working set saved · Reports")
        assert store.read_bytes() != before
        quit_panel(second)
        first.send(DOWN + ENTER)
        first.wait_for("Working set changed.")
        listing(first)
        first.send(DELETE)
        first.wait_for("Forget working set")
        first.send(DOWN + ENTER)
        first.wait_for("Working set forgotten · Reports")
        assert json.loads(store.read_text()) == {}
        assert archive.exists() and (sub / raw).read_text() == "raw payload"
        first.send(F10)


def japanese(binary, root):
    (root / "雪.txt").write_text("snow")
    with patch.object(pty_smoke, "COLS", 56), launch(binary, root, root, env={"LC_ALL": "ja_JP.UTF-8"}) as t:
        t.wait_for("設定")
        t.send(ALT_F7)
        t.wait_for("検索範囲")
        t.send(b"*.txt" + ENTER)
        t.wait_for("完了")
        t.send(PANEL)
        t.wait_for("一時パネル")
        t.send(F2)
        t.wait_for("作業セットを保存")
        t.send("冬".encode() + ENTER)
        t.wait_for("作業セット · 冬")
        t.send(ESC)
        t.wait_for("設定", absent="作業セット · 冬")
        choose(t, "作業セット", "org.farma.working-sets")
        t.send(ENTER)
        t.wait_for("Del 削除")
        t.send(ENTER)
        t.wait_for("作業セット · 冬")
        t.send(F10)


if __name__ == "__main__":
    exe = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        for d in ("left", "right", "profile", "ja"):
            (root / d).mkdir()
        save_and_restore(exe, root / "left", root / "right", root / "profile")
        japanese(exe, root / "ja")
    print("Working sets, raw paths, archive identities, marks, cancellation, concurrent saves and Japanese passed.")

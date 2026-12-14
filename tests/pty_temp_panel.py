"""Exercise search results and independently installed virtual panels in a real terminal."""
import argparse
import json
from pathlib import Path
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_advanced_search import criteria, results
from pty_search import ALT_F7, ENTER, ESC, F2, F3, F4, F5, F10, TAB
from pty_smoke import DOWN, END, HOME, INSERT, PARENT, launch

PANEL = b"\x1b[17~"  # F6 in search results
F11 = b"\x1b[23~"
TITLE = "Temporary panel"


def snapshot(term, mask, count, *, archives=False):
    criteria(term, mask, archives=archives)
    results(term, count)
    term.send(PANEL)
    return term.wait_for(TITLE)


def marked_copy(binary, left, right):
    (left / "input").mkdir()
    names = ("one.log", "two.log", "three.log")
    (left / "input" / names[0]).write_text(names[0])
    for name in names[1:]:
        with zipfile.ZipFile(left / (name + ".zip"), "w") as package:
            package.writestr("inner/" + name, name)
    (left / "input/unmarked.log").write_text("unmarked.log")
    original = "z-original.txt"
    (left / original).touch()
    (left / "y-marked.txt").write_text("original local panel mark")
    (right / "passive.txt").touch()
    with launch(binary, left, right) as term:
        term.wait_panels()
        term.send(END + b"\x1b[A" + INSERT)
        term.wait_selected(original)
        screen = snapshot(term, "*.log", 4, archives=True)
        labels = {"one.log": "input/one.log", "two.log": "inner/two.log",
                  "three.log": "inner/three.log", "unmarked.log": "input/unmarked.log"}
        order = sorted(labels, key=lambda n: screen.index(labels[n]))
        term.send(b"\x1b[19~")  # F8 must never target the file hidden underneath the panel.
        term.wait_for("unavailable in the temporary panel")
        assert (left / original).exists()
        term.send(HOME + b"\x1b[1;2F")
        term.wait_for("4 marked")
        term.send(HOME + b"\x1b[1;2F")
        term.wait_for("0 marked")
        for name in names:
            term.send(HOME + DOWN * order.index(name) + INSERT)
        term.send(HOME + DOWN * order.index("unmarked.log") + TAB + TAB + F5)
        term.wait_for("Copy selection")
        term.send(ESC)
        term.wait_for(TITLE, absent="Copy selection")
        assert {p.name for p in right.iterdir()} == {"passive.txt"}
        term.send(F5 + ENTER)
        term.wait_for("3 copied")
        assert {p.name: p.read_text() for p in right.glob("*.log")} == {
            name: name for name in names}
        for name in names:
            (right / name).unlink()
        term.send(F5)
        term.wait_for("Copy selection")
        changed = left / "replaced.zip"
        with zipfile.ZipFile(changed, "w") as package:
            package.writestr("inner/two.log", "replacement to reject")
        changed.replace(left / "two.log.zip")
        term.send(ENTER)
        term.wait_screen("changed archive rejects full batch before copy",
                         lambda s: "0 copied" in s and "archive changed" in s.lower())
        assert {p.name for p in right.iterdir()} == {"passive.txt"}
        term.send(ESC)
        term.wait_selected(original)
        term.send(F5 + ENTER)
        term.wait_for("1 copied")
        assert (right / "y-marked.txt").read_text() == "original local panel mark"
        assert not (right / original).exists()
        term.send(F10)


def origin_identity(binary, left, right):
    labels = {"one/same.txt": "first local payload", "two/same.txt": "second local payload",
              "inner/same.txt": "archived payload"}
    for location, value in list(labels.items())[:2]:
        path = left / location
        path.parent.mkdir()
        path.write_text(value)
    archive = left / "bundle.zip"
    with zipfile.ZipFile(archive, "w") as package:
        package.writestr("inner/same.txt", labels["inner/same.txt"])
    with launch(binary, left, right) as term:
        term.wait_panels()
        screen = snapshot(term, "same.txt", 3, archives=True)
        order = sorted(labels, key=screen.index)
        for label in ("one/same.txt", "inner/same.txt"):
            term.send(HOME + DOWN * order.index(label) + INSERT)
        term.send(F5)
        term.wait_for("Copy selection")
        term.send(ENTER)
        term.wait_for("same destination name")
        assert not (right / "same.txt").exists()
        for i, label in enumerate(order):
            term.send(HOME + DOWN * i + F3)
            term.wait_for(labels[label])
            term.send(F3)
            term.wait_for(TITLE, absent="Text viewer")
        term.send(HOME + DOWN * order.index("two/same.txt") + F4)
        term.wait_for("second local payload")
        term.send(HOME + b"edited " + F2)
        term.wait_for("Saved")
        term.send(ESC)
        term.wait_for(TITLE, absent="Editor")
        term.send(F3)
        term.wait_for("edited second local payload")
        term.send(F3)
        term.wait_for(TITLE, absent="Text viewer")
        term.send(HOME + DOWN * order.index("inner/same.txt") + ENTER)
        term.wait_selected("same.txt")
        term.send(F3)
        term.wait_for("archived payload")
        term.send(F3 + F10)

    with launch(binary, left, right) as term:
        term.wait_panels()
        screen = snapshot(term, "same.txt", 3, archives=True)
        order = sorted(labels, key=screen.index)
        stale = left / "one/same.txt"
        term.send(HOME + DOWN * order.index("one/same.txt") + F4)
        term.wait_for(labels["one/same.txt"])
        stale.rename(left / "one/old.txt")
        stale.write_text("replacement must stay untouched")
        # A manual reload can read the new occupant but is not a save by this editor.
        from pty_encoding import SHIFT_F8, choose
        term.send(SHIFT_F8)
        choose(term, 0)
        term.wait_for("replacement must stay untouched", absent="UTF-16BE + BOM")
        term.send(ESC)
        term.wait_for(TITLE, absent="Editor")
        term.send(HOME + DOWN * order.index("one/same.txt") + F4)
        term.wait_for("Search result changed")
        assert stale.read_text() == "replacement must stay untouched"
        replacement = left / "new.zip"
        with zipfile.ZipFile(replacement, "w") as package:
            package.writestr("inner/same.txt", "unrelated replacement")
        replacement.replace(archive)
        term.send(HOME + DOWN * order.index("inner/same.txt") + F3)
        term.wait_screen("replaced archive rejected in panel", lambda s: TITLE in s
                         and "archive changed" in s.lower())
        term.send(ESC)
        term.wait_panels(absent=TITLE)
        term.send(F10)


def transfer_and_restore(binary, left, right):
    (left / "nested").mkdir()
    for name in ("a.txt", "b.txt", "c.txt"):
        (left / "nested" / name).write_text(name + " contents")
    with launch(binary, left, right) as term:
        term.wait_panels()
        criteria(term, "*.txt")
        screen = results(term, 3, "a.txt", "b.txt", "c.txt")
        order = sorted(("a.txt", "b.txt", "c.txt"), key=screen.index)
        term.send(HOME + INSERT + INSERT)
        term.wait_for("2 marked")
        term.send(PANEL)
        term.wait_for("3 results · 2 marked")
        term.send(F3)
        term.wait_for(order[2] + " contents")
        term.send(F3)
        term.wait_for(TITLE, absent="Text viewer")
        term.send(F5 + ENTER)
        term.wait_for("2 copied")
        assert {p.name for p in right.iterdir()} == set(order[:2])
        term.send(ESC)
        term.wait_panels(absent=TITLE)
        snapshot(term, "*.missing", 0)
        term.wait_for("0 results · 0 marked")
        term.send(F3 + F5 + ESC)
        term.wait_panels(absent=TITLE)
        term.send(F10)


def japanese(binary, left, right):
    (left / "雪.txt").touch()
    with patch.object(pty_smoke, "COLS", 48), patch.object(pty_smoke, "ROWS", 16):
        with launch(binary, left, right, env={"LC_ALL": "ja_JP.UTF-8", "PATH": "/nonexistent"}) as term:
            term.wait_for("設定")
            term.send(ALT_F7)
            term.wait_for("検索範囲")
            term.send("雪.txt".encode() + ENTER)
            term.wait_screen("completed Japanese search", lambda s: "雪.txt" in s and "完了" in s)
            term.send(PANEL)
            term.wait_for("一時パネル")
            term.wait_for("雪.txt")
            term.send(ESC)
            term.wait_for("設定", absent="一時パネル")
            term.send(F10)


# This fixture has no host files for its virtual entries. The opaque IDs deliberately differ
# from their labels, including for the folder. Inspection in F11 must not start the executable.
VIRTUAL_PROVIDER = '''#!/usr/bin/env python3
import base64, json, struct, sys
from pathlib import Path

def recv():
    header = sys.stdin.buffer.read(4)
    if not header:
        return None
    size, = struct.unpack(">I", header)
    return json.loads(sys.stdin.buffer.read(size))

def send(value):
    data = json.dumps(value).encode()
    sys.stdout.buffer.write(struct.pack(">I", len(data)) + data)
    sys.stdout.buffer.flush()

assert recv()["method"] == "hello"
send({"major": 1})
while (r := recv()) is not None:
    m, p = r["method"], r["params"]
    with Path(__file__).with_name("calls").open("a") as log:
        print(json.dumps([m, p]), file=log)
    if m == "panel.list":
        assert p["offset"] == 0 and p["limit"] > 0
        by_dir = {"": [("directory-id", "bookcase", True)],
                  "directory-id": [("object:37", "story.txt", False)]}
        result = {"entries": [{"id": i, "name": n, "directory": d}
                              for i, n, d in by_dir[p["dir"]]], "more": False}
    elif m == "panel.read":
        assert p["id"] == "object:37"
        data = b"read from independent provider" + bytes([10]) + b"x" * 70000
        chunk = data[p["offset"]:p["offset"] + p["limit"]]
        result = {"data": base64.b64encode(chunk).decode(), "eof": p["offset"] + len(chunk) >= len(data)}
    else:
        raise AssertionError(m)
    send({"id": r["id"], "result": result})
'''


def independent_provider(binary, left, right):
    profile = left.parent / "profile"
    plugin = profile / "plugins" / "fixture"
    plugin.mkdir(parents=True)
    (plugin / "plugin.toml").write_text(
        'id = "qa.bookcase"\nname = "Independent library"\nexecutable = "fixture.py"\n'
        'protocol_major = 1\nroles = ["panel.list", "panel.read", "panel.write"]\n')
    executable = plugin / "fixture.py"
    executable.write_text(VIRTUAL_PROVIDER)
    executable.chmod(0o755)
    (left / "original.txt").touch()
    with launch(binary, left, right, env={"FARMA_HOME": str(profile)}) as term:
        term.wait_for("original.txt")
        term.send(F11)
        term.wait_for("qa.bookcase")
        term.wait_for("panel.write")
        assert not (plugin / "calls").exists()
        term.send(ENTER)
        term.wait_for("bookcase", absent="qa.bookcase")
        term.send(END + ENTER)
        term.wait_for("story.txt")
        term.send(PARENT)
        term.wait_for("bookcase", absent="story.txt")
        term.send(END + ENTER)
        term.wait_for("story.txt")
        term.send(b"\x7f" + END + F3)
        term.wait_for("read from independent provider")
        term.send(F3)
        term.wait_for("story.txt", absent="Text viewer")
        term.send(ESC)
        # Esc closes the virtual panel even inside a provider directory.
        term.wait_for("original.txt", absent="story.txt")
        term.send(F10)
    calls = [json.loads(line) for line in (plugin / "calls").read_text().splitlines()]
    offsets = [p["offset"] for m, p in calls if m == "panel.read" and p["id"] == "object:37"]
    assert offsets[0] == 0 and offsets[-1] > 0, offsets


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    binary = parser.parse_args().binary.resolve(strict=True)
    for check in (marked_copy, origin_identity, transfer_and_restore, japanese, independent_provider):
        with tempfile.TemporaryDirectory(prefix="farma-temp-panel-") as work:
            left, right = Path(work) / "left", Path(work) / "right"
            left.mkdir()
            right.mkdir()
            check(binary, left, right)
    print("Temporary search panels, marked copy, local/archive identity, restoration, Japanese controls and independent panel provider passed.")

"""Exercise persistent Far-style folder history and shortcuts using real terminal input."""
import argparse
import os
import sys
from pathlib import Path
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_smoke import DOWN, PARENT, HOME, INSERT, launch

ENTER, ESC, F10, F4 = b"\r", b"\x1b", b"\x1b[21~", b"\x1bOS"
HISTORY, SLOTS = b"\x1b[24;3~", b"\x1b[98;7u"
DELETE, REMOVE = b"\x1b[3~", b"\x1b[3;2~"


def digit(n, modifiers):
    return f"\x1b[{ord(str(n))};{modifiers}u".encode()


def open_name(term, name):
    term.send(b"\x06" + name.encode() + ENTER)


def history_entries(screen):
    rows = screen.splitlines()
    title = next((i for i, row in enumerate(rows) if "Folder history" in row), None)
    if title is None:
        return []
    footer = next((i for i, row in enumerate(rows[title + 1:], title + 1) if "Shift+Del" in row), None)
    return [] if footer is None else rows[title + 1:footer]


def history_row(term, suffix):
    screen = term.wait_screen(f"history entry {suffix}",
                              lambda s: any(suffix in row for row in history_entries(s)))
    idx = next(i for i, row in enumerate(history_entries(screen)) if suffix in row)
    term.send(HOME + DOWN * idx)


def check(binary, tmp):
    left, right, other, profile = [tmp / s for s in ("local", "passive", "other", "profile")]
    folder = left / "remember-me"
    for path in (folder, right, other, profile):
        path.mkdir(parents=True)
    (folder / "local-marker").touch()
    (other / "other-marker").touch()
    with zipfile.ZipFile(left / "packed.zip", "w") as z:
        z.writestr("nested/member-marker", "text")
    env = {"FARMA_HOME": str(profile)}
    with launch(binary, left, right, env=env) as term:
        term.wait_for("packed.zip")
        open_name(term, "remember")
        term.wait_for("local-marker")
        term.send(digit(3, 6))
        term.wait_for("Saved folder shortcut 3")
        term.send(PARENT)
        term.wait_for("packed.zip", absent="local-marker")
        open_name(term, "packed")
        term.wait_for("nested", absent="remember-me")
        open_name(term, "nest")
        term.wait_for("member-marker")
        term.send(SLOTS)
        term.wait_for("Folder shortcuts")
        term.send(b"7" + INSERT)
        term.wait_for("packed.zip!/nested")
        term.send(ESC)
        term.wait_panels(absent="Folder shortcuts")
        term.send(F10)

    with launch(binary, other, right, env=env) as term:
        term.wait_for("other-marker")
        term.send(HISTORY)
        history_row(term, "packed.zip!/nested")
        term.send(ESC)
        term.wait_for("other-marker", absent="Folder history")
        term.send(HISTORY)
        history_row(term, "/remember-me")
        term.send(b"\x1b[13;6u")
        term.wait_screen("history opened passive panel", lambda s: "other-marker" in s and "local-marker" in s)
        term.send(digit(7, 5))
        term.wait_for("member-marker", absent="other-marker")
        term.send(digit(3, 5))
        term.wait_for("local-marker", absent="member-marker")
        term.send(SLOTS)
        term.wait_for("Folder shortcuts")
        term.send(b"1" + F4)
        term.wait_for("Edit folder shortcut")
        term.send(str(other).encode() + ENTER)
        term.wait_for("Folder shortcuts", absent="Edit folder shortcut")
        term.send(ENTER)
        term.wait_for("other-marker", absent="Folder shortcuts")
        term.send(SLOTS)
        term.wait_for("Folder shortcuts")
        term.send(b"1" + DELETE + ESC)
        term.wait_panels(absent="Folder shortcuts")
        term.send(digit(1, 5))
        term.wait_for("Folder shortcut 1 is empty")
        term.send(F10)

    folder.rename(left / "moved")
    with launch(binary, other, right, env=env) as term:
        term.wait_for("other-marker")
        term.send(digit(3, 5))
        term.wait_screen("stale shortcut keeps current panel", lambda s: "other-marker" in s and "No such file" in s)
        term.send(HISTORY)
        history_row(term, "/remember-me")
        term.send(REMOVE)
        term.wait_screen("stale history row removed", lambda s: history_entries(s) and
                         all("/remember-me" not in row for row in history_entries(s)))
        term.send(ESC)
        term.wait_panels(absent="Folder history")
        term.send(F10)

    # Two open instances share the profile. Each mutation must retain the other session's slot.
    with launch(binary, left, right, env=env) as first, launch(binary, other, right, env=env) as second:
        first.wait_for("packed.zip")
        second.wait_for("other-marker")
        first.send(digit(4, 6))
        first.wait_for("Saved folder shortcut 4")
        second.send(digit(5, 6))
        second.wait_for("Saved folder shortcut 5")
        second.send(digit(4, 5))
        second.wait_for("packed.zip")
        first.send(digit(5, 5))
        first.wait_for("other-marker")
        first.send(F10)
        second.send(F10)

    # Native Unix filenames round-trip, and shell cd enters the same history as panel navigation.
    # APFS requires valid UTF-8; Linux also exercises an undecodable byte.
    suffix = "東京".encode() if sys.platform == "darwin" else b"\xff"
    raw_dir = os.fsencode(left) + b"/raw-" + suffix
    os.mkdir(raw_dir)
    with open(raw_dir + b"/raw-marker", "wb"):
        pass
    with launch(binary, left, right, env=env) as term:
        term.wait_for("packed.zip")
        open_name(term, "raw")
        term.wait_for("raw-marker")
        term.send(digit(0, 6))
        term.wait_for("Saved folder shortcut 0")
        term.send(b"cd .." + ENTER)
        term.wait_screen("cd reached parent", lambda s: "/local>" in s.splitlines()[-2])
        term.send(b"\x0f")
        term.wait_for("packed.zip", absent="raw-marker")
        term.send(F10)
    with launch(binary, other, right, env=env) as term:
        term.wait_for("other-marker")
        term.send(digit(0, 5))
        term.wait_for("raw-marker")
        term.send(HISTORY)
        history_row(term, "/other")
        term.send(b"\x1b[13;5u")
        term.wait_screen("path inserted in prompt", lambda screen:
                         str(other) in screen.splitlines()[-2] and "raw-marker" in screen)
        term.send(b"\x03")
        term.wait_panels(absent="Folder history")
        term.send(F10)

    narrow = tmp / "japanese-profile"
    narrow.mkdir()
    (narrow / "config.toml").write_text("remember_folders = false\n")
    with patch.object(pty_smoke, "COLS", 48), launch(binary, left, right,
            env={"FARMA_HOME": str(narrow), "LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("設定")
        term.send(HISTORY)
        term.wait_for("フォルダー履歴")
        term.send(ESC)
        term.wait_for("設定", absent="フォルダー履歴")
        term.send(SLOTS)
        term.wait_for("フォルダーショートカット")
        term.send(ESC)
        term.wait_for("設定", absent="フォルダーショートカット")
        term.send(F10)
    assert not (narrow / "folders.json").exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        check(args.binary.resolve(), Path(tmp))
    print("Persistent local/archive history, shortcuts, passive panel, stale paths, concurrent sessions and Japanese controls passed.")

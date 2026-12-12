"""Verify switching live buffers and restoring both histories across real sessions."""
import argparse
import json
from pathlib import Path
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_editor import ENTER, ESC, F2, F4, F10
from pty_smoke import DOWN, HOME, launch

F3, F12 = b"\x1bOR", b"\x1b[24~"
ALT_F8, ALT_F11 = b"\x1b[19;3~", b"\x1b[23;3~"
SHIFT_RIGHT = b"\x1b[1;2C"


def panels(term):
    term.send(F12)
    term.wait_for("Open screens")
    term.send(HOME + ENTER)
    term.wait_panels(absent="Open screens")


def choose(term, key, title, needle):
    term.send(key)
    screen = term.wait_screen(title, lambda s: title in s and needle in s.split(title, 1)[1])
    lines = screen.splitlines()
    start = next(i for i, line in enumerate(lines) if title in line) + 1
    offset = next(i for i, line in enumerate(lines[start:]) if needle in line)
    term.send(HOME + DOWN * offset + ENTER)


def exercise(binary, root):
    left, right, profile = [root / n for n in ("left", "right", "profile")]
    for folder in (left, right, profile):
        folder.mkdir()
    a = left / "a.txt"
    a.write_text("abcd\n")
    (left / "b.log").write_text("".join(f"row {i:03}\n" for i in range(200)))
    with zipfile.ZipFile(left / "c.zip", "w") as z:
        z.writestr("inside.txt", "archive member body\n")
    env = {"FARMA_HOME": str(profile), "FARMA_LSP": ""}
    with launch(binary, left, right, env=env) as term:
        term.wait_for("a.txt")
        term.send(HOME + DOWN + F4)
        term.wait_for("abcd")
        panels(term)
        fresh = left / "incoming"
        fresh.write_text("external change")
        fresh.replace(a)
        term.send(HOME + DOWN + F4)
        term.wait_for("external change", absent="abcd")
        panels(term)
        a.write_text("abcd\n")
        term.send(HOME + DOWN + F4)
        term.wait_for("abcd", absent="external change")
        term.send(b"X" + SHIFT_RIGHT * 2)
        term.wait_for("Xabcd")
        panels(term)
        assert a.read_text() == "abcd\n"
        term.send(HOME + DOWN * 2 + F3)
        term.wait_for("row 000")
        term.send(b"\x1b[F")  # End of a long viewer source
        term.wait_for("row 199")
        panels(term)
        # F4 on this same path resumes the existing dirty buffer.
        term.send(HOME + DOWN + F4)
        term.wait_for("Xabcd")
        term.send(b"Z" + F2)
        term.wait_for("Saved")
        assert a.read_text() == "XZcd\n"
        term.send(b"\x1a")  # undo after a switch
        term.wait_for("Xabcd")
        panels(term)
        choose(term, F12, "Open screens", "b.log")
        term.wait_for("3Close viewer", absent="Open screens")
        term.wait_for("row 199")
        term.send(F3)
        term.wait_panels(absent="Text viewer")
        term.send(HOME + DOWN * 3 + ENTER)
        term.wait_for("inside.txt")
        term.send(HOME + DOWN + F3)
        term.wait_for("3Close viewer")
        term.wait_for("archive member body")
        term.send(F3)
        term.wait_panels(absent="Text viewer")
        # Panels cannot silently quit with an unsaved parked editor.
        term.send(F10)
        term.wait_for("Unsaved changes")
        term.send(ESC)
        term.wait_for("Xabcd", absent="Unsaved changes")
        term.send(F2 + ESC)
        term.wait_panels()
        term.send(b"printf recorded >> ran && echo complete" + ENTER)
        term.wait_screen("command completed", lambda s: "complete" in s.splitlines())
        term.send(F10)
    assert a.read_text() == "Xabcd\n"
    assert (left / "ran").read_bytes() == b"recorded"

    with launch(binary, left, right, env=env) as term:
        term.wait_for("a.txt")
        term.send(ALT_F8)
        term.wait_for("Command history")
        term.wait_for("printf recorded >> ran")
        term.send(ENTER)
        term.wait_for(">printf recorded >> ran", absent="Command history")
        assert (left / "ran").read_bytes() == b"recorded"
        term.send(ESC)
        term.wait_for("a.txt", absent=">printf recorded")
        choose(term, ALT_F11, "Document history", "inside.txt")
        term.wait_for("3Close viewer")
        term.wait_for("archive member body")
        term.send(F3)
        term.wait_panels(absent="Text viewer")
        choose(term, ALT_F11, "Document history", "a.txt")
        term.wait_for("Xabcd", absent="Document history")
        term.send(F10)
        term.wait_panels(absent="Editor")
        term.send(F10)
    assert (profile / "histories.json").stat().st_mode & 0o077 == 0
    # Both writers start with one shared profile and update it independently.
    with launch(binary, left, right, env=env) as one, launch(binary, left, right, env=env) as two:
        for t in (one, two):
            t.wait_for("a.txt")
        one.send(b"echo session-one" + ENTER)
        two.send(b"echo session-two" + ENTER)
        for t, marker in [(one, "session-one"), (two, "session-two")]:
            t.wait_screen(marker, lambda s: marker in s.splitlines())
        for t in (one, two):
            t.send(ALT_F8)
            t.wait_for("Command history")
            t.wait_for("echo session-one")
            t.wait_for("echo session-two")
            t.send(ESC)
            t.wait_panels(absent="Command history")
            t.send(F10)

    (profile / "config.toml").write_text("remember_commands = false\nremember_documents = false\n")
    before = json.loads((profile / "histories.json").read_text())
    with launch(binary, left, right, env=env) as t:
        t.wait_for("a.txt")
        t.send(HOME + DOWN + F3)
        t.wait_for("3Close viewer")
        t.wait_for("Xabcd")
        t.send(F3)
        t.wait_panels(absent="Text viewer")
        t.send(b"echo session-only" + ENTER)
        t.wait_screen("session-only", lambda s: "session-only" in s.splitlines())
        t.send(F10)
    assert before == json.loads((profile / "histories.json").read_text())
    with patch.object(pty_smoke, "COLS", 60), launch(binary, left, right, env={**env, "LC_ALL": "ja_JP.UTF-8"}) as t:
        t.wait_for("a.txt")
        t.send(F12)
        t.wait_for("開いている画面")
        t.send(ESC)
        t.wait_for("a.txt", absent="開いている画面")
        t.send(ALT_F11)
        t.wait_for("ドキュメント履歴")
        t.wait_for("inside.txt")
        t.send(ESC)
        t.wait_for("a.txt", absent="ドキュメント履歴")
        t.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    with tempfile.TemporaryDirectory(prefix="farma-docs-") as tmp:
        exercise(parser.parse_args().binary.resolve(strict=True), Path(tmp))
    print("F12 buffers, selection, undo, viewer position, quit protection and persistent command/document histories passed.")

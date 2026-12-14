"""Exercise standalone launches and clipboard commands without touching a desktop clipboard."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_smoke import launch, HOME, DOWN, INSERT
from pty_advanced_documents import F2, F3, F4, F6, F7, F10, SHIFT_F4, ESC, ENTER, CTRL_G, CTRL_Z

COPY, PATHS, PASTE = b"\x1b[2;5~", b"\x1b[2;4~", b"\x1b[2;2~"
NEXT, PREV = b"\x1b[18;2~", b"\x1b[18;3~"


def desktop(root):
    tools = root / "tools"
    tools.mkdir()
    for name in ("pbcopy", "pbpaste", "xclip", "wl-copy", "wl-paste"):
        tool = tools / name
        tool.write_text("""#!/bin/sh
case "$0 $*" in
  *paste*|*-out*) /bin/cat "$TEST_CLIP" ;;
  *) /bin/cat > "$TEST_CLIP" ;;
esac
""")
        tool.chmod(0o755)
    clip = root / "clipboard"
    return clip, {"PATH": str(tools), "TEST_CLIP": str(clip), "FARMA_LSP": "", "FARMA_HIGHLIGHTER": ""}


def viewer(binary, root, clip, env):
    path = root / "file with spaces.txt"
    raw = b"\xff\xfe" + "雪\r\n猫42\r猫999\n".encode("utf-16le")
    path.write_bytes(raw)
    with launch(binary, "-v", path, env=env) as term:
        term.wait_for("Text viewer")
        term.send(SHIFT_F4)
        term.wait_for("Dump viewer")
        term.send(F7 + F6)
        term.wait_for("regular expression")
        term.send("^猫[0-9]+$".encode() + ENTER)
        term.wait_for("Match at byte 8 ")
        term.send(NEXT)
        term.wait_for("Match at byte 16 ")
        term.send(COPY)
        term.wait_for("Copied to clipboard")
        assert clip.read_text() == "猫999"
        term.send(PREV)
        term.wait_for("Match at byte 8 ")
        term.send(F4)
        term.wait_for("Hex viewer")
        term.send(F4)
        term.wait_for("Dump viewer")
        term.send(F6)
        term.wait_for("Editor")
        term.send(b"!" + F2)
        term.wait_for("Saved")
        term.send(ESC)
        term.wait_for("Dump viewer")
        term.send(ESC)
    assert path.read_bytes() == raw[:8] + b"!\0" + raw[8:]


def editor(binary, root, clip, env):
    path = root / "draft"
    with launch(binary, "-e", path, env=env) as term:
        term.wait_for("Editor")
        assert not path.exists()
        term.send("one\r雪cat".encode() + F2)
        term.wait_for("Saved")
        term.send(ESC)
    with launch(binary, "-e2:2", path, env=env) as term:
        term.wait_for("雪cat")
        term.send(b"\x1bb3\r")
        term.wait_for("Bookmark 3 set on line 2")
        term.send(CTRL_G + b"1\rZ" + b"\x1bj3\r!")
        term.wait_for("雪!cat")
        term.send(CTRL_Z + CTRL_Z + b"\x1bj3\r" + b"\x1b[1;2C" * 3 + COPY)
        term.wait_for("Copied to clipboard")
        assert clip.read_text() == "cat"
        term.send(b"\x18")
        term.wait_for("雪", absent="cat")
        clip.write_text("犬🐶")
        term.send(PASTE)
        term.wait_for("雪犬")
        # Exercise short-lived helpers repeatedly. SIGCHLD may race the last read.
        for _ in range(8):
            term.send(CTRL_Z)
            term.wait_for("Undone", absent="雪犬")
            term.send(PASTE)
            term.wait_for("雪犬")
        term.send(CTRL_Z + CTRL_Z + F2)
        term.wait_for("Saved")
        term.send(F10)
    assert path.read_text() == "one\n雪cat"
    missing = {**env, "PATH": str(root / "missing")}
    with launch(binary, "-e", path, env=missing) as term:
        term.wait_for("Editor")
        term.send(b"\x01\x18")
        term.wait_for("Clipboard unavailable")
        term.send(PASTE)
        term.wait_for("Clipboard empty or unavailable")
        term.send(F2)
        term.wait_for("Saved")
        term.send(ESC)
    assert path.read_text() == "one\n雪cat"
    with patch.object(pty_smoke, "COLS", 52), launch(binary, "-v", path, env={**env,"LC_ALL":"ja_JP.UTF-8"}) as term:
        term.wait_for("雪cat")
        term.send(SHIFT_F4)
        term.wait_for("ダンプ表示")
        term.send(ESC)


def panels(binary, root, clip, env):
    src = root / "files"
    src.mkdir()
    for name in ("a file", "b猫", "c"):
        (src / name).write_bytes(b"abc")
    archive = src / "z.zip"
    with zipfile.ZipFile(archive, "w") as z:
        z.writestr("inside.txt", "archive123\n")
    with launch(binary, src, src, env=env) as term:
        term.wait_panels()
        term.send(HOME + DOWN + INSERT * 2 + COPY)
        term.wait_for("Copied to clipboard")
        assert clip.read_text() == "a file\nb猫"
        clip.write_text("echo demo\n")
        term.send(PASTE)
        term.wait_for("echo demo", absent="Copied to clipboard")
        term.send(COPY)
        term.wait_for("Copied to clipboard")
        assert clip.read_text() == "echo demo "
        term.send(b"\x1b[2;6~")
        term.send(ESC)
        term.wait_panels(absent="echo demo")
        assert clip.read_text() == "a file\nb猫"
        term.send(DOWN)
        term.wait_selected("z.zip")
        term.send(PATHS)
        term.wait_for("Copied to clipboard")
        assert clip.read_text() == f"{src}/a file\n{src}/b猫"
        term.send(ENTER)
        term.wait_for("[ZIP]")
        term.send(HOME + DOWN + PATHS)
        term.wait_selected("inside.txt")
        term.wait_for("Copied to clipboard")
        assert clip.read_text() == f"{archive}!/inside.txt"
        term.send(F3)
        term.wait_for("archive123")
        term.send(F7 + F6 + b"[0-9]+" + ENTER)
        term.wait_for("Match at byte 7 ")
        term.send(COPY)
        term.wait_for("Copied to clipboard")
        assert clip.read_text() == "123"
        term.send(F10)
    profile = root / "profile"
    profile.mkdir()
    (profile / "config.toml").write_text('[panels]\ncopy_names = "Alt+F5"\n[viewer]\ndump="F5"\n')
    with launch(binary, src, src, env={**env, "FARMA_HOME":str(profile), "WAYLAND_DISPLAY":"fixture"}) as term:
        term.wait_panels()
        term.send(HOME + DOWN + b"\x1b[15;3~")
        term.wait_for("Copied to clipboard")
        assert clip.read_text() == "a file"
        term.send(F3)
        term.wait_for("Text viewer")
        term.send(b"\x1b[15~")
        term.wait_for("Dump viewer")
        term.send(F10)


if __name__ == "__main__":
    exe = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        clip, env = desktop(root)
        for args in [("-v",), ("-e0", "bad"), ("-e1:0", "bad"), ("-e", "a", "b")]:
            res = subprocess.run([exe, *args], env={**os.environ, "LC_ALL":"C","FARMA_HOME": tmp}, capture_output=True)
            assert res.returncode and b"Usage: farma" in res.stderr
        for check in (viewer, editor, panels):
            check(exe, root, clip, env)
    print("Direct view/edit, dump, regex byte positions, bookmarks, clipboard, ZIP, remaps and Japanese passed.")

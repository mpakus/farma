"""Exercise desktop opening and context-sensitive Backspace/Delete through Farma's panel keymap."""

from pathlib import Path
import sys
import tempfile
import zipfile

from pty_editor import ENTER, ESC, F2, F4, F10
from pty_smoke import DOWN, END, HOME, INSERT, launch


DELETE = b"\x1b[3~"
BACKSPACE = b"\x7f"


def check(binary, root):
    left, right, tools = (root / name for name in ("left", "right", "tools"))
    for directory in (left, right, tools):
        directory.mkdir()
    filename = "-test $file; {0}.txt"
    path = left / filename
    path.write_bytes(b"abcdef\n")
    opener = tools / ("open" if sys.platform == "darwin" else "xdg-open")
    record = root / "argument"
    release = root / "release-opener"
    opener.write_text(
        '#!/bin/sh\n[ "$#" -eq 1 ] || exit 6\n'
        'printf %s "$1" > "$RECORD"\n'
        'while [ -d "${RELEASE%/*}" ] && [ ! -e "$RELEASE" ]; do /bin/sleep 0.05; done\nexit 7\n'
    )
    opener.chmod(0o755)
    env = {"PATH": str(tools), "RECORD": str(record), "RELEASE": str(release)}

    with launch(binary, left, right, env=env) as term:
        term.wait_for(filename)
        term.send(END + ENTER)
        term.wait_for("Opening ")
        term.send(DELETE)
        term.wait_for("Move to Trash")
        term.send(ESC)
        term.wait_panels(absent="Move to Trash")
        release.touch()
        term.wait_for("exit status: 7")
        assert record.read_bytes() == bytes(path.resolve())
        assert path.is_file()
        for key in (BACKSPACE, DELETE):
            term.send(key)
            term.wait_for("Move to Trash")
            term.send(ENTER)  # Cancel is the default.
            term.wait_panels(absent="Move to Trash")
            assert path.read_bytes() == b"abcdef\n"

            term.send("a雪c".encode() + b"\x1b[D" + key)
            term.wait_for(">ac")
            term.send(HOME + key + b"x")
            term.wait_for(">xac")
            term.send(ESC)
            term.wait_panels(absent=">xac")

        term.send(b"\x0f" + BACKSPACE + DELETE + b"abc" + DELETE)
        term.wait_for(">ab", absent="Move to Trash")
        term.send(ESC + b"\x0f")
        term.wait_panels()

        term.send(F4)
        term.wait_for("abcdef")
        term.send(HOME + DELETE + F2)
        term.wait_for("Saved")
        assert path.read_bytes() == b"bcdef\n"
        term.send(ESC)
        term.wait_panels(absent="Editor")
        term.send(F10)

    opener.unlink()
    with launch(binary, left, right, env=env) as term:
        term.wait_for(filename)
        term.send(END + ENTER)
        term.wait_for("Could not open file with " + opener.name)
        term.send(F10)

    archive = right / "sample.zip"
    with zipfile.ZipFile(archive, "w") as contents:
        for name in ("first.txt", "second.txt", "untouched.txt"):
            contents.writestr(name, name.encode())
    with launch(binary, right, left) as term:
        term.wait_for(archive.name)
        term.send(END + ENTER)
        term.wait_for("untouched.txt")
        term.send(HOME + DOWN + INSERT + INSERT + BACKSPACE)
        term.wait_for("Delete from ZIP")
        term.send(ESC)
        term.wait_panels(absent="Delete from ZIP")
        with zipfile.ZipFile(archive) as contents:
            assert len(contents.namelist()) == 3
        term.send(DELETE)
        term.wait_for("Delete from ZIP")
        term.send(b"y")
        term.wait_for("ZIP finished")
        with zipfile.ZipFile(archive) as contents:
            assert contents.namelist() == ["untouched.txt"]
            assert contents.read("untouched.txt") == b"untouched.txt"
        term.send(F10)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="farma-enter-del-") as work:
        check(Path(sys.argv[1]).resolve(strict=True), Path(work))
    print("Desktop opener arguments and errors, Delete confirmation, text editing and ZIP removal passed.")

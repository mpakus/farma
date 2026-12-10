"""Exercise the 80×25 classic screen, menus, command line and a narrow resize."""
import argparse
import fcntl
import os
from pathlib import Path
import re
import signal
import struct
import tempfile
import termios

import pty_smoke as pty

F2, F7, F9, F10 = b"\x1bOQ", b"\x1b[18~", b"\x1b[20~", b"\x1b[21~"
CTRL_O, ESC = b"\x0f", b"\x1b"


def main(binary, root):
    left, right = root / "left", root / "right"
    left.mkdir()
    right.mkdir()
    (left / "folder").mkdir()
    (left / "alpha.txt").write_text("left\n")
    (right / "beta.txt").write_text("right\n")
    pty.ROWS, pty.COLS = 25, 80
    with pty.launch(binary, left, right) as term:
        screen = term.wait_for("10Quit").splitlines()
        assert screen[0].split()[:5] == ["Left", "Files", "Commands", "Options", "Right"]
        assert re.search(r"\d\d:\d\d$", screen[0])
        assert screen[1][0] == "╔" and screen[1][39:41] == "╗╔"
        assert screen[2].count("Name") == 2 and screen[2].count("Time") == 2
        assert screen[2][17] == screen[2][24] == screen[2][33] == "│"
        assert screen[20].startswith("╟") and screen[21].startswith("║..")
        assert screen[23].endswith("↑") and screen[23][:-1].rstrip().endswith("left>") and "9ConfMn" in screen[24]

        term.send(F9)
        term.wait_for("Names only")
        term.send(b"\x1b[C")
        term.wait_for("Rename or move")
        term.send(ESC)
        term.wait_for("alpha.txt", absent="Rename or move")
        # Files menu can also be opened by clicking the top row.
        term.send(b"\x1b[<0;14;1M")
        term.wait_for("Rename or move")
        term.send(ESC)
        term.wait_for("alpha.txt", absent="Rename or move")
        term.send(F7)
        term.wait_for("Create directory")
        term.send(b"via-dialog\r")
        term.wait_for("via-dialog", absent="Create directory")
        assert (left / "via-dialog").is_dir()

        # Typing at the prompt, including leading letters used by old aliases.
        term.send(b"result=ok; printf '%s' \"$result\" > output.txt\r")
        term.wait_screen("shell output view", lambda s: "Name" not in s and "output.txt" in s)
        term.send(CTRL_O)
        term.wait_screen("created file listed", lambda s: any(line.startswith("║output.txt") for line in s.splitlines()))
        assert (left / "output.txt").read_text() == "ok"
        term.send(b"cd folder\r")
        term.wait_screen("updated shell directory", lambda s: s.splitlines()[23][:-1].rstrip().endswith("folder>"))
        term.send(CTRL_O)
        term.wait_for("beta.txt")

        term.send(F2)
        term.wait_for("Current directory")
        term.send(b"\r")
        term.wait_screen("pwd in user screen", lambda s: "Name" not in s and any(
            line.endswith("left/folder") for line in s.splitlines()))
        term.send(CTRL_O)
        term.wait_for("beta.txt")

        term.send(b"\x1b[<0;80;24M")
        term.wait_for("Command history")
        term.send(b"\r")
        term.wait_screen("recalled command on prompt", lambda s: "Command history" not in s and
                         s.splitlines()[23][:-1].rstrip().endswith(">pwd"))
        term.send(ESC)

        term.send(CTRL_O + F7)
        term.wait_for("Create directory")
        term.send(ESC)
        term.wait_for("beta.txt", absent="Create directory")

        pty.COLS, pty.ROWS = 44, 12
        fcntl.ioctl(term.master, termios.TIOCSWINSZ, struct.pack("HHHH", 12, 44, 0, 0))
        os.kill(term.process.pid, signal.SIGWINCH)
        term.wait_screen("narrow panels", lambda s: "beta.txt" in s and "Time" not in s and "╔" in s.splitlines()[1])
        term.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", type=Path, default=Path("target/debug/farma"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="farma-classic-") as tmp:
        main(args.binary.resolve(strict=True), Path(tmp))
    print("Classic panels, menus, dialogs, shell commands and narrow resize passed.")

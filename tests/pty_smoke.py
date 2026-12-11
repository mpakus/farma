"""Exercise Farma in a real Unix PTY. Run after cargo build."""

import argparse
from contextlib import contextmanager
import errno
import fcntl
import os
from pathlib import Path
import re
import select
import struct
import subprocess
import tempfile
import termios
import time
import unicodedata


ROWS, COLS = 32, 140
DOWN = b"\x1b[B"
HOME = b"\x1b[H"
END = b"\x1b[F"
INSERT = b"\x1b[2~"
PARENT = b"\x1b[5;5~"
F5 = b"\x1b[15~"
CSI = re.compile(r"(\x1b\[([0-?]*)[ -/]*([@-~]))|([^\x1b]+)")


def render_screen(output):
    """Reconstruct the cells written by Crossterm's positioned draw calls."""
    rows = [[" "] * COLS for _ in range(ROWS)]
    row = col = 0
    for _, params, command, content in CSI.findall(output.decode("utf-8", "replace")):
        if command in ("H", "f"):
            parts = params.split(";")
            row = int(parts[0] or 1) - 1
            col = int(parts[1] or 1) - 1 if len(parts) == 2 else 0
        elif command == "J" and params == "2":
            rows = [[" "] * COLS for _ in range(ROWS)]
        elif content:
            for ch in content:
                if ch == "\r":
                    col = 0
                elif ch == "\n":
                    row += 1
                elif ch.isprintable() and row < ROWS:
                    if unicodedata.combining(ch):
                        if col > 0:
                            prior = min(col, COLS) - 1
                            if rows[row][prior] == "" and prior > 0:
                                prior -= 1
                            rows[row][prior] += ch
                        continue
                    width = 2 if unicodedata.east_asian_width(ch) in ("W", "F") else 1
                    if col + width <= COLS:
                        if rows[row][col] == "" and col > 0:
                            rows[row][col - 1] = " "
                        if col + width < COLS and rows[row][col + width] == "":
                            rows[row][col + width] = " "
                        rows[row][col] = ch
                        if width == 2:
                            rows[row][col + 1] = ""
                    col += width
    return "\n".join("".join(row).rstrip() for row in rows)


class Terminal:
    def __init__(self, master, process):
        self.master = master
        self.process = process
        self.output = bytearray()

    def send(self, keys):
        os.write(self.master, keys)

    def wait_for(self, message, *, absent=None, timeout=10):
        return self.wait_screen(message, lambda screen: message in screen and (
            absent is None or absent not in screen), timeout)

    def wait_screen(self, message, predicate, timeout=10):
        deadline = time.monotonic() + timeout
        while True:
            screen = render_screen(self.output)
            if predicate(screen):
                return screen
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([self.master], [], [], remaining)[0]:
                break
            try:
                output = os.read(self.master, 65536)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                break
            if not output:
                break
            self.output.extend(output)
        raise AssertionError(f"Expected {message!r} in terminal. Last screen:\n{screen}")

    def wait_panels(self, *, absent=None):
        # Clean-install checks also run against the published v0.1.0 interface.
        return self.wait_screen("panel key bar", lambda screen: (
            "8Delete" in screen or "F8 Delete" in screen
        ) and (absent is None or absent not in screen))

    def wait_selected(self, name):
        def selected(screen):
            return any((line.startswith("║" + name) and "│" not in line)
                       or line.startswith("│>  " + name) for line in screen.splitlines())
        return self.wait_screen(f"current entry {name}", selected)

    def wait_exit(self, timeout=5):
        # The child can still be writing a redraw or terminal restoration.
        deadline = time.monotonic() + timeout
        while self.process.poll() is None:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise subprocess.TimeoutExpired(self.process.args, timeout)
            if select.select([self.master], [], [], min(remaining, 0.05))[0]:
                try:
                    os.read(self.master, 65536)
                except OSError as error:
                    if error.errno != errno.EIO:
                        raise
        return self.process.returncode


def release_series(binary):
    output = subprocess.check_output([binary, "--version"], text=True)
    return tuple(map(int, output.split()[1].split(".")[:2]))


@contextmanager
def launch(binary, left=None, right=None, *, env=None, cwd=None):
    master, slave = os.openpty()
    original = termios.tcgetattr(slave)
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
    try:
        with tempfile.TemporaryDirectory(prefix="farma-pty-profile-") as profile, subprocess.Popen(
            [binary, *(path for path in (left, right) if path is not None)],
            stdin=slave,
            stdout=slave,
            stderr=slave,
            env={**os.environ, "TERM": "xterm-256color", "LC_ALL": "C", "FARMA_HOME": profile, **(env or {})},
            cwd=cwd,
            start_new_session=True,
        ) as process:
            try:
                terminal = Terminal(master, process)
                yield terminal
                assert terminal.wait_exit() == 0
                assert termios.tcgetattr(slave) == original, "Terminal settings changed"
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait(timeout=5)
    finally:
        termios.tcsetattr(slave, termios.TCSANOW, original)
        os.close(slave)
        os.close(master)


def confirm_copy(term):
    term.send(F5)
    term.wait_for("Copy selection")
    term.send(b"\r")


def main(binary):
    with tempfile.TemporaryDirectory(prefix="farma-pty-") as fixture:
        left, right = Path(fixture) / "left", Path(fixture) / "right"
        left.mkdir()
        right.mkdir()
        (left / "a-marked.txt").write_bytes(b"new contents\n")
        (left / "b-unmarked.txt").write_bytes(b"uncopied contents\n")
        (right / "right-root.txt").touch()
        nested = right / "child"
        nested.mkdir()
        (nested / "right-child.txt").touch()
        copied = right / "a-marked.txt"

        with launch(binary, left, right) as term:
            term.wait_for("a-marked.txt")
            term.wait_for("right-root.txt")
            term.send(b"\t" + HOME + DOWN + b"\r")
            term.wait_for("right-child.txt")
            term.send(HOME + b"\r")
            term.wait_for("right-root.txt")
            term.send(b"\t" + HOME + DOWN + INSERT + END)
            confirm_copy(term)
            term.wait_for("Copy finished · 1 copied · 0 skipped · 0 errors")
            assert copied.read_bytes() == b"new contents\n"
            assert not (right / "b-unmarked.txt").exists(), "Copied the unmarked cursor item"
            term.send(b"\x1b[21~")

        original = b"original contents\n"
        for decision, status, expected in [
            (b"s", "Copy finished · 0 copied · 1 skipped · 0 errors", original),
            (b"\x1b", "Copy cancelled · 0 copied · 0 skipped · 0 errors", original),
            (b"o", "Copy finished · 1 copied · 0 skipped · 0 errors", b"new contents\n"),
        ]:
            copied.write_bytes(original)
            with launch(binary, left, right) as term:
                term.wait_for("b-unmarked.txt")
                term.send(HOME + DOWN)
                confirm_copy(term)
                term.wait_for("Destination exists")
                term.send(decision)
                term.wait_for(status)
                assert copied.read_bytes() == expected, f"Unexpected result for {decision!r}"
                assert {entry.name for entry in right.iterdir()} == {
                    "a-marked.txt", "child", "right-root.txt",
                }, "Copy left an extra destination entry"
                term.send(b"\x1b[21~")

    print("Two-panel navigation, marked copy, collision decisions and terminal restoration passed.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", type=Path, default=Path("target/debug/farma"))
    main(parser.parse_args().binary.resolve(strict=True))

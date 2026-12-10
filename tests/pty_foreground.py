"""Verify real tty input, interruption, shell return and terminal restoration."""

import fcntl
import os
from pathlib import Path
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time

from pty_smoke import Terminal


def take_terminal():
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


def main(binary):
    with tempfile.TemporaryDirectory(prefix="farma-foreground-") as temp:
        directory = Path(temp)
        master, slave = os.openpty()
        original = termios.tcgetattr(slave)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 25, 80, 0, 0))
        env = dict(os.environ, HOME=temp, FARMA_HOME=str(directory / "profile"),
                   TERM="xterm-256color", SHELL="/bin/sh", PS1="shell-ready> ")
        try:
            with subprocess.Popen([binary, temp, temp], stdin=slave, stdout=slave, stderr=slave,
                                  preexec_fn=take_terminal, env=env) as process:
                def wait_for(needle):
                    output = bytearray()
                    deadline = time.monotonic() + 5
                    while time.monotonic() < deadline:
                        if select.select([master], [], [], 0.05)[0]:
                            output.extend(os.read(master, 65536))
                            if needle in output:
                                return
                        if process.poll() is not None:
                            break
                    raise AssertionError(f"Missing {needle!r} in {bytes(output[-1600:])!r}")

                def wait_file(name):
                    deadline = time.monotonic() + 5
                    while not (directory / name).is_file() and time.monotonic() < deadline:
                        if select.select([master], [], [], 0.02)[0]:
                            os.read(master, 65536)
                    assert (directory / name).is_file(), f"Shell did not create {name}"

                try:
                    wait_for(b"Commands")
                    shift_enter = b"\x1b[13;2u"
                    os.write(master, b'test -t 0 && test -t 1 && touch ready && read value && '
                             b'printf "%s" "$value" > reply' + shift_enter)
                    wait_file("ready")
                    assert termios.tcgetattr(slave)[3] & termios.ICANON
                    os.write(master, b"input from tty\n")
                    wait_for(b"\x1b[?1049h")
                    assert (directory / "reply").read_text() == "input from tty"

                    os.write(master, b"touch running && sleep 60" + shift_enter)
                    wait_file("running")
                    os.write(master, b"\x03")
                    wait_for(b"\x1b[?1049h")

                    os.write(master, b"\x1b[20~" + b"\x1b[C" * 2 + b"\x1b[B" * 4 + b"\r")
                    wait_for(b"shell-ready> ")
                    os.write(master, b"printf menu > shell-result; exit\n")
                    wait_for(b"\x1b[?1049h")
                    assert (directory / "shell-result").read_text() == "menu"
                    os.write(master, b"echo $$ > child-pid && exec sleep 60" + shift_enter)
                    wait_file("child-pid")
                    child = int((directory / "child-pid").read_text())
                    process.terminate()
                    assert Terminal(master, process).wait_exit(timeout=5) == 0
                    assert termios.tcgetattr(master) == original
                    try:
                        os.kill(child, 0)
                    except ProcessLookupError:
                        pass
                    else:
                        raise AssertionError("Foreground child survived termination")
                finally:
                    if process.poll() is None:
                        process.kill()
                        while process.poll() is None and select.select([master], [], [], 0.05)[0]:
                            os.read(master, 65536)
                        process.wait(timeout=5)
        finally:
            os.close(slave)
            os.close(master)
    print("Foreground tty input, Ctrl+C, command menu, SIGTERM and restoration passed.")


if __name__ == "__main__":
    main(str(Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/farma").resolve()))

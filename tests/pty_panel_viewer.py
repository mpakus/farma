"""Exercise panel sorting, filtering and marking, and search a sparse log over 4 GiB."""

import argparse
import os
from pathlib import Path
import tempfile
import zipfile

from pty_smoke import DOWN, HOME, launch, confirm_copy

ENTER, ESC = b"\r", b"\x1b"
F3, F7, F9, F10 = b"\x1bOR", b"\x1b[18~", b"\x1b[20~", b"\x1b[21~"
NEXT, PREVIOUS, GOTO = b"\x1b[18;2~", b"\x1b[18;3~", b"\x07"


def panel_command(term, label):
    term.send(F9)
    screen = term.wait_screen(f"panel menu item {label}",
                              lambda s: "Names only" in s and label in s)
    rows = screen.splitlines()
    first = next(i for i, row in enumerate(rows) if "Full" in row)
    row = next(i for i, line in enumerate(rows[first:], first) if label in line)
    term.send(HOME + DOWN * (row - first) + ENTER)


def ordered(term, *names):
    def correct(screen):
        if "Names only" in screen:
            return False
        left = "\n".join(row[:70] for row in screen.splitlines()[3:-5])
        return all(name in left for name in names) and sorted(names, key=left.index) == list(names)
    return term.wait_screen("left panel order " + ", ".join(names), correct)


def panel_tools(binary, root):
    left, right = root / "panels", root / "passive"
    left.mkdir()
    right.mkdir()
    files = [
        (".dot.txt", b"hidden", 101),
        ("ant.txt", b"a" * 900, 100),
        ("bee.log", b"b" * 600, 103),
        ("cat.txt", b"c" * 300, 102),
    ]
    for name, data, mtime in files:
        path = left / name
        path.write_bytes(data)
        os.utime(path, (1700000000 + mtime,) * 2)
    with launch(binary, left, right) as term:
        term.wait_for(".dot.txt")
        panel_command(term, "Show hidden")
        term.wait_for("cat.txt", absent=".dot.txt")
        term.send(HOME + DOWN + DOWN)  # parent, ant, bee
        term.wait_selected("bee.log")
        panel_command(term, "Mark by mask")
        term.wait_for("Mark by mask", absent="Names only")
        term.send(b"*.txt" + ENTER)
        panel_command(term, "Sort by size")
        ordered(term, "ant.txt", "bee.log", "cat.txt")
        term.wait_selected("bee.log")
        panel_command(term, "Sort by size")
        ordered(term, "cat.txt", "bee.log", "ant.txt")
        panel_command(term, "Sort by time")
        ordered(term, "bee.log", "cat.txt", "ant.txt")
        term.wait_selected("bee.log")
        # Marked files survive all three reorders, and win over the cursor in F5.
        confirm_copy(term)
        term.wait_for("2 copied")
        assert {p.name: p.read_bytes() for p in right.iterdir()} == {
            name: data for name, data, _ in files if name in ("ant.txt", "cat.txt")
        }
        panel_command(term, "Filter")
        term.wait_for("Filter", absent="Names only")
        term.send(b"*.log" + ENTER)
        term.wait_screen("only the .log entry in the active panel", lambda s: (
            "bee.log" in s and all("ant.txt" not in r[:70] and "cat.txt" not in r[:70]
                                   for r in s.splitlines()[3:-5])))
        panel_command(term, "Filter")
        term.wait_for("*.log", absent="Names only")
        term.send(b"\x7f" * 5 + ENTER)
        ordered(term, "bee.log", "cat.txt", "ant.txt")
        term.send(F10)


def archive_sort(binary, root):
    left, right = root / "archives", root / "empty"
    left.mkdir()
    right.mkdir()
    with zipfile.ZipFile(left / "sources.zip", "w") as archive:
        for name, size, day in [("a.txt", 20, 2), ("b.txt", 100, 1), ("c.txt", 50, 3)]:
            archive.writestr(zipfile.ZipInfo(name, (2024, 3, day, 12, 0, 0)), b"t" * size)
    with launch(binary, left, right) as term:
        term.wait_for("sources.zip")
        term.send(HOME + DOWN + ENTER)
        ordered(term, "a.txt", "b.txt", "c.txt")
        panel_command(term, "Sort by size")
        ordered(term, "b.txt", "c.txt", "a.txt")
        panel_command(term, "Sort by time")
        ordered(term, "c.txt", "a.txt", "b.txt")
        term.send(F10)


def viewer_tools(binary, root):
    folder = root / "log"
    folder.mkdir()
    first = (1 << 32) + 65532
    second = first + 2048
    word = b"FARMA-FIND"
    path = folder / "sparse.log"
    with path.open("wb") as stream:
        # An ordinary first window makes the log open as text. The holes keep disk use small.
        stream.write(b"Line of text\n" * 100)
        for position, suffix in [(first, b"-first"), (second, b"-second")]:
            stream.seek(position - 1)
            stream.write(b"\n" + word + suffix + b"\n")
    with launch(binary, folder, root) as term:
        term.wait_for(path.name)
        term.send(HOME + DOWN + F3)
        term.wait_for("Text viewer")
        term.send(F7)
        term.wait_for("Find text")
        term.send(word + ENTER)
        term.wait_screen("first match beyond 4 GiB", lambda s: (
            f"Match at byte {first} of " in s and "FARMA-FIND-first" in s), timeout=60)
        term.send(NEXT)
        term.wait_screen("forward to second match", lambda s: (
            f"Match at byte {second} of " in s and "FARMA-FIND-second" in s))
        term.send(PREVIOUS)
        term.wait_screen("back to first match", lambda s: (
            f"Match at byte {first} of " in s and "FARMA-FIND-first" in s))
        term.send(b"x")
        term.wait_for("Hex viewer")
        term.send(GOTO)
        term.wait_for("Go to byte")
        term.send(hex(second).encode() + ENTER)
        term.wait_screen("hex goto beyond 4 GiB", lambda s: (
            f"Byte {second} of " in s and "46 41 52 4D" in s))
        term.send(GOTO)
        term.wait_for("Go to byte")
        term.send(b"16" + ENTER)
        term.wait_screen("decimal byte offset", lambda s: "Byte 16 of " in s and "00000010" in s)
        term.send(F7)
        term.wait_for("Find text")
        term.send(b"\x7f" * len(word) + b"ABSENT-MARKER" + ENTER)
        term.wait_for("Searching")
        term.send(ESC)
        term.wait_for("Search stopped")
        term.send(F3)
        term.wait_panels(absent="Hex viewer")
        term.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", type=Path, default=Path("target/debug/farma"))
    binary = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-panel-viewer-") as temp:
        root = Path(temp)
        panel_tools(binary, root)
        archive_sort(binary, root)
        viewer_tools(binary, root)
    print("Panel sorts, hidden files, filters, marked copy, ZIP sorting and >4 GiB viewer search passed.")

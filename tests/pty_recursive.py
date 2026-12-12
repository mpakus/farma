"""Exercise the default F11 recursive comparison with real local panels."""
import os
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_docker import choose, ENTER, ESC, F3, QUIT
from pty_smoke import DOWN, END, HOME, INSERT, launch

LEFT, RIGHT, TAB = b"\x1b[D", b"\x1b[C", b"\t"


def compare(term, japanese=False):
    choose(term, "再帰比較" if japanese else "Recursive comparison", "org.farma.compare")
    term.send(ENTER)


def trees(root):
    left, right = root / "left", root / "right"
    for base in (left, right):
        for name in ("a", "b", "c"):
            (base / name).mkdir(parents=True)
        (base / "a/same.txt").write_text("left-data" if base == left else "rightdata")
        os.utime(base / "a/same.txt", (1700000000, 1700000000))
        (base / "a/cycle").symlink_to("..")
        (base / "b/equal.txt").write_text("same")
        (base / "link").symlink_to("a" if base == left else "b")
        os.mkfifo(base / "fifo")
    (left / "b/same.txt").write_text("only-left")
    (right / "c/same.txt").write_text("only-right")
    (left / "d/empty").mkdir(parents=True)
    (left / "d/.hidden").write_text("hidden")
    (right / "e").write_text("file")
    (left / "e").mkdir()
    (left / "e/日本語.txt").write_text("Unicode")
    return left, right


def differences(term):
    compare(term)
    term.wait_for("Differences · 9")
    screen = term.wait_for("Changed · link")
    for row in ("Changed · a/same.txt", "Left only · b/same.txt", "Right only · c/same.txt",
                "Left only · d/.hidden", "Left only · d/empty", "Changed · e",
                "Left only · e/日本語.txt", "Changed · link"):
        assert row in screen, row
    assert "cycle" not in screen and "equal.txt" not in screen and "fifo" not in screen


def reveal(binary, roots):
    for keys, text in ((LEFT, "left-data"), (RIGHT, "rightdata"),
                       (DOWN + ENTER, "only-left"), (DOWN * 2 + ENTER, "only-right")):
        with launch(binary, *roots) as term:
            term.wait_panels()
            if text == "only-left":
                term.send(TAB)
            differences(term)
            term.send(HOME + keys)
            term.wait_panels(absent="Differences ·")
            term.send(F3)
            term.wait_for(text)
            term.send(F3)
            term.wait_panels()
            term.send(QUIT)


def stale(binary, roots):
    left, right = roots
    with launch(binary, *roots) as term:
        term.wait_panels()
        differences(term)
        term.send(DOWN + RIGHT)
        term.wait_for("No entry on that side.")
        (right / "b/same.txt").write_text("new counterpart")
        term.send(ENTER)
        term.wait_for("compare again")
        term.send(HOME)
        term.wait_for("Changed · a/same.txt", absent="compare again")
        replacement = right / "new.txt"
        replacement.write_text("replaced!")
        replacement.replace(right / "a/same.txt")
        term.send(HOME + LEFT)
        term.wait_for("compare again")
        term.send(ESC)
        term.wait_panels(absent="Differences ·")
        assert (left / "a/same.txt").read_text() == "left-data"
        assert (right / "a/same.txt").read_text() == "replaced!"
        term.send(QUIT)


def cancel(binary, root):
    pair = root / "one", root / "two"
    for directory in pair:
        directory.mkdir()
        for name in ("a", "b", "c"):
            (directory / name).write_text(name)
        with (directory / "sparse").open("wb") as f:
            f.truncate(16 << 30)
    with launch(binary, *pair) as term:
        term.wait_panels()
        marks = HOME + DOWN + INSERT * 2
        term.send(marks + TAB + marks + TAB)
        term.wait_screen("marks in both panels", lambda s: s.count("2 selected") == 2)
        compare(term)
        term.wait_for("Comparing folders")
        term.send(ESC)
        term.wait_screen("cancel with marks", lambda s: "Comparison cancelled" in s and s.count("2 selected") == 2)
        for directory in pair:
            (directory / "sparse").unlink()
        compare(term)
        term.wait_for("No differences found.")
        (pair[0] / "b").write_text("edited")
        compare(term)
        term.wait_for("Changed · b")
        term.send(ESC)
        term.wait_screen("restore marks", lambda s: s.count("2 selected") == 2 and "Differences ·" not in s)
        term.send(QUIT)


def archive(binary, root):
    directory = root / "archive"
    directory.mkdir()
    with zipfile.ZipFile(directory / "one.zip", "w") as z:
        z.writestr("member.txt", "contents")
    with launch(binary, directory, root) as term:
        term.wait_panels()
        term.send(HOME + DOWN + ENTER)
        term.wait_for("member")
        compare(term)
        term.wait_for("Open a local folder in each panel.")
        term.send(QUIT)


def japanese(binary, roots):
    with patch.object(pty_smoke, "COLS", 58), launch(binary, *roots, env={"LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("設定")
        compare(term, japanese=True)
        term.wait_for("左のみ · e/日本語.txt")
        term.send(END + ESC)
        term.wait_for("設定", absent="左のみ")
        term.send(QUIT)


if __name__ == "__main__":
    exe = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        roots = trees(folder)
        reveal(exe, roots)
        japanese(exe, roots)
        stale(exe, roots)
        cancel(exe, folder)
        archive(exe, folder)
    print("Recursive differences, both reveals, links, stale pairs, cancellation, marks, ZIP guard and Japanese passed.")

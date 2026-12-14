"""Named filters, single-pass mixed text search and F11 comparison scope."""
import os
from pathlib import Path
import sys
import tempfile
import time
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_advanced_search import criteria, results, RIGHT
from pty_docker import choose, ENTER, ESC, QUIT
from pty_panel_viewer import panel_command
from pty_search import ALT_F7, TAB
from pty_smoke import DOWN, END, F5, HOME, INSERT, launch

FILTER, CLEAR = b"\x1b[102;7u", b"\x15"
F4, F6, F7, F8 = b"\x1bOS", b"\x1b[17~", b"\x1b[18~", b"\x1b[19~"


def filters(binary, root):
    src, dst, profile = (root / n for n in ["src", "dst", "profile"])
    for folder in (src, dst, profile):
        folder.mkdir()
    env = {"FARMA_HOME": str(profile)}
    files = {"low.txt": (3, 1), "high.txt": (5, 2), "tiny.txt": (2, 1),
             "huge.txt": (6, 2), "early.txt": (4, 0), "late.txt": (4, 3),
             "skip.txt": (4, 1), "other.log": (4, 1)}
    keep = {"low.txt", "high.txt"}
    (src / "sub").mkdir()
    with zipfile.ZipFile(src / "data.zip", "w") as archive:
        for name, (length, day) in files.items():
            date = (2024, 2, 26 + day, 12, 0, 0)
            archive.writestr(zipfile.ZipInfo("zip-" + name, date), b"z" * length)
            for directory in (src, src / "sub"):
                path = directory / name
                path.write_bytes(b"x" * length)
                stamp = time.mktime((*date, 0, 0, -1))
                os.utime(path, (stamp, stamp))
    with launch(binary, src, dst, env=env) as term:
        term.wait_panels()
        panel_command(term, "Filter")
        term.wait_for("F4 Edit filter")
        term.send(F4)
        term.wait_for("Named filter")
        term.send(F6.join([b"range", b"*.txt|*skip*", b"3", b"5", b"2024-02-27", b"2024-02-30"]) + ENTER)
        term.wait_for("Check the filter name")
        term.send(CLEAR + b"2024-02-28" + ENTER)
        screen = term.wait_for("[<range>]", absent="Named filter")
        assert all((name in screen) == (name in keep) for name in files), screen
        assert "sub" in screen
        term.send(b"\x1b\x04")
        term.wait_for("Size and time")
        term.send(ENTER)
        term.wait_for("Compare finished · 2 left marked · 0 right marked")
        term.send(b"-*" + ENTER)
        term.wait_for("Unmarked: 2")
        term.send(HOME + DOWN + F5)
        term.wait_for("Copy filter: <range>")
        term.send(ENTER)
        term.wait_for("Copy finished")
        assert {p.name for p in (dst / "sub").iterdir()} == keep
        term.send(QUIT)
    (profile / "config.toml").write_text('[panels]\nfilter="Ctrl+Alt+V"\n')
    remapped = b"\x1b[118;7u"
    with launch(binary, src, dst, env=env) as term:
        term.wait_panels()
        term.send(b"+" + F5)
        term.wait_for("<range>")
        term.send(ENTER)
        term.wait_for("2 matching files marked")
        term.send(END + F5 + F7 + F5)
        term.wait_for("<range>")
        term.send(ENTER)
        term.wait_for("Copy finished · 2 copied")
        assert {p.name for p in dst.glob("*.txt")} == keep
        term.send(ALT_F7)
        term.wait_for("File mask")
        term.send(F5)
        term.wait_for("<range>")
        term.send(TAB * 5 + RIGHT + ENTER)
        results(term, 6, "zip-low.txt", "zip-high.txt")
        term.send(ESC)
        term.wait_panels(absent="Search results")
        term.send(HOME + DOWN * 2 + ENTER)
        term.wait_for("[ZIP]")
        term.send(remapped + F5 + ENTER)
        screen = term.wait_for("[<range>]", absent="Named filter")
        assert all((("zip-" + name) in screen) == (name in keep) for name in files), screen
        term.send(remapped + F4 + F8)
        term.wait_for("Press F8 again")
        term.send(ESC)
        term.wait_for("[<range>]", absent="Press F8 again")
        term.send(remapped + F4 + F8 + F8)
        term.wait_for("zip-tiny.txt", absent="[<range>]")
        term.send(QUIT)


def mixed(binary, root):
    src = root / "mixed"
    src.mkdir()
    names = []
    with zipfile.ZipFile(src / "more.zip", "w") as archive:
        for codec in ("utf-8", "utf-16le", "utf-16be", "cp1251", "cp866"):
            name = codec + ".txt"
            names.append(name)
            (src / name).write_bytes("кошка кошка".encode(codec))
            archive.writestr("in-" + name, "кошка".encode(codec))
            archive.writestr("bad-" + name, "кошкаabc".encode(codec))
    with launch(binary, src, root) as term:
        term.wait_panels()
        criteria(term, "*.txt", "кошка", encoding=6, archives=True, words=True)
        screen = results(term, 10, *names, *("in-" + n for n in names))
        assert "bad-" not in screen
        term.send(ESC)
        term.wait_panels(absent="Search results")
        term.send(ALT_F7)
        term.wait_for("File mask")
        term.send(b"*.txt" + TAB + "кошка".encode() + TAB * 2 + INSERT + RIGHT * 4 + INSERT)
        term.wait_for("(2)")
        term.send(ENTER)
        screen = results(term, 2, "utf-8.txt", "cp866.txt")
        rows = [row.split("║")[2].strip() for row in screen.splitlines() if row.count("║") == 4]
        assert {row for row in rows if row.endswith(".txt")} == {"utf-8.txt", "cp866.txt"}, screen
        term.send(ESC)
        term.wait_panels(absent="Search results")
        term.send(QUIT)


def scope(term, selected=True):
    choose(term, "Recursive comparison", "org.farma.compare")
    term.send(F4)
    term.wait_for("Max depth")
    if selected:
        term.send(F6)
        term.wait_for("Marked entries")


def comparison(binary, root):
    sides = root / "left", root / "right"
    for side in sides:
        for name in ("a", "b", "ignored"):
            (side / name / "deep").mkdir(parents=True)
            (side / name / "leaf").write_text(side.name)
            (side / name / "deep/nested").write_text(side.name)
        (side / "root.txt").write_text(side.name)
    with launch(binary, *sides) as term:
        term.wait_panels()
        scope(term)
        term.send(ENTER)
        term.wait_for("Mark entries in either panel")
        scope(term, False)
        term.send(b"0" + ENTER)
        term.wait_for("Differences · 1")
        term.wait_for("Changed · root.txt")
        term.send(ESC)
        term.wait_panels(absent="Differences ·")
        term.send(HOME + DOWN + INSERT + END + TAB + HOME + DOWN * 2 + INSERT + END + TAB)
        marked = lambda s: s.count("1 selected") == 2 and "Differences ·" not in s and "Max depth" not in s
        term.wait_screen("two marks", marked)
        scope(term)
        term.send(b"1" + ENTER)
        screen = term.wait_for("Differences · 2")
        assert "Changed · a/leaf" in screen and "Changed · b/leaf" in screen, screen
        term.send(ESC)
        term.wait_screen("retained marks", marked)
        scope(term)
        term.send(ENTER)
        screen = term.wait_for("Differences · 4")
        assert "a/deep/nested" in screen and "b/deep/nested" in screen
        term.send(ESC)
        term.wait_screen("retained marks", marked)
        scope(term)
        term.send(ESC)
        term.wait_screen("cancelled with marks", marked)
        scope(term)
        (sides[0] / "a").rename(sides[0] / "old")
        (sides[0] / "a").mkdir()
        term.send(ENTER)
        term.wait_for("compare again")
        term.send(QUIT)


def japanese(binary, root):
    with patch.object(pty_smoke, "COLS", 52), launch(binary, root, root, env={"LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("mixed")
        term.send(FILTER + F4)
        term.wait_for("名前付きフィルター")
        term.send("資料".encode() + F6 + b"*.log")
        term.wait_for("資料")
        term.send(ESC)
        term.wait_for("mixed", absent="名前付きフィルター")
        term.send(ALT_F7 + TAB * 3 + b"\x1b[D")
        term.wait_for("すべての文字コード")
        term.send(ESC)
        term.wait_for("mixed", absent="すべての文字コード")
        term.send(QUIT)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        for check in (filters, mixed, comparison, japanese):
            check(Path(sys.argv[1]).resolve(strict=True), Path(tmp))
    print("Named filters, metadata bounds, mixed encodings, scoped tree comparison, marks and Japanese passed.")

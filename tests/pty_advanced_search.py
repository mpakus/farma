"""Exercise item 26 through the real Alt+F7 form and its results."""
import argparse
import gzip
from pathlib import Path
import tempfile
import zipfile
from unittest.mock import patch

import pty_smoke
from pty_archive_formats import FIXTURES, tar_bytes
from pty_documents import ALT_F11, F12, choose
from pty_search import ALT_F7, ENTER, ESC, F3, F5, F10, TAB
from pty_smoke import DOWN, END, HOME, INSERT, launch

RIGHT = b"\x1b[C"


def criteria(term, mask, text="", *, scope=0, encoding=0, folders=False,
             archives=False, words=False, hex_bytes=False):
    term.send(ALT_F7)
    term.wait_for("File mask")
    keys = mask.encode() + TAB + text.encode()
    for steps in (scope, encoding, folders, archives, words, hex_bytes):
        keys += TAB + RIGHT * steps
    term.send(keys + ENTER)


def results(term, count, *names):
    return term.wait_screen("completed search with expected matches", lambda s: (
        "Finished" in s and f"· {count} found" in s and all(n in s for n in names)))


def scopes(binary, left, right):
    for folder in ("alpha", "bravo"):
        (left / folder / "logs").mkdir(parents=True)
        (left / folder / "logs" / (folder + ".txt")).touch()
    (left / "top.txt").touch()
    with launch(binary, left, right) as term:
        term.wait_for("top.txt")
        criteria(term, "*.txt", scope=1)
        results(term, 1, "top.txt")
        term.send(ESC)
        term.wait_panels(absent="Search results")
        term.send(HOME + DOWN + INSERT + END)  # Mark alpha; leave the cursor on top.txt.
        criteria(term, "*.txt", scope=2)
        results(term, 1, "alpha.txt")
        term.send(ESC)
        term.wait_panels(absent="Search results")
        criteria(term, "logs", folders=True)
        results(term, 2, "alpha/logs/", "bravo/logs/")
        term.send(ENTER)
        term.wait_selected("logs")
        term.send(F10)


def content(binary, left, right):
    for name, value in (("match", "кошка!"), ("prefix", "кошкапришла"),
                        ("suffix", "суперкошка")):
        (left / (name + ".log")).write_bytes(value.encode("cp1251"))
    (left / "west.log").write_bytes("Café — naïve".encode("cp1252"))
    (left / "marker.bin").write_bytes(bytes.fromhex("CA FE 00 FF"))
    with launch(binary, left, right) as term:
        term.wait_for("marker.bin")
        criteria(term, "*.log", "кошка", encoding=3, words=True)
        results(term, 1, "match.log")
        term.send(ESC)
        term.wait_panels(absent="Search results")
        criteria(term, "*.log", "Café", encoding=5, words=True)
        results(term, 1, "west.log")
        term.send(ESC)
        term.wait_panels(absent="Search results")
        criteria(term, "*.bin", "fe 00 Ff", hex_bytes=True)
        results(term, 1, "marker.bin")
        term.send(ESC)
        term.wait_panels(absent="Search results")
        criteria(term, "*.bin", "F", hex_bytes=True)
        term.wait_screen("invalid hex stays in criteria", lambda s: "File mask" in s and
                         ("pair" in s.lower() or "hexadecimal" in s.lower()))
        term.send(ESC)
        term.wait_panels(absent="File mask")
        term.send(F10)


def members(binary, left, right):
    archive = left / "reports.zip"
    marker = "mountain-water"
    with zipfile.ZipFile(archive, "w") as package:
        package.writestr("notes/alpha.txt", marker)
        package.writestr("notes/bravo.txt", "river")
    with launch(binary, left, right) as term:
        term.wait_for("reports.zip")
        criteria(term, "*.txt", marker)
        results(term, 0)
        term.send(ESC)
        term.wait_panels(absent="Search results")
        criteria(term, "*.txt", marker, archives=True)
        results(term, 1, "alpha.txt")
        term.send(F3)
        term.wait_for("Text viewer")
        term.wait_for(marker)
        term.send(F3)
        term.wait_for("Search results", absent="Text viewer")
        term.send(F5)
        term.wait_for("Copy selection")
        term.send(ENTER)
        term.wait_for("Copy finished")
        assert (right / "alpha.txt").read_text() == marker
        term.send(ALT_F7)
        results(term, 1, "alpha.txt")
        term.send(ENTER)
        term.wait_selected("alpha.txt")
        criteria(term, "*.txt", "river")
        results(term, 1, "bravo.txt")
        # Results must still refer to the original archive after path replacement.
        other = left / "replacement.zip"
        with zipfile.ZipFile(other, "w") as package:
            package.writestr("notes/bravo.txt", "different member")
        other.replace(archive)
        term.send(F3)
        term.wait_screen("replaced archive rejected", lambda s: "Search results" in s and
                         ("changed" in s.lower() or "stale" in s.lower()))
        term.send(ESC)
        term.wait_panels(absent="Search results")
        term.send(F10)


def marked_members(binary, left, right):
    with zipfile.ZipFile(left / "marked.zip", "w") as package:
        for path in ("a/first.md", "b/second.md", "c/third.md",
                     "d/pick-folder/pick-child", "a/duplicate", "b/duplicate"):
            package.writestr(path, path)
    with launch(binary, left, right) as term:
        term.wait_for("marked.zip")
        criteria(term, "*.md", archives=True)
        screen = results(term, 3, "first.md", "second.md", "third.md")
        order = sorted(("a/first.md", "b/second.md", "c/third.md"), key=screen.index)
        term.send(HOME + INSERT + INSERT + F5)
        term.wait_for("Copy selection")
        term.send(ENTER)
        term.wait_for("Copy finished")
        assert {p.name: p.read_text() for p in right.iterdir()} == {
            Path(path).name: path for path in order[:2]}
        term.send(F10)


    # Selecting both an ancestor and child must only copy the directory tree.
    with launch(binary, left, right) as term:
        term.wait_for("marked.zip")
        criteria(term, "pick-*", archives=True, folders=True)
        results(term, 2, "pick-folder/", "pick-child")
        term.send(HOME + INSERT + INSERT + F5)
        term.wait_for("Copy selection")
        term.send(ENTER)
        term.wait_for("Copy finished")
        assert (right / "pick-folder/pick-child").read_text() == "d/pick-folder/pick-child"
        assert not (right / "pick-child").exists()
        term.send(F10)

    # Flattened roots cannot overwrite one another before the copy job begins.
    with launch(binary, left, right) as term:
        term.wait_for("marked.zip")
        criteria(term, "duplicate", archives=True)
        results(term, 2, "a/duplicate", "b/duplicate")
        term.send(HOME + INSERT + INSERT + F5)
        term.wait_for("Copy selection")
        term.send(ENTER)
        term.wait_for("same destination name")
        assert not (right / "duplicate").exists()
        term.send(F10)


def archive_readers(binary, left, right):
    (left / "notes.tgz").write_bytes(gzip.compress(tar_bytes()))
    (left / "logs.7z").write_bytes((FIXTURES / "sample.7z").read_bytes())
    with launch(binary, left, right) as term:
        term.wait_for("notes.tgz")
        criteria(term, "*.txt", "Farma archive reader fixture", archives=True)
        results(term, 2, "notes.tgz", "logs.7z", "雪.txt")
        term.send(ESC)
        term.wait_panels(absent="Search results")
        term.send(F10)


def japanese(binary, left, right):
    (left / "文書").mkdir()
    with patch.object(pty_smoke, "COLS", 48), patch.object(pty_smoke, "ROWS", 16):
        with launch(binary, left, right, env={"LC_ALL": "ja_JP.UTF-8"}) as term:
            term.wait_for("設定")
            term.send(ALT_F7)
            term.wait_for("検索範囲")
            term.send("文書".encode() + TAB * 4 + RIGHT + ENTER)
            term.wait_screen("completed Japanese folder search", lambda s: "文書/" in s and "完了" in s)
            term.send(ESC)
            term.wait_for("設定", absent="検索結果")
            term.send(F10)


def parked_member(binary, left, right):
    archive = left / "history.zip"
    with zipfile.ZipFile(archive, "w") as package:
        package.writestr("journal.txt", "".join(f"old row {i:03}\n" for i in range(200)))

    def park_view(term):
        term.send(F12)
        term.wait_for("Open screens")
        term.send(HOME + ENTER)
        term.wait_screen("panels with completed results", lambda s: "Search results" in s
                         and "Finished" in s and "Text viewer" not in s and "Open screens" not in s)

    with launch(binary, left, right) as term:
        term.wait_for("history.zip")
        criteria(term, "*.txt", archives=True)
        results(term, 1, "journal.txt")
        term.send(F3)
        term.wait_for("old row 000")
        term.send(END)
        term.wait_for("old row 199")
        park_view(term)
        term.send(F3)
        term.wait_screen("viewer resumed at its saved offset", lambda s: "Text viewer" in s
                         and "old row 199" in s and "Search results" not in s)
        park_view(term)
        replacement = left / "replacement.zip"
        with zipfile.ZipFile(replacement, "w") as package:
            package.writestr("journal.txt", "new journal contents")
        replacement.replace(archive)
        term.send(F3)
        term.wait_for("archive changed")
        term.send(ESC)
        term.wait_panels(absent="Search results")
        criteria(term, "*.txt", archives=True)
        results(term, 1, "journal.txt")
        term.send(F3)
        term.wait_for("new journal contents", absent="old row 199")
        term.send(F3)
        term.wait_for("Search results", absent="Text viewer")
        term.send(ESC)
        term.wait_panels(absent="Search results")
        choose(term, ALT_F11, "Document history", "journal.txt")
        term.wait_for("new journal contents", absent="old row 199")
        term.send(F3)
        term.wait_panels(absent="Text viewer")
        term.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    binary = parser.parse_args().binary.resolve(strict=True)
    for check in (scopes, content, members, marked_members, archive_readers, parked_member, japanese):
        with tempfile.TemporaryDirectory(prefix="farma-advanced-find-") as tmp:
            left, right = Path(tmp) / "left", Path(tmp) / "right"
            left.mkdir()
            right.mkdir()
            check(binary, left, right)
    print("Advanced search scopes, folders, encoded whole words, hex, archive viewing, copy, reveal and replacement passed.")

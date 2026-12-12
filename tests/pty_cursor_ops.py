"""Verify copy and delete targets when the panel cursor and marks disagree."""
from pathlib import Path
import sys
import tarfile
import tempfile
import zipfile

from pty_editor import F2, F4
from pty_smoke import DOWN, END, HOME, INSERT, confirm_copy, launch

SHIFT_F5, SHIFT_F8, SHIFT_DEL = b"\x1b[15;2~", b"\x1b[19;2~", b"\x1b[3;2~"
ENTER, ESC, QUIT = b"\r", b"\x1b", b"\x1b[21~"
MARK_TWO = HOME + DOWN + INSERT + INSERT


def marked_save(binary, root):
    left, right = root / "edit", root / "copies"
    left.mkdir()
    right.mkdir()
    for name in "ABC":
        (left / name).write_text(name + " content")
    with launch(binary, left, right) as term:
        term.wait_panels()
        term.send(MARK_TWO + HOME + DOWN + F4)
        term.wait_for("A content")
        term.send(b"new " + F2)
        term.wait_for("Saved")
        term.send(ESC)
        term.wait_for("2 selected", absent="Editor")
        term.send(END)
        confirm_copy(term)
        term.wait_for("Copy finished · 2 copied")
        assert {f.name: f.read_text() for f in right.iterdir()} == {"A": "new A content", "B": "B content"}
        term.send(QUIT)


def local(binary, root):
    left, right, profile = (root / d for d in ("left", "right", "profile"))
    for directory in (left, right, profile):
        directory.mkdir()
    for name in "ABC":
        (left / name).write_bytes(name.encode())
    with launch(binary, left, right) as term:
        term.wait_panels()
        term.send(MARK_TWO + SHIFT_F5)
        term.wait_for("Copy current item")
        term.send(ESC)
        term.wait_for("2 selected", absent="Copy current item")
        term.send(SHIFT_F5)
        term.wait_for("Copy current item")
        term.send(b"2" + ENTER)
        term.wait_for("Copy finished · 1 copied")
        assert (left / "C2").read_bytes() == b"C"
        assert not list(right.iterdir())
        confirm_copy(term)
        term.wait_for("Copy finished · 2 copied")
        assert {f.name: f.read_bytes() for f in right.iterdir()} == {"A": b"A", "B": b"B"}
        term.send(SHIFT_DEL)
        term.wait_for("Delete 2 item(s)")
        term.send(ESC)
        term.wait_for("2 selected", absent="Permanently delete")
        term.send(SHIFT_DEL)
        term.wait_for("Delete 2 item(s)")
        term.send(b"y")
        term.wait_for("Delete finished · 2 deleted")
        assert {f.name for f in left.iterdir()} == {"C", "C2"}
        term.send(QUIT)
    (profile / "config.toml").write_text("use_trash = false\n")
    with launch(binary, left, right, env={"FARMA_HOME": str(profile)}) as term:
        term.wait_panels()
        term.send(HOME + DOWN + INSERT + SHIFT_F8)
        term.wait_for("Permanently delete")
        term.send(b"y")
        term.wait_for("Delete finished · 1 deleted")
        assert (left / "C").read_bytes() == b"C" and not (left / "C2").exists()
        term.send(QUIT)


def archive(binary, root):
    left, right = root / "archive", root / "extract"
    left.mkdir()
    right.mkdir()
    path = left / "fixture.zip"
    with zipfile.ZipFile(path, "w") as z:
        for name in "ABC":
            z.writestr(name, name.encode())
    with launch(binary, left, right) as term:
        term.wait_for("fixture.zip")
        term.send(HOME + DOWN + ENTER)
        term.wait_for("ZIP archive")
        term.send(MARK_TWO + SHIFT_F5)
        term.wait_for("Copy 1 item(s)")
        term.send(ENTER)
        term.wait_for("Copy finished · 1 copied")
        assert [f.name for f in right.iterdir()] == ["C"]
        term.send(END + SHIFT_F8)
        term.wait_for("Permanently remove 1 item(s)")
        term.send(ESC)
        term.wait_panels(absent="Delete from ZIP")
        with zipfile.ZipFile(path) as z:
            assert set(z.namelist()) == set("ABC")
        term.send(SHIFT_F8)
        term.wait_for("Permanently remove 1 item(s)")
        term.send(b"y")
        term.wait_for("ZIP finished")
        with zipfile.ZipFile(path) as z:
            assert {n: z.read(n) for n in z.namelist()} == {"A": b"A", "B": b"B"}
        term.send(QUIT)

    (right / "D").write_bytes(b"D")
    with launch(binary, right, left) as term:
        term.wait_panels()
        term.send(b"\t" + HOME + DOWN + ENTER)
        term.wait_for("ZIP archive")
        term.send(b"\t" + HOME + DOWN + INSERT + SHIFT_F5)
        term.wait_for("Add 1 item(s)")
        term.send(ENTER)
        term.wait_for("ZIP finished")
        with zipfile.ZipFile(path) as z:
            assert set(z.namelist()) == {"A", "B", "D"}
        term.send(QUIT)

    with tarfile.open(left / "readonly.tar", "w") as archive:
        archive.add(right / "C", arcname="C")
    with launch(binary, left, right) as term:
        term.wait_for("readonly.tar")
        term.send(END + ENTER)
        term.wait_for("Read-only archive")
        term.send(DOWN + SHIFT_F8)
        term.wait_for("The archive is read-only.")
        term.send(QUIT)


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-cursor-") as work:
        marked_save(binary, Path(work))
        local(binary, Path(work))
        archive(binary, Path(work))
    print("Cursor and selection copy, permanent deletion and ZIP member targeting passed.")

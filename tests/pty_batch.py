"""Real F11 batch rename. Only disposable panel roots are modified."""
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_docker import choose, ENTER, ESC, QUIT
from pty_smoke import DOWN, HOME, INSERT, launch

F2, F4, F6 = b"\x1bOQ", b"\x1bOS", b"\x1b[17~"
MARK_TWO = HOME + DOWN + INSERT * 2


def preview(term, count=2, keys=MARK_TWO, japanese=False):
    term.send(keys)
    label = "一括名前変更" if japanese else "Batch rename"
    choose(term, label, "org.farma.batch-rename")
    term.send(ENTER)
    term.wait_for(f"{label} · {count}")


def files(root, *names):
    root.mkdir()
    for name in names:
        (root / name).write_text(name)
    return root


def contents(root):
    return {p.name: p.read_text() for p in root.iterdir()}


def cases(exe, root):
    folder = files(root / "case", "Alpha.TXT", "Beta.TXT", "Cursor.TXT")
    before = contents(folder)
    with launch(exe, folder, root) as term:
        term.wait_panels()
        preview(term)
        term.wait_for("Beta.TXT → beta.txt")
        term.send(F6)
        term.wait_for("Alpha.TXT → alpha.TXT")
        term.send(F6)
        term.wait_for("Beta.TXT → Beta.txt")
        assert contents(folder) == before
        term.send(ESC)
        term.wait_for("2 selected", absent="Batch rename ·")
        assert contents(folder) == before
        preview(term, keys=HOME + DOWN * 3)
        term.send(F6 * 2 + F2)
        term.wait_for("Batch rename finished · 2 changed")
        assert contents(folder) == {"Alpha.txt": "Alpha.TXT", "Beta.txt": "Beta.TXT",
                                    "Cursor.TXT": "Cursor.TXT"}
        term.send(QUIT)


def swap(exe, root):
    folder = files(root / "swap", "A", "B", "C")
    with launch(exe, folder, root) as term:
        term.wait_panels()
        preview(term)
        term.send(F4 * 3)
        term.wait_for("B → A")
        term.send(F2)
        term.wait_for("Batch rename finished · 2 changed")
        assert contents(folder) == {"A": "B", "B": "A", "C": "C"}
        term.send(QUIT)


def conflict(exe, root, duplicate):
    folder = files(root / str(duplicate), "a-old", "a-old-old" if duplicate else "b-old", "z")
    before = contents(folder)
    with launch(exe, folder, root) as term:
        term.wait_panels()
        preview(term)
        term.send(F4 * 2 + b"-old")
        if not duplicate:
            (folder / "b").write_text("unmarked")
            before["b"] = "unmarked"
        term.send(F2)
        term.wait_for("Name conflict: " + ("a" if duplicate else "b"))
        assert contents(folder) == before
        term.send(QUIT)


def stale(exe, root):
    folder = files(root / "stale", "A", "B", "C")
    with launch(exe, folder, root) as term:
        term.wait_panels()
        preview(term)
        (folder / "new").write_text("different occupant")
        (folder / "new").replace(folder / "B")
        term.send(F2)
        term.wait_for("entry changed before rename")
        term.wait_for("0 changed · 0 skipped · 1 errors")
        assert contents(folder) == {"A": "A", "B": "different occupant", "C": "C"}
        term.send(QUIT)


def replacement(exe, root):
    folder = files(root / "literal", "old.old")
    with launch(exe, folder, root) as term:
        term.wait_panels()
        preview(term, 1, HOME + DOWN)
        term.send(F4 * 2 + b"old\t../")
        term.send(F2)
        term.wait_for("enter a single file or directory name")
        term.send(b"\x7f" * 3 + b"\x1b[200~" + "日本".encode() + b"\x1b[201~")
        term.wait_for("old.old → 日本.日本")
        term.send(F2)
        term.wait_for("Batch rename finished · 1 changed")
        assert contents(folder) == {"日本.日本": "old.old"}
        term.send(QUIT)


def archive(exe, root):
    folder = files(root / "archives")
    archive = folder / "only.zip"
    with zipfile.ZipFile(archive, "w") as z:
        z.writestr("ABC", "data")
    before = archive.read_bytes()
    with launch(exe, folder, root) as term:
        term.wait_panels()
        term.send(HOME + DOWN + ENTER)
        term.wait_for("ABC")
        choose(term, "Batch rename", "org.farma.batch-rename")
        term.send(ENTER)
        term.wait_for("Batch rename requires a local panel.")
        term.send(QUIT)
    assert archive.read_bytes() == before


def japanese(exe, root):
    folder = files(root / "language", "日本.txt")
    with patch.object(pty_smoke, "COLS", 54), launch(exe, folder, root, env={"LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("設定")
        preview(term, 1, HOME + DOWN, japanese=True)
        term.send(F4)
        term.wait_for("日本.txt → 日本.TXT")
        term.wait_for("F2 適用")
        term.send(ESC)
        term.wait_for("設定", absent="一括名前変更")
        term.send(QUIT)


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        cases(binary, base)
        swap(binary, base)
        conflict(binary, base, True)
        conflict(binary, base, False)
        stale(binary, base)
        replacement(binary, base)
        archive(binary, base)
        japanese(binary, base)
    print("Batch rename preview, marks, case, swap, collisions, stale input, paste, ZIP guard and Japanese passed.")

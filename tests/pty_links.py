"""Exercise Alt+F6 with actual inodes, symlink contents, marks, collisions and archives."""
from pathlib import Path
import os
import sys
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_editor import ENTER, ESC, F10
from pty_smoke import DOWN, END, HOME, INSERT, launch

LINKS, TYPE = b"\x1b[17;3~", b"\x1b[17~"


def links(binary, root):
    left, right = root / "left", root / "right"
    left.mkdir()
    right.mkdir()
    a, b, c = (left / n for n in ("a.txt", "b 雪.txt", "c.txt"))
    for source in (a, b, c):
        source.write_text(source.name)
    with launch(binary, left, right) as term:
        term.wait_panels()
        term.send(HOME + DOWN + INSERT * 2)
        term.wait_selected(c.name)
        term.send(LINKS)
        term.wait_for("Hard link")
        term.wait_for("2 selected items")
        term.send(ESC)
        term.wait_panels(absent="Create links")
        assert not list(right.iterdir())

        term.send(LINKS + ENTER)
        term.wait_for("Links finished · 2 created · 0 errors")
        assert os.path.samefile(right / a.name, a) and os.path.samefile(right / b.name, b)
        assert not (right / c.name).exists()

        # A collision on the first selected name must preserve its contents.
        (right / a.name).unlink()
        (right / a.name).write_text("existing independent destination")
        (right / b.name).unlink()
        term.send(LINKS + TYPE)
        term.wait_for("Symbolic link")
        term.send(ENTER)
        term.wait_for("Links finished · 1 created · 1 errors")
        assert (right / a.name).read_text() == "existing independent destination"
        assert not (right / a.name).is_symlink()
        assert os.readlink(right / b.name) == str(b.resolve())
        assert not (right / c.name).exists()
        term.send(F10)

    with launch(binary, left, right) as term:
        term.wait_panels()
        term.send(END + LINKS)
        term.wait_for("Hard link")
        term.send(TYPE + b"named alias" + ENTER)
        term.wait_for("Links finished · 1 created · 0 errors")
        assert os.readlink(right / "named alias") == str(c.resolve())
        term.send(LINKS)
        term.wait_for("Hard link")
        c.rename(left / "old-c")
        c.write_text("new occupant")
        term.send(b"stale" + ENTER)
        term.wait_for("Link source changed")
        assert not (right / "stale").exists()
        term.send(F10)


def folders_archives_and_language(binary, root):
    src, dst = root / "dirs", root / "out"
    src.mkdir()
    dst.mkdir()
    folder = src / "folder"
    folder.mkdir()
    with zipfile.ZipFile(src / "z.zip", "w") as arc:
        arc.writestr("member.txt", "untouched")
    with launch(binary, src, dst) as term:
        term.wait_panels()
        term.send(HOME + DOWN + LINKS)
        term.wait_for("Symbolic link")
        term.send(ENTER)
        term.wait_for("Links finished · 1 created · 0 errors")
        assert os.readlink(dst / "folder") == str(folder.resolve())
        term.send(END + ENTER)
        term.wait_for("member.txt")
        term.send(END + LINKS)
        term.wait_for("The archive is read-only.")
        term.send(b"\t" + END + LINKS)
        term.wait_for("Choose a local destination folder.")
        assert not (dst / "member.txt").exists()
        term.send(F10)
    with patch.object(pty_smoke, "COLS", 48), launch(binary, src, dst,
            env={"LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("設定")
        term.send(HOME + DOWN + LINKS)
        term.wait_for("リンクを作成")
        term.wait_for("シンボリックリンク")
        term.send(ESC)
        term.wait_for("設定", absent="リンクを作成")
        term.send(F10)


if __name__ == "__main__":
    executable = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-links-") as tmp:
        links(executable, Path(tmp))
        folders_archives_and_language(executable, Path(tmp))
    print("Hard and symbolic links, mark scope, cancellation, collisions, stale sources, archive boundaries and Japanese controls passed.")

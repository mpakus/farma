"""Exercise folder counts, filesystem capacity and directory-tree navigation in a PTY."""
import argparse
import os
from pathlib import Path
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_panel_viewer import panel_command
from pty_smoke import DOWN, HOME, launch

Q, INFO, TREE, TAB = b"\x11", b"\x0c", b"\x14", b"\t"
RIGHT, LEFT, ESC, ENTER, QUIT = b"\x1b[C", b"\x1b[D", b"\x1b", b"\r", b"\x1b[21~"


def folder_panels(binary, root, archive):
    left, right = root / "left", root / "right"
    left.mkdir()
    right.mkdir()
    (right / "passive-marker").touch()
    members = {"branch/deeper/inside": b"123", "branch/.hidden": b"12", "keep": b"x"}
    if archive:
        with zipfile.ZipFile(left / "fixture.zip", "w") as package:
            for name, data in members.items():
                package.writestr(name, data)
    else:
        for name, data in members.items():
            dest = left / name
            dest.parent.mkdir(exist_ok=True, parents=True)
            dest.write_bytes(data)
        (left / "branch/deeper/back").symlink_to(left)

    with launch(binary, left, right) as term:
        if archive:
            term.wait_for("fixture.zip")
            term.send(HOME + DOWN + ENTER)
        term.wait_for("branch")
        term.send(HOME + DOWN + DOWN + b" " + HOME + DOWN)
        term.wait_for("1 selected")
        term.send(Q + ESC)
        term.wait_for("Folder count cancelled")
        term.send(Q)
        term.wait_for("passive-marker")
        term.send(Q)
        term.wait_for("Files: 2 · Folders: 1 · Bytes: 5")
        term.send(INFO)
        stats = os.statvfs(left)
        term.wait_for(f"Capacity: {stats.f_blocks * (stats.f_frsize or stats.f_bsize)} bytes")
        term.wait_for("Available:")
        term.send(INFO)
        term.wait_for("passive-marker")
        term.wait_for("1 selected")
        term.send(TREE)
        term.wait_for("+ branch")
        term.send(DOWN + RIGHT)
        term.wait_for("+ deeper")
        term.send(LEFT)
        term.wait_for("+ branch", absent="+ deeper")
        term.send(ESC)
        term.wait_for("passive-marker", absent="Directory tree")
        term.wait_for("1 selected")
        term.send(TREE)
        term.wait_for("+ branch")
        term.send(DOWN + RIGHT)
        term.wait_for("+ deeper")
        term.send(DOWN + ENTER)
        term.wait_for("inside")
        term.send(TREE)
        term.wait_for("passive-marker", absent="Directory tree")
        term.send(QUIT)


def left_menu(binary, root):
    left, right = root / "left", root / "right"
    left.mkdir()
    right.mkdir()
    (right / "only-on-right").mkdir()
    with launch(binary, left, right) as term:
        term.wait_for("only-on-right")
        panel_command(term, "Directory tree")
        term.wait_screen("left tree for right file panel", lambda s: any(
            "+ only-on-right" in row[:70] for row in s.splitlines()))
        term.send(ESC)
        term.wait_for("only-on-right", absent="Directory tree")
        term.send(QUIT)


def japanese(binary, root):
    with patch.object(pty_smoke, "COLS", 66), launch(binary, root, root, env={"LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("左")
        term.send(INFO)
        term.wait_for("ファイルシステム情報")
        term.wait_for("利用可能")
        term.send(TREE)
        term.wait_for("フォルダーツリー")
        term.send(TAB + TREE + QUIT)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    binary = parser.parse_args().binary.resolve(strict=True)
    for archived in (False, True):
        with tempfile.TemporaryDirectory(prefix="farma-tree-") as temp:
            folder_panels(binary, Path(temp), archived)
    with tempfile.TemporaryDirectory() as temp:
        left_menu(binary, Path(temp))
        japanese(binary, Path(temp))
    print("Local and ZIP totals, cancellation, filesystem capacity, tree focus and open, preserved marks and Japanese controls passed.")

"""Exercise item 28 from a real terminal, including actual saved bytes and cancelled drafts."""
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_documents import F3, F12, choose
from pty_editor import CTRL_R, CTRL_Z, CTRL_Y, ENTER, ESC, F2, F4, F10
from pty_smoke import DOWN, HOME, launch

F6, F7 = b"\x1b[17~", b"\x1b[18~"
SHIFT_F4, SHIFT_F2 = b"\x1b[1;2S", b"\x1b[1;2Q"
CTRL_G = b"\x07"
ENV = {"FARMA_HIGHLIGHTER": "", "FARMA_LSP": ""}


def viewer(binary, root):
    path = root / "encoded.txt"
    content = ("longword " * 24 + "wrapped-tail\r\n" + "second 雪 line\n")
    data = b"\xff\xfe" + content.encode("utf-16-le")
    path.write_bytes(data)
    offset = data.index("雪".encode("utf-16-le"))
    with launch(binary, root, root, env=ENV) as term:
        term.wait_panels()
        term.send(HOME + DOWN + F3)
        term.wait_for("Text viewer", absent="wrapped-tail")
        term.send(F2)
        term.wait_for("wrapped-tail")
        term.send(SHIFT_F2)
        term.wait_for("Word wrap")
        term.send(F7 + F4)
        term.wait_for("Find bytes")
        term.send(b"EA 96" + ENTER)
        term.wait_for(f"Match at byte {offset} ")
        term.send(b"\x1bb")
        term.wait_for("Bookmark number")
        term.send(b"3" + ENTER)
        term.wait_for(f"Bookmark 3 set at byte {offset}")
        term.send(HOME + b"\x1bj")
        term.wait_for("Bookmark number")
        term.send(b"3" + ENTER)
        term.wait_screen("bookmark recalled", lambda s: "Bookmark number" not in s and
                         f"Byte {offset} " in s)
        term.send(F6)
        term.wait_for("Editor")
        term.send(b"X" + F2)
        term.wait_for("Saved")
        assert path.read_bytes() == data[:offset] + b"X\x00" + data[offset:]
        choose(term, F12, "Open screens", "Viewer")
        term.wait_screen("resumed viewer reads the saved inode", lambda s:
                         "3Close viewer" in s and "Open screens" not in s and "second X雪 line" in s)
        # Reopening a clean parked editor must reflect changes seen in the viewer.
        path.write_bytes(b"\xff\xfe" + "externally changed file".encode("utf-16-le"))
        term.send(HOME)
        term.wait_for("externally changed file")
        term.send(F6)
        term.wait_screen("editor reopened with the new bytes", lambda s:
                         "10Close editor" in s and "externally changed file" in s)
        term.send(F10)
        term.wait_panels(absent="Editor")
        term.send(F10)


def advanced_editor(binary, root):
    path = root / "notes.txt"
    path.write_bytes(b"row11\r\nrow22\nend\r")
    with launch(binary, root, root, env=ENV) as term:
        term.wait_panels()
        term.send(HOME + DOWN + F4)
        term.wait_for("row22")
        term.send(CTRL_G)
        term.wait_for("Go to line")
        term.send(b"2:4" + ENTER + b"X" + F2)
        term.wait_for("Saved")
        assert path.read_bytes() == b"row11\r\nrowX22\nend\r"
        term.send(CTRL_R)
        term.wait_for("Replace text")
        term.send(F6 + b"rowX?([0-9]+)" + ENTER)
        term.wait_for("Replacement")
        term.send(b"item-$1" + F6)
        term.wait_for("Replacements: 2")
        term.send(CTRL_Z)
        term.wait_for("rowX22", absent="item-22")
        term.send(CTRL_Y)
        term.wait_for("item-22")
        term.send(SHIFT_F2)
        term.wait_for("Save As")
        term.send(F6 + ENTER)
        term.wait_for("Saved", absent="Save As")
        assert path.read_bytes() == b"item-11\nitem-22\nend\n"
        term.send(F10)
        term.wait_panels(absent="Editor")
        term.send(F10)


def columns(binary, root):
    path = root / "columns"
    path.write_text("ABcd\nEFgh\n")
    with launch(binary, root, root, env=ENV) as term:
        term.wait_panels()
        term.send(HOME + DOWN + F4)
        term.wait_for("EFgh")
        term.send(b"\x1b[1;4C" * 2 + b"\x1b[1;4B" + b"\x18" + F2)
        term.wait_for("Saved")
        assert path.read_text() == "cd\ngh\n"
        term.send(CTRL_Z)
        term.wait_for("ABcd")
        term.send(CTRL_Y)
        term.wait_for("cd", absent="ABcd")
        term.send(CTRL_G)
        term.wait_for("Go to line")
        term.send(b"1:1" + ENTER + b"\x16" + F2)
        term.wait_screen("both rectangular rows restored", lambda s: "ABcd" in s and "EFgh" in s and "Saved" in s)
        assert path.read_text() == "ABcd\nEFgh\n"
        term.send(F10)
        term.wait_panels(absent="Editor")
        term.send(F10)


def named(binary, root):
    path = root / "new name.txt"
    with launch(binary, root, root, env=ENV) as term:
        term.wait_panels()
        term.send(SHIFT_F4)
        term.wait_for("Open or create file")
        term.send(b"unused" + ESC)
        term.wait_panels(absent="Open or create file")
        assert not (root / "unused").exists()
        term.send(SHIFT_F4 + path.name.encode() + ENTER)
        term.wait_for("Editor")
        assert not path.exists()
        term.send(b"draft")
        term.wait_for("draft")
        path.write_text("created by someone else")
        term.send(F2)
        term.wait_for("Save failed")
        assert path.read_text() == "created by someone else"
        term.send(ESC)
        term.wait_for("Unsaved changes")
        term.send(b"n")
        term.wait_panels(absent="Editor")
        term.send(SHIFT_F4 + b"empty.txt" + ENTER)
        term.wait_for("Editor")
        term.send(F2)
        term.wait_for("Saved")
        assert (root / "empty.txt").read_bytes() == b""
        term.send(F10)
        term.wait_panels(absent="Editor")
        term.send(F10)


def archive_and_language(binary, root):
    with zipfile.ZipFile(root / "sample.zip", "w") as arc:
        arc.writestr("note.txt", "member content")
    with launch(binary, root, root, env=ENV) as term:
        term.wait_panels()
        term.send(HOME + DOWN + ENTER)
        term.wait_for("note.txt")
        term.send(HOME + DOWN + F3)
        term.wait_for("member content")
        term.send(F6)
        term.wait_for("Use F5 to extract before editing.")
        term.send(F3 + F10)
    with patch.object(pty_smoke, "COLS", 48), launch(binary, root, root,
                env={**ENV, "LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("設定")
        term.send(SHIFT_F4)
        term.wait_for("ファイルを開く・作成")
        term.send("日本語.txt".encode() + ENTER)
        term.wait_for("エディター")
        term.send(CTRL_G)
        term.wait_for("指定行へ移動")
        term.send(ESC)
        term.wait_for("エディター", absent="指定行へ移動")
        term.send(F10)
        term.wait_for("設定")
        term.send(F10)
        assert not (root / "日本語.txt").exists()


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    for case in (viewer, advanced_editor, columns, named, archive_and_language):
        with tempfile.TemporaryDirectory(prefix="farma-documents-") as tmp:
            case(binary, Path(tmp))
    print("Viewer wrap, bookmarks, hex search, F6 handoff, regex, go-to-line, blocks, named drafts and line endings passed.")

"""Exercise F3 decoding, byte navigation and F4 encoding conversion in a real PTY."""

import argparse
import codecs
from pathlib import Path
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_editor import CTRL_Z, ENTER, ESC, F2, F4, F10
from pty_panel_viewer import F3, F7, GOTO, NEXT, PREVIOUS
from pty_smoke import DOWN, HOME, INSERT, launch


SHIFT_F8, SHIFT_F2, F8 = b"\x1b[19;2~", b"\x1b[1;2Q", b"\x1b[19~"
ENV = {"FARMA_HIGHLIGHTER": "", "FARMA_LSP": ""}


def picker(term):
    return term.wait_screen("encoding choices", lambda s: "Windows-1251" in s
                            and "CP866" in s and "UTF-16BE + BOM" in s)


def choose(term, index):
    picker(term)
    term.send(HOME + DOWN * index + ENTER)


def search(term, word):
    term.send(F7)
    term.wait_for("Find text")
    term.send(word.encode() + ENTER)


def match(term, offset, text):
    term.wait_screen(f"match at byte {offset}", lambda s: (
        f"Match at byte {offset} of " in s and text in s))


def viewer(binary, root):
    left = root / "viewer"
    left.mkdir()
    path, marked = left / "a.log", left / "z.txt"
    marked.write_text("marked file\n")
    title, word = "Начало", "Искать"
    first = 65533  # F7's first 64 KiB read ends inside this encoded word.
    prefix = (title + "\r\n").encode("cp1251")
    padding = first - len(prefix)
    data = prefix + b"   \n" * (padding // 4) + b"\n" * (padding % 4)
    word_bytes = word.encode("cp1251")
    data += word_bytes + b"-first\r\n"
    second = len(data)
    data += word_bytes + b"-second\n"
    path.write_bytes(data)
    with launch(binary, left, root, env=ENV) as term:
        term.wait_for(marked.name)
        term.send(HOME + DOWN * 2 + INSERT + HOME + DOWN + F3)
        term.wait_for("Hex viewer")
        term.send(SHIFT_F8)
        choose(term, 5)
        term.wait_for(prefix[:-2].decode("cp866"), absent="UTF-16BE + BOM")
        term.send(SHIFT_F8)
        choose(term, 4)
        term.wait_for(title, absent="UTF-16BE + BOM")
        term.send(SHIFT_F8)
        picker(term)
        term.send(HOME + ESC)
        term.wait_for(title, absent="UTF-16BE + BOM")
        search(term, word)
        match(term, first, word + "-first")
        term.send(NEXT)
        match(term, second, word + "-second")
        term.send(PREVIOUS)
        match(term, first, word + "-first")
        term.send(F4)
        match(term, first, "Hex viewer")
        term.send(F4)
        match(term, first, word + "-first")
        term.send(F3)
        term.wait_panels(absent="Text viewer")
        term.send(F10)
    assert path.read_bytes() == data
    assert marked.read_text() == "marked file\n"


def archive_view(binary, root):
    left = root / "archive"
    left.mkdir()
    path = left / "source.zip"
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("member.txt", "Архив\r\n".encode("cp866"))
    data = path.read_bytes()
    with launch(binary, left, root, env=ENV) as term:
        term.wait_for(path.name)
        term.send(HOME + DOWN + ENTER)
        term.wait_for("member.txt")
        term.send(HOME + DOWN + F3)
        term.wait_for("Hex viewer")
        term.send(SHIFT_F8)
        choose(term, 5)
        term.wait_for("Архив", absent="UTF-16BE + BOM")
        term.send(F3)
        term.wait_panels(absent="Text viewer")
        term.send(F4)
        term.wait_for("Use F5 to extract before editing.")
        term.send(F10)
    assert path.read_bytes() == data


def utf16_view(binary, root, codec, bom):
    left = root / codec
    left.mkdir()
    path = left / "wide.txt"
    # U+010A has a 0x0A byte and a surrogate pair spans the first text-row boundary.
    line = "Ċ" + "a" * 509 + "🌍" + "b"
    text = line + "\r\nЯпонский 日本\n"
    data = bom + text.encode(codec)
    path.write_bytes(data)
    target = data.index("日本".encode(codec))
    with launch(binary, left, root, env=ENV) as term:
        term.wait_for(path.name)
        term.send(HOME + DOWN + F3)
        term.wait_for("Японский 日本")
        search(term, "日本")
        match(term, target, "Японский 日本")
        term.send(F4)
        match(term, target, "Hex viewer")
        term.send(GOTO)
        term.wait_for("Go to byte")
        term.send(str(target + 1).encode() + ENTER)
        term.wait_for(f"Byte {target + 1} of ")
        term.send(F4)
        term.wait_screen("unaligned byte in UTF-16 text", lambda s: (
            f"Byte {target + 1} of " in s and "Японский 日本" in s))
        term.send(F3)
        term.wait_panels(absent="Text viewer")
        term.send(F10)
    assert path.read_bytes() == data


def save_as(term, index, path="", cancel=False):
    term.send(SHIFT_F2)
    term.wait_for("Save As")
    term.send(path.encode() + F8)
    choose(term, index)
    term.wait_screen("output encoding selected", lambda s: "Save As" in s
                     and not all(name in s for name in ("Windows-1251", "CP866", "UTF-16BE + BOM")))
    term.send(ESC if cancel else ENTER)


def viewer_handoff(binary, root):
    from pty_documents import F12, choose as switch
    left = root / "handoff"
    left.mkdir()
    path = left / "notes.txt"
    data = "Привет мир".encode("cp1251")
    path.write_bytes(data)
    with launch(binary, left, root, env=ENV) as term:
        term.wait_for(path.name)
        term.send(HOME + DOWN + b"\x11")
        term.wait_for("Привет мир")
        term.send(b"\x11")
        term.wait_panels(absent="Привет мир")
        term.send(F3)
        term.wait_for("Hex viewer")
        term.send(GOTO)
        term.wait_for("Go to byte")
        term.send(b"2" + ENTER)
        term.wait_for("Byte 2 of ")
        term.send(b"\x1b[17~")
        screen = term.wait_for("Ln 1, Col 3")
        assert "Привет мир" in screen
        switch(term, F12, "Open screens", "Viewer")
        term.wait_for("Hex viewer", absent="Open screens")
        term.send(SHIFT_F8)
        choose(term, 5)
        term.wait_for(data.decode("cp866"), absent="UTF-16BE + BOM")
        term.send(b"\x1b[17~")
        screen = term.wait_for("Ln 1, Col 3")
        assert data.decode("cp866") in screen
        term.send(ESC)
        term.wait_panels(absent="Ln 1")
        term.send(F10)
    assert path.read_bytes() == data


def automatic_editor(binary, root):
    left = root / "auto"
    left.mkdir()
    path = left / "notes.txt"
    path.touch()
    with launch(binary, left, root, env=ENV) as term:
        for codec, bom, label, text in [
            ("utf-8", b"", "UTF-8", ""),
            ("utf-8", b"", "UTF-8", "日本語"),
            ("utf-8", codecs.BOM_UTF8, "UTF-8 + BOM", "Été"),
            ("utf-16le", b"", "UTF-16LE", "Привет мир"),
            ("utf-16be", b"", "UTF-16BE", "Hello world"),
            ("utf-16be", codecs.BOM_UTF16_BE, "UTF-16BE + BOM", "日本語"),
            ("cp866", b"", "CP866", "Архив"),
            ("cp1252", b"", "Windows-1252", "Café déjà vu — naïve"),
        ]:
            data = (text + "\r\n" if text else "").encode(codec)
            path.write_bytes(bom + data)
            term.wait_for(path.name)
            term.send(HOME + DOWN + F4)
            screen = term.wait_for("Ln 1, Col 1", absent="Select source encoding")
            assert label in screen.splitlines()[0] and text in screen, screen
            term.send(b"!" + F2)
            term.wait_for("Saved")
            assert path.read_bytes() == bom + "!".encode(codec) + data
            term.send(ESC)
            term.wait_panels(absent="Ln 1")
        path.write_bytes(b"binary\x00")
        term.send(HOME + DOWN + F4)
        term.wait_for("unsupported control characters", absent="UTF-16BE + BOM")
        term.send(F10)
    assert path.read_bytes() == b"binary\x00"


def editor(binary, root):
    left = root / "editor"
    left.mkdir()
    source, sibling, copy = left / "a.txt", left / "z.txt", left / "converted.txt"
    text = "Старый\r\nВторой\nКонец"
    source.write_bytes(text.encode("cp1251"))
    sibling.write_bytes(b"retain\n")
    with launch(binary, left, root, env=ENV) as term:
        term.wait_for(sibling.name)
        term.send(HOME + DOWN * 2 + INSERT + HOME + DOWN + F4)
        screen = term.wait_for("Старый", absent="UTF-16BE + BOM")
        assert "Windows-1251" in screen.splitlines()[0]
        term.send(SHIFT_F8)
        picker(term)
        term.send(ESC)
        term.wait_for("Старый", absent="UTF-16BE + BOM")
        term.send(SHIFT_F8)
        choose(term, 0)
        screen = term.wait_for("Reload failed", absent="UTF-16BE + BOM")
        assert "Старый" in screen
        term.send(SHIFT_F8)
        choose(term, 5)
        term.wait_for(text.splitlines()[0].encode("cp1251").decode("cp866"))
        term.send(SHIFT_F8)
        choose(term, 4)
        term.wait_for("Старый", absent="UTF-16BE + BOM")
        term.send(HOME + b"!" + F2)
        term.wait_for("Saved")
        text = "!" + text
        assert source.read_bytes() == text.encode("cp1251")
        save_as(term, 3, "unused.txt", cancel=True)
        term.wait_for("Старый", absent="Save As")
        assert not (left / "unused.txt").exists()

        save_as(term, 0, sibling.name)
        term.wait_for("Save As failed")
        assert sibling.read_bytes() == b"retain\n"
        save_as(term, 0, copy.name)
        term.wait_for("Saved", absent="Save As")
        assert copy.read_bytes() == text.encode()
        assert source.read_bytes() == text.encode("cp1251")
        for index, encoding, bom in [(4, "cp1251", b""), (1, "utf-8", codecs.BOM_UTF8),
                                      (2, "utf-16le", codecs.BOM_UTF16_LE),
                                      (7, "utf-16be", b""), (5, "cp866", b"")]:
            save_as(term, index)
            term.wait_for("Saved", absent="Save As")
            assert copy.read_bytes() == bom + text.encode(encoding), encoding

        term.send(HOME + "🐈".encode())
        term.wait_for("🐈")
        term.send(SHIFT_F8)
        term.wait_for("Save changes before reopening")
        save_as(term, 4, "lossy.txt")
        term.wait_for("cannot be represented in Windows-1251")
        assert not (left / "lossy.txt").exists()
        save_as(term, 4)
        term.wait_for("cannot be represented in Windows-1251", absent="New path")
        term.send(F2)
        term.wait_for("cannot be represented in CP866")
        assert copy.read_bytes() == text.encode("cp866")
        term.send(CTRL_Z + ESC)
        term.wait_panels(absent="Editor")
        term.send(F10)
    assert sibling.read_bytes() == b"retain\n"


def narrow_japanese(binary, root):
    left = root / "japanese"
    left.mkdir()
    (left / "jp.txt").write_bytes("Привет".encode("cp1251"))
    with patch.object(pty_smoke, "COLS", 48), launch(
        binary, left, root, env={**ENV, "LC_ALL": "ja_JP.UTF-8"}
    ) as term:
        term.wait_for("jp.txt")
        term.send(HOME + DOWN + F4)
        screen = term.wait_for("Привет", absent="UTF-16BE + BOM")
        assert "Windows-1251" in screen.splitlines()[0]
        term.send(SHIFT_F8)
        choose(term, 5)
        term.wait_for("Привет".encode("cp1251").decode("cp866"), absent="UTF-16BE + BOM")
        term.send(SHIFT_F8)
        rows = picker(term).splitlines()
        # The English identifier is inside the list; use its ASCII cells to click the row.
        row = next(i for i, line in enumerate(rows, 1) if i > 1 and "Windows-1251" in line)
        term.send(f"\x1b[<0;21;{row}M\x1b[<0;21;{row}m".encode())
        term.wait_for("Привет", absent="UTF-16BE + BOM")
        term.send(ESC)
        term.wait_for("jp.txt", absent="Привет")
        term.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", type=Path, default=Path("target/debug/farma"))
    binary = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-encoding-") as directory:
        root = Path(directory)
        viewer(binary, root)
        archive_view(binary, root)
        utf16_view(binary, root, "utf-16le", codecs.BOM_UTF16_LE)
        utf16_view(binary, root, "utf-16be", codecs.BOM_UTF16_BE)
        viewer_handoff(binary, root)
        automatic_editor(binary, root)
        editor(binary, root)
        narrow_japanese(binary, root)
    print("F3 source encodings, byte offsets and archive members; F4 automatic detection, reopening, conversion, safe saves and Japanese picker passed.")

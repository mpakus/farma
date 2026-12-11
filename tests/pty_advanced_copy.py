"""Check F5 source masks, per-target mtime decisions, raw paths, validation and cancellation."""
import os
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch

import pty_smoke
from pty_panel_viewer import ENTER, ESC, F10, panel_command
from pty_smoke import DOWN, F5, HOME, INSERT, launch

F6, F7, F8 = b"\x1b[17~", b"\x1b[18~", b"\x1b[19~"
CLEAR = b"\x15"
STAMP = 1_700_000_000_123_456_789


def put(path, text, delta=0):
    path.write_text(text)
    os.utime(path, ns=(STAMP + delta, STAMP + delta))


def options(term):
    term.send(F5)
    term.wait_for("Copy selection")
    term.send(F6 + F8)
    term.wait_for("Separate folders")
    term.wait_for("Only newer files")


def multiple(binary, root):
    src, first, second = [root / name for name in ("src", "first,dir", "other;dir")]
    for folder in (src, first, second):
        folder.mkdir()
    for name in ("a.rs", "b.rs", "c.rs", "d.tmp"):
        put(src / name, name)
    put(first / "a.rs", "equal")
    put(second / "a.rs", "old", -1_000_000_000)
    put(second / "b.rs", "newer", 1_000_000_000)
    with launch(binary, src, first) as term:
        term.wait_panels()
        panel_command(term, "Filter")
        term.wait_for("File masks:")
        term.send(b"*.rs" + ENTER)
        term.wait_for("[*.rs]", absent="File masks:")
        term.send(HOME + DOWN + INSERT + INSERT)
        term.wait_selected("c.rs")
        term.wait_for("2 selected")
        options(term)
        term.wait_for("Copy filter: *.rs")
        term.send(b';"../other;dir"' + ESC)
        term.wait_panels(absent="Copy selection")
        assert not (first / "b.rs").exists() and (second / "a.rs").read_text() == "old"
        options(term)
        # The default contains a comma, and relative names resolve from the active panel.
        term.send(b';"../other;dir' + ENTER)
        term.wait_for("Use double quotes")
        term.send(b'"' + ENTER)
        term.wait_for("Copy finished · 2 copied · 2 skipped · 0 errors")
        assert (first / "a.rs").read_text() == "equal"
        assert (first / "b.rs").read_text() == "b.rs"
        assert (second / "a.rs").read_text() == "a.rs"
        assert (second / "b.rs").read_text() == "newer"
        assert not any((folder / name).exists() for folder in (first, second) for name in ("c.rs", "d.tmp"))
        options(term)
        term.send(b';"../other;dir"' + ENTER)
        term.wait_for("Copy finished · 0 copied · 4 skipped · 0 errors")
        term.send(F10)


def recursive(binary, root):
    src, dst = root / "tree-source", root / "tree-destination"
    nested = src / "tree" / "nested"
    nested.mkdir(parents=True)
    dst.mkdir()
    for name in ("alpha.txt", "beta.dat", "skip.txt"):
        (nested / name).write_text(name)
    with launch(binary, src, dst) as term:
        term.wait_panels()
        term.send(HOME + DOWN + F5)
        term.wait_for("Copy selection")
        term.send(F7)
        term.wait_for("File masks:")
        term.send(b"a|b|c" + ENTER)
        term.wait_for("Use only one |")
        term.send(CLEAR + b"*.txt|skip*" + ENTER)
        term.wait_for("Copy finished")
        assert [p.name for p in (dst / "tree/nested").iterdir()] == ["alpha.txt"]
        term.send(F10)


def cancel_conflict(binary, root):
    src, dst = root / "cancel-src", root / "cancel-dst"
    src.mkdir()
    dst.mkdir()
    (src / "file").write_text("source")
    (dst / "file").write_text("original")
    with launch(binary, src, dst) as term:
        term.wait_panels()
        term.send(HOME + DOWN + F5 + ENTER)
        term.wait_for("Destination exists")
        (dst / "file").rename(dst / "original")
        (dst / "file").write_text("replacement")
        term.send(b"o")
        term.wait_for("1 errors")
        assert (dst / "file").read_text() == "replacement"
        term.send(F5 + ENTER)
        term.wait_for("Destination exists")
        term.send(ESC)
        term.wait_for("Copy cancelled")
        assert (dst / "file").read_text() == "replacement"
        term.send(F10)


def japanese_and_raw_path(binary, root):
    # macOS APFS requires valid UTF-8 names; Linux can carry raw Unix bytes.
    raw_name = "日本語,先" if sys.platform == "darwin" else os.fsdecode(b"raw-\xff")
    src, dst = root / "jp-src", root / raw_name
    src.mkdir()
    dst.mkdir()
    put(src / "雪.txt", "雪")
    with patch.object(pty_smoke, "COLS", 48), launch(binary, src, dst,
            env={"LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("雪.txt")
        term.send(HOME + DOWN + F5)
        term.wait_for("フィルター")
        term.send(F6 + F7)
        term.wait_for("新しいファイルのみ")
        term.send("雪.*".encode() + ENTER)
        term.wait_screen("Japanese copy to a raw-byte directory", lambda _: (dst / "雪.txt").exists())
        assert (dst / "雪.txt").read_text() == "雪"
        term.send(F10)


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-copy-options-") as tmp:
        for case in (multiple, recursive, cancel_conflict, japanese_and_raw_path):
            case(binary, Path(tmp))
    print("Filtered F5, newer-only, quoted destinations, recursive masks, cancellation and Japanese controls passed.")

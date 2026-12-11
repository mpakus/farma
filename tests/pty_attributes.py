"""Check selected Unix permissions and timestamps on disk through the real attributes dialog."""
from datetime import datetime, timezone
import os
from pathlib import Path
import stat
import sys
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_smoke import DOWN, HOME, INSERT, launch

ATTR, NEXT, ENTER, ESC, QUIT = b"\x01", b"\x1b[17~", b"\r", b"\x1b", b"\x1b[21~"
MARK_TWO = HOME + DOWN + INSERT + INSERT


def mode(path):
    return stat.S_IMODE(path.stat().st_mode)


def selected(binary, root):
    left, right = root / "left", root / "right"
    left.mkdir()
    right.mkdir()
    a, b, c = [left / name for name in "ABC"]
    old_atime = 1_690_000_000_123_456_789
    old_mtime = 1_700_000_000_123_456_789
    for path, permissions in ((a, 0), (b, 0o200), (c, 0o600)):
        path.write_bytes(path.name.encode())
        path.chmod(permissions)
        os.utime(path, ns=(old_atime, old_mtime))
    stamp = int(datetime(2024, 2, 29, 12, 34, 56, tzinfo=timezone.utc).timestamp())
    with launch(binary, left, right) as term:
        term.wait_panels()
        term.send(MARK_TWO + ATTR)
        term.wait_for("Next field")
        term.wait_for("Mixed values")
        term.send(b"640" + NEXT + b"2023-02-29 12:34:56" + ENTER)
        term.wait_for("Enter a valid UTC date")
        assert [mode(p) for p in (a, b, c)] == [0, 0o200, 0o600]
        term.send(b"\x15" + b"2024-02-29 12:34:56" + ENTER)
        term.wait_for("2 changed")
        for path in (a, b):
            assert mode(path) == 0o640 and path.stat().st_mtime_ns == stamp * 10**9
            assert path.stat().st_atime_ns == old_atime
        assert mode(c) == 0o600 and c.stat().st_mtime_ns == old_mtime
        term.send(ATTR)
        term.wait_for("Next field")
        term.send(b"777" + NEXT + NEXT + b"2010-05-10 02:03:04" + ESC)
        term.wait_for("2 selected", absent="Next field")
        assert mode(a) == 0o640 and a.stat().st_atime_ns == old_atime
        # Retarget one selected pathname while the attributes dialog is open.
        term.send(ATTR)
        term.wait_for("Next field")
        a.rename(right / "original")
        a.write_text("replacement")
        a.chmod(0o444)
        term.send(b"600" + NEXT + NEXT + b"2010-05-10 02:03:04" + ENTER)
        term.wait_for("1 changed")
        term.wait_for("1 errors")
        assert a.read_text() == "replacement" and mode(a) == 0o444
        assert mode(right / "original") == 0o640 and mode(b) == 0o600
        expected = int(datetime(2010, 5, 10, 2, 3, 4, tzinfo=timezone.utc).timestamp())
        assert b.stat().st_atime_ns == expected * 10**9 and b.stat().st_mtime_ns == stamp * 10**9
        term.send(QUIT)


def zip_and_japanese(binary, root):
    jp = root / "jp"
    jp.mkdir()
    archive = jp / "fixture.zip"
    with zipfile.ZipFile(archive, "w") as out:
        out.writestr("entry", "unchanged")
    original = archive.read_bytes()
    with launch(binary, jp, root) as term:
        term.wait_panels()
        term.send(HOME + DOWN + ENTER)
        term.wait_for("ZIP archive")
        term.send(HOME + DOWN + ATTR)
        term.wait_for("The archive is read-only.")
        assert archive.read_bytes() == original
        term.send(QUIT)
    with patch.object(pty_smoke, "COLS", 48), launch(binary, jp, root, env={"LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("設定")
        term.send(HOME + DOWN + ATTR)
        term.wait_for("ファイル属性")
        term.wait_for("アクセス権")
        term.send(NEXT + b"2001-09-09 01:46:40" + ENTER)
        term.wait_screen("Japanese timestamp applied", lambda s: "アクセス権" not in s
                         and archive.stat().st_mtime_ns == 10**18)
        term.send(QUIT)


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-attributes-") as temp:
        selected(binary, Path(temp))
        zip_and_japanese(binary, Path(temp))
    print("Permission and UTC timestamp edits, unchanged fields, cancellation, stale targets, archive rejection and Japanese controls passed.")

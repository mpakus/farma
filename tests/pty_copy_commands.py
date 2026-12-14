"""Exercise copy collision policy and Apply command through terminal dispatch."""
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_smoke import DOWN, END, HOME, INSERT, confirm_copy, launch

ENTER, ESC, QUIT, APPLY = b"\r", b"\x1b", b"\x1b[21~", b"\x07"
MARK_TWO = HOME + DOWN + INSERT + INSERT
FILES_APPLY = b"\x1b[20~\x1b[C" + DOWN * 14 + ENTER


def collisions(binary, root):
    src, dst = root / "src", root / "dst"
    src.mkdir()
    dst.mkdir()
    names = ("a.txt", "b.txt", "c.txt")
    for name in names:
        (src / name).write_bytes(b"\0" + name.encode())
    (dst / "a (1).txt").write_bytes(b"taken")
    for action in (b"a", b"s", b"r", b"o"):
        for name in names[:2]:
            (dst / name).write_bytes(b"prefix")
            (dst / name).chmod(0o600)
        with launch(binary, src, dst) as term:
            term.wait_panels()
            term.send(MARK_TWO)
            term.wait_selected(names[2])
            confirm_copy(term)
            term.wait_for("This file only")
            term.send(b"m")
            term.wait_for("All file conflicts")
            term.send(action)
            term.wait_for("Copy finished · 0 copied · 2 skipped" if action == b"s" else "Copy finished · 2 copied")
            assert not (dst / names[2]).exists()
            for name in names[:2]:
                data = (src / name).read_bytes()
                expected = {b"a": b"prefix" + data, b"o": data}.get(action, b"prefix")
                assert (dst / name).read_bytes() == expected
                if action == b"a":
                    assert (dst / name).stat().st_mode & 0o777 == 0o600
            if action == b"r":
                assert (dst / "a (1).txt").read_bytes() == b"taken"
                assert (dst / "a (2).txt").read_bytes() == b"\0a.txt"
                assert (dst / "b (1).txt").read_bytes() == b"\0b.txt"
            term.send(HOME + DOWN)
            confirm_copy(term)
            term.wait_for("This file only")
            term.send(ESC)
            term.wait_for("Copy cancelled")
            term.send(QUIT)

    with launch(binary, src, dst) as term:
        term.wait_panels()
        term.send(MARK_TWO)
        confirm_copy(term)
        term.wait_for("Destination exists")
        term.send(b"r")
        term.wait_for("New name")
        term.send("second 雪.txt".encode() + ENTER)
        term.wait_for("Destination exists", absent="New name")
        term.send(ESC)
        term.wait_for("Copy cancelled · 1 copied")
        assert (dst / "second 雪.txt").read_bytes() == b"\0a.txt"
        assert (dst / "a.txt").read_bytes() == b"\0a.txt"
        term.send(QUIT)

    for answer in (b"../escape", b"a (1).txt", None):
        with launch(binary, src, dst) as term:
            term.wait_panels()
            term.send(HOME + DOWN)
            confirm_copy(term)
            term.wait_for("Destination exists")
            if answer is None:
                (dst / "a.txt").rename(dst / "previous")
                (dst / "a.txt").write_bytes(b"replacement")
                term.send(b"a")
            else:
                term.send(b"r" + answer + ENTER)
            term.wait_for("1 errors")
            assert not (root / "escape").exists()
            assert (dst / "a (1).txt").read_bytes() == b"taken"
            assert (dst / "a.txt").read_bytes() == (b"replacement" if answer is None else b"\0a.txt")
            term.send(QUIT)

    # Approval for regular files cannot silently replace a symlink.
    (dst / "b.txt").unlink()
    (dst / "b.txt").symlink_to("a (1).txt")
    with launch(binary, src, dst) as term:
        term.wait_panels()
        term.send(MARK_TWO)
        confirm_copy(term)
        term.wait_for("This file only")
        term.send(b"mo")
        term.wait_for("Replace the existing destination?", absent="Append")
        term.send(ESC)
        term.wait_for("Copy cancelled · 1 copied")
        assert (dst / "b.txt").is_symlink()
        assert (dst / "a (1).txt").read_bytes() == b"taken"
        term.send(HOME + DOWN)
        confirm_copy(term)
        term.wait_for("This file only")
        term.send(b"r")
        term.wait_for("New name")
        term.send(ESC)
        term.wait_for("Copy cancelled · 0 copied")
        term.send(QUIT)


def commands(binary, root):
    src, dst = root / "commands", root / "output"
    src.mkdir()
    dst.mkdir()
    names = ("a$(touch BAD).txt", "b' 雪.rs", "c.txt")
    for name in names:
        (src / name).touch()
    log = dst / "log"
    env = {"LOG": str(log)}
    with launch(binary, src, dst, env=env) as term:
        term.wait_panels()
        term.send(MARK_TWO + APPLY)
        term.wait_for("Run once per entry (2)")
        term.send(b"printf '%s/%s/%s\\n' !.! !` !?Value?ok! >> \"$LOG\"; test !` = rs" + ENTER)
        term.wait_for("Command parameter")
        term.send(b"; touch BAD" + ENTER)
        screen = term.wait_for("Commands finished · 1 succeeded · 1 failed")
        assert "exit status: 1" in screen and names[0] in screen
        assert log.read_text().splitlines() == [f"{name}/{suffix}/ok; touch BAD" for name, suffix in zip(names, ["txt", "rs"])]
        assert not (src / "BAD").exists()
        term.send(QUIT)

    with launch(binary, src, dst, env=env) as term:
        term.wait_panels()
        term.send(MARK_TWO + APPLY)
        term.wait_for("Apply command")
        log.unlink()
        term.send(b'echo !.! >> "$LOG"; echo started !.!; sleep 30' + ENTER)
        term.wait_for("started " + names[0], absent="Apply command")
        term.send(ESC)
        term.wait_for("Commands cancelled")
        assert log.read_text().strip() == names[0]
        term.send(QUIT)

    profile = root / "profile"
    profile.mkdir()
    (profile / "config.toml").write_text('[panels]\napply_command="Ctrl+Alt+V"\n')
    with launch(binary, src, dst, env={**env, "FARMA_HOME": str(profile)}) as term:
        term.wait_panels()
        term.send(END + b"\x1b[118;7u")
        term.wait_for("Run once per entry (1)")
        term.send(b"echo !.! > \"$LOG\"; echo !?Value?!" + ENTER)
        term.wait_for("Command parameter")
        term.send(ESC)
        term.wait_panels(absent="Command parameter")
        assert log.read_text().strip() == names[0]
        term.send(FILES_APPLY)
        term.wait_for("Run once per entry (1)")
        term.send(b"echo !.! > \"$LOG\"" + ENTER)
        term.wait_for("Commands finished · 1 succeeded")
        assert log.read_text().strip() == names[2]
        term.send(QUIT)


def archive(binary, root):
    src, dst = root / "zip", root / "extract"
    src.mkdir()
    dst.mkdir()
    path = src / "data.zip"
    with zipfile.ZipFile(path, "w") as archive:
        archive.writestr("member.txt", b"zip")
    original = path.read_bytes()
    (dst / "member.txt").write_bytes(b"old")
    with launch(binary, src, dst) as term:
        term.wait_panels()
        term.send(END + ENTER)
        term.wait_for("[ZIP]")
        term.send(END + APPLY)
        term.wait_for("Extract archive members")
        confirm_copy(term)
        term.wait_for("Append")
        term.send(b"a")
        term.wait_for("Copy finished · 1 copied")
        assert (dst / "member.txt").read_bytes() == b"oldzip"
        assert path.read_bytes() == original
        term.send(QUIT)
    (src / "member.txt").touch()
    with patch.object(pty_smoke, "COLS", 48), launch(binary, src, dst, env={"LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("member")
        term.send(END + APPLY)
        term.wait_for("コマンドを適用")
        term.send(ESC)
        term.wait_for("member", absent="コマンドを適用")
        term.send(pty_smoke.F5 + ENTER)
        term.wait_for("追記")
        term.send(b"m")
        term.wait_for("連番")
        term.send(ESC)
        term.wait_for("member", absent="追記")
        term.send(QUIT)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        for check in (collisions, commands, archive):
            check(Path(sys.argv[1]).resolve(strict=True), Path(work))
    print("Copy choices, job scope, cancellation, command arguments, failures, ZIP and Japanese passed.")

"""Run from pty_sftp.py --live using its isolated OpenSSH/AsyncSSH server."""
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_smoke import DOWN, F5, HOME, INSERT, launch
from pty_docker import choose, ENTER, ESC, QUIT

TAB = b"\t"


def uploads(binary, root, env, paused, resume, fault, panel, close):
    local, inbox = root / "send", root / "remote/0-inbox"
    local.mkdir()
    inbox.mkdir()
    a, b, c = ("a 雪.bin", "b.bin", "cursor.txt")
    data = bytes(range(256)) * 401
    (local / a).write_bytes(data)
    (local / b).write_bytes(b"")
    (local / c).write_text("untouched")
    (inbox / "marker").touch()

    def connect(t):
        panel(t)
        t.send(ENTER)
        t.wait_for("0-inbox/")
        t.send(ENTER)
        t.wait_for("marker")
        t.send(TAB)
        t.wait_for("F5 Upload")

    def confirm(t, n=1):
        t.send(F5)
        t.wait_for(f"Upload {n} local file(s) to demo/0-inbox/")
        t.send(ENTER)

    def leave(t):
        t.send(TAB)
        t.wait_for("F5 Download", absent="F5 Upload")
        close(t)

    with launch(binary, root, local, env=env) as t:
        connect(t)
        t.send(HOME + DOWN + INSERT + INSERT + F5)
        t.wait_for("Upload 2 local")
        t.send(ESC)
        t.wait_for("F5 Upload", absent="Upload 2 local")
        assert sorted(p.name for p in inbox.iterdir()) == ["marker"]
        confirm(t, 2)
        t.wait_for("Copy finished · 2 copied")
        t.wait_screen("refreshed remote panel", lambda s: s.count(b) >= 2)
        assert (inbox / a).read_bytes() == data and (inbox / b).read_bytes() == b""
        assert not (inbox / c).exists()
        assert (inbox / a).stat().st_mode & 0o077 == 0
        leave(t)

    source, target = local / a, inbox / a
    for case in ("cancel_prompt", "skip", "rename", "occupied", "escape", "overwrite",
                 "stale", "during", "changed", "arrival", "cancel", "write_fail",
                 "publish_fail", "rollback_conflict", "keep_backup", "cancel_backup",
                 "link", "source_link", "stale_local"):
        source.write_bytes(data)
        if target.is_symlink():
            target.unlink()
        target.write_bytes(b"original")
        if case == "arrival":
            target.unlink()
        if case == "link":
            target.unlink()
            target.symlink_to("marker")
        if case == "source_link":
            source.unlink()
            source.symlink_to(c)
        fault.clear()
        fault["case"] = case
        with launch(binary, root, local, env=env) as t:
            connect(t)
            t.send(HOME + DOWN)
            if case == "source_link":
                t.send(F5)
                t.wait_for("Select regular local files")
                source.unlink()
                leave(t)
                continue
            if case == "stale_local":
                t.send(F5)
                t.wait_for("Upload 1 local")
                source.rename(local / "renamed")
                source.write_bytes(b"substitute")
                t.send(ENTER)
            else:
                confirm(t)
            if case != "arrival" and case != "link":
                t.wait_for("Destination exists", absent="Append")
            if case in ("stale", "cancel_prompt", "skip", "rename", "escape", "occupied"):
                if case == "stale":
                    target.write_bytes(b"replacement")
                    t.send(b"o")
                elif case in ("cancel_prompt", "skip"):
                    t.send(ESC if case == "cancel_prompt" else ENTER)
                else:
                    t.send(b"r")
                    t.wait_for("New name")
                    t.send({"rename": "new 雪.dat", "escape": "../outside", "occupied": "marker"}[case].encode() + ENTER)
            elif case in ("during", "changed", "arrival", "cancel", "cancel_backup"):
                paused.clear()
                resume.clear()
                try:
                    if case != "arrival":
                        t.send(b"o")
                    assert paused.wait(8), case
                    assert list(inbox.glob(".farma-*.part"))
                    if case == "during":
                        source.write_bytes(b"local replacement")
                    elif case in ("cancel", "cancel_backup"):
                        if case == "cancel_backup":
                            assert not target.exists()
                            assert next(inbox.glob(".farma-*.bak")).read_bytes() == b"original"
                        t.send(ESC)
                        t.wait_for("Cancelling operation", timeout=1.8)
                    else:
                        target.write_bytes(b"replacement")
                finally:
                    resume.set()
            elif case != "link":
                t.send(b"o")
            if case in ("cancel", "cancel_prompt", "cancel_backup"):
                t.wait_for("Copy cancelled · 0 copied · 0 skipped · 0 errors")
            elif case == "skip":
                t.wait_for("0 copied · 1 skipped")
            elif case in ("overwrite", "rename"):
                t.wait_for("Copy finished · 1 copied")
            elif case in ("rollback_conflict", "keep_backup"):
                t.wait_for("Check remote recovery file:")
            else:
                t.wait_for("1 errors")
            if case in ("rollback_conflict", "keep_backup"):
                backup, = inbox.glob(".farma-*.bak")
                assert backup.read_bytes() == b"original"
                backup.unlink()
            assert not list(inbox.glob(".farma-*")), case
            assert not (inbox.parent / "outside").exists()
            assert (inbox / "marker").read_bytes() == b""
            if case == "rename":
                assert (inbox / "new 雪.dat").read_bytes() == data
            if case == "link":
                assert target.is_symlink()
            else:
                expected = b"original"
                if case in ("stale", "during", "changed", "arrival", "rollback_conflict"):
                    expected = b"original" if case == "during" else b"replacement"
                elif case in ("overwrite", "keep_backup"):
                    expected = data
                assert target.read_bytes() == expected, case
            if case in ("publish_fail", "rollback_conflict"):
                assert fault["backed_up"]
            leave(t)
    fault.clear()
    source.write_bytes(data)
    (inbox / b).write_bytes(b"keep")
    with launch(binary, root, local, env=env) as t:
        connect(t)
        t.send(HOME + DOWN + INSERT + INSERT)
        confirm(t, 2)
        t.wait_for("Destination exists")
        t.send(b"o")
        t.wait_for("./0-inbox/b.bin")
        t.send(ESC)
        t.wait_for("Copy cancelled · 1 copied · 0 skipped · 0 errors")
        assert target.read_bytes() == data and (inbox / b).read_bytes() == b"keep"
        assert not list(inbox.glob(".farma-*"))
        leave(t)

    with patch.object(pty_smoke, "COLS", 56), launch(
            binary, root, local, env={**env, "LC_ALL": "ja_JP.UTF-8"}) as t:
        t.wait_for("設定")
        choose(t, "SFTP")
        t.send(ENTER)
        t.wait_for("demo/")
        t.send(ENTER)
        t.wait_for("0-inbox/")
        t.send(TAB)
        t.wait_for("F5 アップロード")
        t.send(HOME + DOWN + F5)
        t.wait_for("アップロードしますか")
        t.send(ESC)
        t.wait_for("F5 アップロード", absent="アップロードしますか")
        t.send(TAB)
        t.wait_for("F5 ダウンロード")
        t.send(ESC)
        t.wait_for("設定", absent="0-inbox/")
        t.send(QUIT)
    packed = root / "upload-zip"
    packed.mkdir()
    archive = packed / "data.zip"
    with zipfile.ZipFile(archive, "w") as z:
        z.writestr("member.txt", "not local")
    with launch(binary, root, packed, env=env) as t:
        t.wait_panels()
        t.send(TAB + HOME + DOWN + ENTER)
        t.wait_for("member.txt")
        t.send(TAB)
        panel(t)
        t.send(ENTER)
        t.wait_for("0-inbox/")
        t.send(TAB)
        t.wait_for("Select regular local files")
        close(t)
    assert not (inbox.parent / "member.txt").exists()
    print("SFTP uploads, marks, conflicts, cancellation, stale files, rollback, recovery, ZIP and Japanese passed.")

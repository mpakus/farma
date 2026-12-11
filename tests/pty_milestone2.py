"""Verify the file operations, viewer, and archive workflows in a Unix PTY."""

import argparse
import io
import os
import subprocess
from pathlib import Path
import tarfile
import tempfile
import zipfile

from pty_smoke import DOWN, HOME, launch, confirm_copy


F3 = b"\x1bOR"
F4 = b"\x1bOS"
F6 = b"\x1b[17~"
F7 = b"\x1b[18~"
F8 = b"\x1b[19~"
ENTER = b"\r"
ESC = b"\x1b"
PARENT = b"\x7f"


def files(binary, root):
    left, right = root / "left", root / "right"
    left.mkdir()
    right.mkdir()
    source = left / "note.txt"
    source.write_bytes(b"Farma viewer sample\n")
    target = right / source.name
    target.write_bytes(b"old destination\n")

    version = subprocess.check_output([binary, "--version"], text=True).split()[1]
    permanent_delete = b"\x1b[19;2~" if tuple(map(int, version.split(".")[:2])) >= (0, 6) else F8
    if tuple(map(int, version.split(".")[:2])) >= (0, 17):
        permanent_delete = b"\x1b[3;2~"
    with launch(binary, left, right) as term:
        term.wait_for("note.txt")
        term.send(HOME + DOWN + F3)
        term.wait_for("Text viewer")
        term.wait_for("Farma viewer sample")
        term.send(b"x")
        term.wait_for("Hex viewer")
        term.wait_for("46 61 72 6D 61")
        term.send(F3)
        term.wait_panels()
        term.send(F6)
        term.wait_for("Move selection")
        term.send(ENTER)
        term.wait_for("Destination exists")
        term.send(b"s")
        term.wait_for("Move finished · 0 moved · 1 skipped · 0 errors")
        assert source.is_file() and target.read_bytes() == b"old destination\n"

        term.send(F6)
        term.wait_for("Move selection")
        term.send(ENTER)
        term.wait_for("Destination exists")
        term.send(b"o")
        term.wait_for("Move finished · 1 moved · 0 skipped · 0 errors")
        assert not source.exists() and target.read_bytes() == b"Farma viewer sample\n"

        term.send(b"\t" + HOME + DOWN + F6)
        term.wait_for("Move selection")
        term.send(b"r")
        term.wait_for("Rename selection")
        term.send(b"renamed.txt" + ENTER)
        term.wait_for("renamed.txt", absent="Rename selection")
        renamed = right / "renamed.txt"
        assert renamed.is_file() and not target.exists()

        term.send(F7)
        term.wait_for("Create directory")
        term.send(b"subfolder" + ENTER)
        term.wait_for("Created directory")
        subfolder = right / "subfolder"
        assert subfolder.is_dir()
        (subfolder / "contents").write_bytes(b"recursive delete")
        (subfolder / "link").symlink_to(renamed)

        term.send(HOME + DOWN + permanent_delete)
        term.wait_for("Permanently delete")
        term.send(ESC)
        term.wait_panels(absent="Permanently delete")
        assert subfolder.is_dir()
        term.send(permanent_delete)
        term.wait_for("Permanently delete")
        term.send(b"y")
        term.wait_for("Delete finished")
        assert not subfolder.exists() and renamed.is_file()
        term.send(b"\x1b[21~")


def archives(binary, root):
    for name in ("sample.zip", "sample.tar", "sample.tar.gz"):
        is_zip = name.endswith(".zip")
        left, right = root / f"{name}-left", root / f"{name}-right"
        left.mkdir()
        right.mkdir()
        source = left / name
        data = b"Text from inside the archive\n"
        member = "folder/member.txt"
        if is_zip:
            with zipfile.ZipFile(source, "w", zipfile.ZIP_DEFLATED) as archive:
                archive.writestr(member, data)
        else:
            mode = "w:gz" if name.endswith(".gz") else "w"
            with tarfile.open(source, mode) as archive:
                entry = tarfile.TarInfo(member)
                entry.size = len(data)
                archive.addfile(entry, io.BytesIO(data))
        before = source.read_bytes()
        with launch(binary, left, right) as term:
            term.wait_for(name)
            term.send(HOME + DOWN + ENTER)
            term.wait_for("ZIP archive" if is_zip else "Read-only archive")
            term.wait_for("folder")
            term.send(DOWN + ENTER)
            term.wait_for("member.txt")
            term.send(DOWN + F4)
            term.wait_for("Use F5 to extract before editing.")
            term.send(F3)
            term.wait_for(data.decode().strip())
            term.send(F3)
            term.wait_panels()
            term.send(F6)
            term.wait_for("Use F5 to extract.")
            term.send(F8)
            if is_zip:
                term.wait_for("Delete from ZIP")
                term.send(ESC)
                term.wait_for("member.txt", absent="Delete from ZIP")
            else:
                term.wait_for("The archive is read-only.", absent="Use F5 to extract.")
            confirm_copy(term)
            term.wait_for("Copy finished · 1 copied · 0 skipped · 0 errors")
            assert (right / "member.txt").read_bytes() == data
            term.send(PARENT)
            term.wait_selected("folder")
            confirm_copy(term)
            term.wait_for("Copy finished · 2 copied · 0 skipped · 0 errors")
            assert (right / member).read_bytes() == data
            term.send(PARENT)
            term.wait_selected(name)
            assert source.read_bytes() == before
            term.send(b"\x1b[21~")


def cross_device_move(binary, root, other_root):
    left = root / "cross-source"
    left.mkdir()
    with tempfile.TemporaryDirectory(prefix="farma-cross-", dir=other_root) as destination:
        right = Path(destination)
        assert os.stat(left).st_dev != os.stat(right).st_dev
        source = left / "contents"
        source.write_bytes(b"moved between filesystems\n")
        with launch(binary, left, right) as term:
            term.wait_for("contents")
            term.send(HOME + DOWN + F6)
            term.wait_for("Move selection")
            term.send(ENTER)
            term.wait_for("Move finished · 1 moved · 0 skipped · 0 errors")
            assert not source.exists()
            assert (right / "contents").read_bytes() == b"moved between filesystems\n"
            term.send(b"\x1b[21~")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", type=Path, default=Path("target/debug/farma"))
    parser.add_argument("--cross-device-dir", type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-milestone2-") as temp:
        root = Path(temp)
        files(binary, root)
        archives(binary, root)
        if args.cross_device_dir:
            cross_device_move(binary, root, args.cross_device_dir)
            print("Cross-device file move passed.")
    print("Move, rename, mkdir, delete, text/hex viewing and ZIP/TAR/TAR.GZ panels passed.")

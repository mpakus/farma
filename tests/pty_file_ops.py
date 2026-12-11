"""Exercise real Trash recovery and cross-filesystem directory moves through the terminal."""

import argparse
from contextlib import contextmanager
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import time
from urllib.parse import unquote

from pty_milestone2 import ENTER, ESC, F6, F8
from pty_smoke import DOWN, END, HOME, INSERT, launch, release_series


F10 = b"\x1b[21~"
def permanent_key(binary):
    return b"\x1b[3;2~" if release_series(binary) >= (0, 17) else b"\x1b[19;2~"


@contextmanager
def second_volume(root, requested):
    if requested is not None:
        yield requested.resolve(strict=True)
    elif sys.platform == "darwin":
        mount = root / "mount"
        mount.mkdir()
        image = root / "test.dmg"
        subprocess.run(["hdiutil", "create", "-quiet", "-size", "64m", "-fs", "APFS",
                        "-volname", "FarmaTests", image], check=True)
        subprocess.run(["hdiutil", "attach", "-quiet", "-nobrowse", "-mountpoint", mount,
                        image], check=True)
        try:
            yield mount
        finally:
            subprocess.run(["hdiutil", "detach", "-quiet", mount], check=True)
    else:
        yield Path("/dev/shm")


def replaced_during_confirmation(binary, root):
    left = root / "confirmation"
    left.mkdir()
    path = left / "station.txt"
    for key, title, summary in [
        (permanent_key(binary), "Permanently delete", "Delete finished · 0 deleted"),
        (F8, "Move to Trash", "Trash finished · 0 trashed"),
    ]:
        path.write_bytes(b"selected")
        with launch(binary, left, root) as term:
            term.wait_for(path.name)
            term.send(HOME + DOWN + key)
            term.wait_for(title)
            replacement = left / "new.tmp"
            replacement.write_bytes(b"replacement")
            replacement.replace(path)
            term.send(b"y")
            term.wait_for(summary)
            term.wait_for("1 errors")
            assert path.read_bytes() == b"replacement"
            term.send(F10)


def trash_and_delete(binary, root, other):
    on_mac = sys.platform == "darwin"
    left = (other if on_mac else root) / "trash-source"
    right = root / "trash-destination"
    left.mkdir()
    right.mkdir()
    data = root / "data"
    data.mkdir()
    env = {"XDG_DATA_HOME": str(data), "HOME": str(root)}
    version = subprocess.check_output([binary, "--version"], text=True).split()[1]
    delete_key = b"\x1b[3~" if tuple(map(int, version.split(".")[:2])) >= (0, 9) else F8
    name = root.name
    source = left / f"a {name} #%25.txt"
    link = left / f"b {name}.link"
    keep = left / f"c {name}.txt"
    source.write_bytes(b"recover these exact bytes\n")
    keep.write_bytes(b"unmarked symlink target\n")
    link.symlink_to(keep)
    if on_mac:
        mount = other
        while mount.parent.stat().st_dev == mount.stat().st_dev and mount != mount.parent:
            mount = mount.parent
        trash = mount / ".Trashes" / str(os.getuid())
        trashed_files = trash
    else:
        trash = data / "Trash"
        trashed_files = trash / "files"

    # Inspect only the entries belonging to this fixture, including on a shared mount.
    saved = [(path, trashed_files / path.name) for path in (source, link)]
    assert not any(os.path.lexists(item) for _, item in saved)
    try:
        with launch(binary, left, right, env=env) as term:
            term.wait_for(source.name)
            term.send(HOME + DOWN + INSERT + INSERT + END + F8)
            term.wait_for("Move 2 selected items to Trash?")
            term.send(ENTER)
            term.wait_panels(absent="Move to Trash")
            assert source.is_file() and link.is_symlink() and keep.is_file()
            if release_series(binary) >= (0, 17):
                term.send(b"\x1b[19;2~")
                term.wait_for("Move to Trash")
                term.send(b"y")
                term.wait_for("Trash finished · 1 trashed · 0 skipped · 0 errors")
                recovered = trashed_files / keep.name
                try:
                    assert recovered.read_bytes() == b"unmarked symlink target\n"
                    assert source.exists() and link.is_symlink() and not keep.exists()
                finally:
                    if recovered.exists():
                        recovered.rename(keep)
                term.wait_for("2 selected")
            term.send(delete_key)
            term.wait_for("Move 2 selected items to Trash?")
            term.send(b"y")
            term.wait_for("Trash finished · 2 trashed · 0 skipped · 0 errors")
            assert not source.exists() and not link.is_symlink()
            assert keep.read_bytes() == b"unmarked symlink target\n"
            for original, item in saved:
                if not on_mac:
                    metadata = (trash / "info" / (item.name + ".trashinfo")).read_text()
                    fields = dict(line.split("=", 1) for line in metadata.splitlines()[1:])
                    assert unquote(fields["Path"]) == str(original)
                    assert fields["DeletionDate"]
                item.rename(original)
            assert source.read_bytes() == b"recover these exact bytes\n"
            assert link.is_symlink() and link.readlink() == keep
            term.send(F10)

        with launch(binary, left, right, env=env) as term:
            term.wait_for(source.name)
            term.send(HOME + DOWN + permanent_key(binary))
            term.wait_for("Permanently delete")
            term.send(ENTER)
            term.wait_panels(absent="Permanently delete")
            assert source.is_file()
            term.send(permanent_key(binary))
            term.wait_for("Permanently delete")
            term.send(b"y")
            term.wait_for("Delete finished · 1 deleted · 0 skipped · 0 errors")
            assert not source.exists() and not os.path.lexists(saved[0][1])
            assert link.is_symlink() and keep.is_file()
            term.send(F10)
    finally:
        for _, item in saved:
            item.unlink(missing_ok=True)

    if not on_mac:
        unavailable = root / "unavailable"
        unavailable.mkdir()
        (unavailable / "Trash").write_bytes(b"existing local file")
        with launch(binary, left, right, env={**env, "XDG_DATA_HOME": str(unavailable)}) as term:
            term.wait_for(keep.name)
            term.send(END + F8)
            term.wait_for("Move to Trash")
            term.send(b"y")
            term.wait_for("Trash finished · 0 trashed · 0 skipped · 1 errors")
            term.send(b"\x0f")
            term.wait_for("Trash unavailable")
            assert keep.read_bytes() == b"unmarked symlink target\n"
            assert (unavailable / "Trash").read_bytes() == b"existing local file"
            term.send(b"\x0f" + F10)


def move_folder(binary, left, right, name, status, decision=None, console_detail=None):
    with launch(binary, left, right) as term:
        term.wait_for(name)
        term.send(HOME + DOWN + F6)
        term.wait_for("Move selection")
        term.send(ENTER)
        if decision is not None:
            term.wait_for("Destination exists")
            term.send(decision)
        term.wait_for(status)
        if console_detail is not None:
            term.send(b"\x0f")
            expected = [str(left / name), "source retained", console_detail]
            term.wait_screen("full failed source and reason in console", lambda screen: all(
                "".join(text.split()) in "".join(screen.split()) for text in expected
            ))
            term.send(b"\x0f")
        term.send(F10)


def directory_moves(binary, root, other):
    left = root / ("moves-" + "long-path-" * 15) / "move-source"
    right = other / "move-destination"
    left.mkdir(parents=True)
    right.mkdir()
    source = left / "tree"
    dest = right / source.name
    nested = Path("sub") / "file"
    (source / nested.parent).mkdir(parents=True)
    (source / "empty").mkdir()
    payload = bytes(range(256)) * 35
    (source / nested).write_bytes(payload)
    (source / nested).chmod(0o751)
    (source / "relative.link").symlink_to(nested)
    (source / "dangling.link").symlink_to("missing")

    # All three collision choices preserve a nonempty destination and the source.
    dest.mkdir()
    sentinel = dest / "original"
    sentinel.write_bytes(b"existing contents\n")
    for decision, status in (
        (b"s", "Move finished · 0 moved · 1 skipped · 0 errors"),
        (ESC, "Move cancelled · 0 moved · 0 skipped"),
        (b"o", "Move finished · 0 moved · 0 skipped · 1 errors"),
    ):
        move_folder(binary, left, right, source.name, status, decision)
        assert (source / nested).read_bytes() == payload
        assert list(dest.iterdir()) == [sentinel] and sentinel.read_bytes() == b"existing contents\n"
        assert list(right.iterdir()) == [dest]
    sentinel.unlink()
    dest.rmdir()

    # An unsupported FIFO can be discovered after other files have been staged.
    broken = source / "unsupported.pipe"
    os.mkfifo(broken)
    move_folder(binary, left, right, source.name, "Move finished · 0 moved · 0 skipped · 1 errors",
                console_detail="unsupported special file")
    assert list(right.iterdir()) == []
    assert (source / nested).read_bytes() == payload and stat.S_ISFIFO(broken.lstat().st_mode)
    broken.unlink()

    move_folder(binary, left, right, source.name, "Move finished · 1 moved · 0 skipped · 0 errors")
    assert not source.exists() and list(right.iterdir()) == [dest]
    assert (dest / nested).read_bytes() == payload
    assert stat.S_IMODE((dest / nested).stat().st_mode) == 0o751
    assert (dest / "empty").is_dir() and list((dest / "empty").iterdir()) == []
    assert (dest / "relative.link").readlink() == nested
    assert (dest / "dangling.link").readlink() == Path("missing")

    # Cancel after the worker has started staging, while every source is still needed.
    source.mkdir()
    staged_names = [f"{i:04}.bin" for i in range(300)]
    for name in staged_names:
        (source / name).write_bytes(payload)
    cancelled = other / "cancel-destination"
    cancelled.mkdir()
    with launch(binary, left, cancelled) as term:
        term.wait_for(source.name)
        term.send(HOME + DOWN + F6)
        term.wait_for("Move selection")
        term.send(ENTER)
        deadline = time.monotonic() + 10
        while not any(cancelled.iterdir()) and time.monotonic() < deadline:
            time.sleep(0.001)
        assert any(cancelled.iterdir()), "worker did not begin staging"
        assert not (cancelled / source.name).exists(), "folder published before cancellation"
        term.send(ESC)
        term.wait_for("Move cancelled · 0 moved")
        assert list(cancelled.iterdir()) == []
        assert sorted(path.name for path in source.iterdir()) == staged_names
        assert all((source / name).read_bytes() == payload for name in staged_names)
        term.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", type=Path, default=Path("target/debug/farma"))
    parser.add_argument("--cross-device-dir", type=Path, help="writable directory on a second filesystem")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-ops-") as fixture:
        root = Path(fixture).resolve()
        replaced_during_confirmation(binary, root)
        with second_volume(root, args.cross_device_dir) as mount:
            assert mount.stat().st_dev != root.stat().st_dev, "a distinct second filesystem is required"
            with tempfile.TemporaryDirectory(prefix="farma-ops-", dir=mount) as destination:
                other = Path(destination)
                trash_and_delete(binary, root, other)
                directory_moves(binary, root, other)
    print("Trash recovery, marked deletion, permanent deletion and cross-filesystem folder moves passed.")

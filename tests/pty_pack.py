"""Create archives through the terminal and inspect them with independent readers."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_smoke import DOWN, HOME, INSERT, launch

CREATE, FORMAT = b"\x1b[15;2~", b"\x1b[17~"
ENTER, ESC, QUIT = b"\r", b"\x1b", b"\x1b[21~"


def dialog(term, steps=0):
    term.send(CREATE)
    term.wait_for("New name · ZIP")
    for label in ("TGZ", "RAR")[:steps]:
        term.send(FORMAT)
        term.wait_for("New name · " + label)


def mixed(binary, root, rar_dir):
    left, right = root / "mixed", root / "packed"
    left.mkdir()
    right.mkdir()
    (left / "folder/empty").mkdir(parents=True)
    files = {"-notes": b"root bytes", "folder/@list": b"@ literal",
             "folder/.hidden": b"hidden", "folder/space 雪": bytes(range(256))}
    for name, data in files.items():
        (left / name).write_bytes(data)
    (left / "z-excluded").write_text("unmarked")
    env = {"PATH": str(rar_dir)} if rar_dir else {}
    formats = ["ZIP", "TGZ"] + (["RAR"] if rar_dir else [])
    for steps, label in enumerate(formats):
        with launch(binary, left, right, env=env) as term:
            term.wait_for("z-excluded")
            term.send(HOME + DOWN + INSERT + INSERT)
            dialog(term, steps)
            term.send(b"bundle.zip" + ENTER)
            term.wait_for(label + " finished", absent="New name")
            archive = right / ("bundle." + label.lower())
            first = archive.read_bytes()
            dialog(term, steps)
            term.send(b"bundle" + ENTER)
            term.wait_for("already exists", absent="New name")
            assert archive.read_bytes() == first
            if label == "ZIP":
                term.send(b"\t" + HOME + DOWN + ENTER)
                term.wait_for("ZIP archive")
                term.send(b"\t" + CREATE)
                term.wait_for("Creating an archive requires two local panels.")
                assert archive.read_bytes() == first
            term.send(QUIT)
        directories = {"folder", "folder/empty"}
        if label == "ZIP":
            with zipfile.ZipFile(archive) as reader:
                assert reader.testzip() is None
                assert {n.rstrip("/") for n in reader.namelist()} == files.keys() | directories
                assert {name: reader.read(name) for name in files} == files
        elif label == "TGZ":
            with tarfile.open(archive, "r:gz") as reader:
                assert {m.name for m in reader if m.isdir()} == directories
                assert {m.name: reader.extractfile(m).read() for m in reader if m.isfile()} == files
        else:
            names = subprocess.check_output(["bsdtar", "-tf", archive]).decode().splitlines()
            assert {n.rstrip("/") for n in names} == files.keys() | directories, names
            for name, data in files.items():
                assert subprocess.check_output(["bsdtar", "-xOf", archive, "--", name]) == data


def wait_until(check):
    deadline = time.monotonic() + 10
    while not check():
        assert time.monotonic() < deadline, "Worker did not reach the expected stage"
        time.sleep(0.01)


def failures(binary, root):
    left, right, helper = (root / x for x in ("source", "destination", "bin"))
    for path in (left, right, helper):
        path.mkdir()
    (left / "a-file").write_bytes(b"keep me")
    env = {"PATH": str(helper), "MARKER": str(root / "started")}
    with launch(binary, left, right, env=env) as term:
        term.wait_for("a-file")
        term.send(HOME + DOWN)
        dialog(term, 2)
        term.send(b"test" + ENTER)
        term.wait_for("Install the rar command", absent="New name")
        assert not list(right.iterdir())
        rar = helper / "rar"
        rar.write_text(f"#!{sys.executable}\nimport sys\nsys.exit(7)\n")
        rar.chmod(0o755)
        dialog(term, 2)
        term.send(b"test" + ENTER)
        term.wait_for("RAR command failed", absent="New name")
        assert not list(right.iterdir())

        # Make cancellation deterministic and introduce an independently created destination
        # after staging starts. The worker must reap the child and leave that file intact.
        rar.write_text(f"#!{sys.executable}\nimport os, pathlib, time\n"
                       "pathlib.Path(os.environ['MARKER']).write_text(str(os.getpid()))\ntime.sleep(60)\n")
        dialog(term, 2)
        term.send(b"test" + ENTER)
        marker = root / "started"
        wait_until(marker.exists)
        stage, = right.glob(".farma-pack-*")
        assert stage.stat().st_mode & 0o777 == 0o700
        (right / "test.rar").write_bytes(b"independent")
        term.send(ESC)
        term.wait_for("RAR cancelled", absent="New name")
        assert [p.name for p in right.iterdir()] == ["test.rar"]
        assert (right / "test.rar").read_bytes() == b"independent"
        try:
            os.kill(int(marker.read_text()), 0)
        except ProcessLookupError:
            pass
        else:
            raise AssertionError("RAR helper survived cancellation")
        term.send(QUIT)

    (left / "a-file").write_bytes(os.urandom(24 * 1024 * 1024))
    with launch(binary, left, right) as term:
        term.wait_for("a-file")
        term.send(HOME + DOWN)
        dialog(term, 1)
        term.send(b"partial" + ENTER)
        wait_until(lambda: any(right.glob(".farma-pack-*/out.tgz")))
        term.send(ESC)
        term.wait_for("TGZ cancelled", absent="New name")
        assert [p.name for p in right.iterdir()] == ["test.rar"]
        dialog(term, 1)
        term.send(b"race.tar.gz" + ENTER)
        wait_until(lambda: any(right.glob(".farma-pack-*/out.tgz")))
        winner = right / "race.tar.gz"
        winner.write_bytes(b"created during compression")
        term.wait_for("1 errors", absent="New name", timeout=40)
        assert winner.read_bytes() == b"created during compression"
        assert not list(right.glob(".farma-pack-*"))
        term.send(QUIT)

    with patch.object(pty_smoke, "COLS", 48), launch(binary, left, right, env={"LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("a-file")
        term.send(HOME + DOWN + CREATE)
        term.wait_for("F6 形式")
        term.send(FORMAT)
        term.wait_for("新しい名前 · TGZ")
        term.send(ESC)
        term.wait_for("a-file", absent="F6 形式")
        term.send(QUIT)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--rar-dir", type=Path, help="also verify this directory's rar writer using bsdtar on PATH")
    args = parser.parse_args()
    if pty_smoke.release_series(args.binary) >= (0, 17):
        CREATE = b"\x1b[1;2P"
    rar_dir = args.rar_dir.resolve() if args.rar_dir else None
    if rar_dir and (not os.access(rar_dir / "rar", os.X_OK) or not shutil.which("bsdtar")):
        parser.error("--rar-dir requires an executable rar and bsdtar on PATH")
    with tempfile.TemporaryDirectory(prefix="farma-pack-") as fixture:
        mixed(args.binary.resolve(), Path(fixture), rar_dir)
        failures(args.binary.resolve(), Path(fixture))
    print("Archive creation, cancellation, collisions and RAR diagnostics passed."
          + (" Real RAR output verified with bsdtar." if rar_dir else " Real RAR check omitted."))

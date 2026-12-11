"""Browse and extract the v0.12 read-only formats and check the worker's validation."""

import argparse
import bz2
from hashlib import sha256
import io
import json
import lzma
import os
from pathlib import Path
import struct
import subprocess
import tarfile
import tempfile
import time

from pty_smoke import DOWN, PARENT, HOME, INSERT, confirm_copy, launch
from pty_milestone2 import ENTER, ESC, F3, F8

FIXTURES = Path(__file__).resolve().parent / "fixtures" / "archives"
PAYLOAD = b"Farma archive reader fixture\n" * 17
MEMBER = "folder/雪.txt"
QUIT = b"\x1b[21~"


def tar_bytes(name=MEMBER, links=False):
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w") as out:
        for path, data in [(name, PAYLOAD), ("other.txt", b"Keep me unselected\n")]:
            info = tarfile.TarInfo(path)
            info.size = len(data)
            out.addfile(info, io.BytesIO(data))
        empty = tarfile.TarInfo("folder/empty")
        empty.type = tarfile.DIRTYPE
        out.addfile(empty)
        if links:
            for kind, name in [(tarfile.SYMTYPE, "symbolic"), (tarfile.LNKTYPE, "hard")]:
                info = tarfile.TarInfo("folder/" + name)
                info.type, info.linkname = kind, "other.txt"
                out.addfile(info)
    return raw.getvalue()


def worker(binary, archive, method="index", **fields):
    request = {"method": method, "archive": list(os.fsencode(archive)), **fields}
    data = bytearray()
    for msg in [{"major": 1}, request]:
        encoded = json.dumps(msg).encode()
        data += struct.pack(">I", len(encoded)) + encoded
    process = subprocess.run([binary, "--archive-worker"], input=data, capture_output=True,
                             check=True, timeout=15, env={**os.environ, "LC_ALL": "C"})
    stream = io.BytesIO(process.stdout)
    replies = []
    while header := stream.read(4):
        replies.append(json.loads(stream.read(struct.unpack(">I", header)[0])))
    return replies


def exercise(binary, root, name, contents):
    left, right = root / (name + "-source"), root / (name + "-target")
    left.mkdir()
    right.mkdir()
    archive = left / name
    archive.write_bytes(contents)
    before = sha256(contents).digest()
    with launch(binary, left, right) as term:
        term.wait_for(name)
        term.send(HOME + DOWN + ENTER)
        term.wait_for("Read-only archive")
        term.send(DOWN + ENTER)
        term.wait_for("雪.txt")
        term.send(HOME + DOWN * 2 + F3)
        term.wait_for("Farma archive reader fixture")
        term.send(F3)
        term.wait_panels()
        term.send(F8)
        term.wait_for("The archive is read-only.")
        (right / "雪.txt").write_bytes(b"existing")
        confirm_copy(term)
        term.wait_for("Destination exists")
        term.send(ESC)
        term.wait_for("Copy cancelled")
        assert (right / "雪.txt").read_bytes() == b"existing"
        confirm_copy(term)
        term.wait_for("Destination exists")
        term.send(b"o")
        term.wait_for("Copy finished")
        assert sha256((right / "雪.txt").read_bytes()).digest() == sha256(PAYLOAD).digest()
        term.send(PARENT)
        term.wait_selected("folder")
        term.send(INSERT)
        confirm_copy(term)
        term.wait_screen("marked folder extracted", lambda s: "Copy finished" in s and (right / MEMBER).is_file())
        assert (right / MEMBER).read_bytes() == PAYLOAD
        assert list((right / "folder/empty").iterdir()) == []
        assert {p.name for p in (right / "folder").iterdir()} == {"empty", "雪.txt"}
        assert not (right / "other.txt").exists()
        term.send(PARENT)
        term.wait_selected(name)
        term.send(QUIT)
    assert sha256(archive.read_bytes()).digest() == before

    index = worker(binary, archive)
    assert index[-1]["result"] == "done", index
    stamp = next(r["data"] for r in index if r["result"] == "stamp")
    with tempfile.TemporaryDirectory(dir=root) as scratch:
        stage = {"selected": [{"path": list(MEMBER.encode()), "directory": False}],
                 "scratch": list(os.fsencode(scratch)), "stamp": stamp}
        limited = worker(binary, archive, "stage", limit=len(PAYLOAD) - 1, **stage)
        assert "extraction limit" in limited[-1]["data"], limited
        assert not list(Path(scratch).iterdir())
        os.utime(archive, (1_600_000_000, 1_600_000_000))
        changed = worker(binary, archive, "stage", limit=len(PAYLOAD), **stage)
        assert "archive changed" in changed[-1]["data"], changed


def rejected(binary, root):
    for name in ("encrypted.7z", "encrypted.rar", "encrypted-headers.rar", "encrypted.zip"):
        result = worker(binary, FIXTURES / name)
        assert result[-1] == {"result": "error", "data": "Encrypted archives are not supported."}, (name, result)
    for name in ("split-rar4.rar", "split-rar5.rar"):
        result = worker(binary, FIXTURES / name)
        assert result[-1] == {"result": "error", "data": "Multi-volume archives are not supported."}, result
    for name, compress in [("unsafe.tar.xz", lzma.compress), ("unsafe.tar.bz2", bz2.compress)]:
        archive = root / name
        archive.write_bytes(compress(tar_bytes("../outside")))
        assert "unsafe member path" in worker(binary, archive)[-1]["data"]
    split = root / "sample.7z.001"
    split.write_bytes((FIXTURES / "sample.7z").read_bytes()[:32])
    assert "Multi-volume archives" in worker(binary, split)[-1]["data"]
    continuation = root / "sample.r00"
    split.rename(continuation)
    assert "Multi-volume archives" in worker(binary, continuation)[-1]["data"]
    archive = root / "invalid.7z"
    archive.write_bytes(b"ordinary text")
    assert worker(binary, archive)[-1]["result"] == "error"
    wrong_filter = root / "uncompressed.tar.xz"
    wrong_filter.write_bytes(tar_bytes())
    assert worker(binary, wrong_filter)[-1]["result"] == "error"
    assert not (root / "outside").exists()
    isolated = root / "localized"
    isolated.mkdir()
    (isolated / "locked.rar").write_bytes((FIXTURES / "encrypted.rar").read_bytes())
    with launch(binary, isolated, root, env={"LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("locked.rar")
        term.send(HOME + DOWN + ENTER)
        term.wait_for("暗号化されたアーカイブには対応していません。")
        term.send(QUIT)


def cancel_staging(binary, root):
    left, right, scratch = [root / name for name in ("cancel-source", "cancel-target", "scratch")]
    for path in (left, right, scratch):
        path.mkdir()
    # A large compressible member keeps the real decoder active long enough to cancel.
    with tarfile.open(left / "large.tar.bz2", "w:bz2", compresslevel=1) as out:
        info = tarfile.TarInfo("large.bin")
        info.size = 64 * 1024 * 1024
        with open("/dev/zero", "rb") as zeros:
            out.addfile(info, zeros)
    with launch(binary, left, right, env={"TMPDIR": str(scratch)}) as term:
        term.wait_for("large.tar.bz2")
        term.send(HOME + DOWN + ENTER)
        term.wait_for("Read-only archive", timeout=30)
        term.send(DOWN)
        confirm_copy(term)
        deadline = time.monotonic() + 5
        while not any(scratch.glob("farma-archive-*/large.bin")):
            assert time.monotonic() < deadline, "archive member never began staging"
            time.sleep(0.002)
        term.send(ESC)
        term.wait_for("Copy cancelled")
        assert not list(right.iterdir()) and not list(scratch.glob("farma-archive-*"))
        term.send(QUIT)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    binary = parser.parse_args().binary.resolve()
    with tempfile.TemporaryDirectory(prefix="farma-formats-") as temp:
        root = Path(temp)
        for name in ("sample.7z", "sample.rar", "legacy.rar"):
            exercise(binary, root, name, (FIXTURES / name).read_bytes())
        source = tar_bytes(links=True)
        exercise(binary, root, "sample.tar.xz", lzma.compress(source))
        exercise(binary, root, "sample.tar.bz2", bz2.compress(source))
        rejected(binary, root)
        cancel_staging(binary, root)
    print("7z, RAR4/5, TAR.XZ and TAR.BZ2 browsing, hashes, cancellation and worker limits passed.")

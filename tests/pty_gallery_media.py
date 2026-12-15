"""Exercise real HEIF, LibRaw and FFmpeg helpers and large stills in a disposable PTY."""
import argparse
import os
from pathlib import Path
import re
import struct
import subprocess
import tempfile
import zlib

from pty_gallery import CELLS, ESC, F10, FULL, GRID, PHOTOS, RIGHT
from pty_media import frame_color, raw_until
from pty_rich import CTRL_Q
from pty_smoke import DOWN, HOME, launch


def dng():
    """Uncompressed, little-endian Bayer DNG with a red sensor plane."""
    width, height = 256, 192
    size = width * height * 2
    tags = {}

    def tag(key, kind, *values):
        unit = {1: "B", 3: "H", 4: "I", 5: "I", 10: "i"}[kind]
        tags[key] = (kind, struct.pack("<" + unit * len(values), *values))

    tag(256, 4, width)
    tag(257, 4, height)
    tag(258, 3, 16)
    tag(259, 3, 1)
    tag(262, 3, 32803)
    tags[271] = (2, b"Farma\0")
    tags[272] = (2, b"Test Camera\0")
    tag(273, 4, 0)
    tag(274, 3, 1)
    tag(277, 3, 1)
    tag(278, 4, height)
    tag(279, 4, size)
    tag(284, 3, 1)
    tag(33421, 3, 2, 2)
    tag(33422, 1, 0, 1, 1, 2)
    tag(50706, 1, 1, 4, 0, 0)
    tag(50707, 1, 1, 1, 0, 0)
    tags[50708] = (2, b"Farma Test Camera\0")
    tag(50714, 3, 0)
    tag(50717, 4, 65535)
    tag(50721, 10, *(v for i in range(9) for v in (int(i % 4 == 0), 1)))
    tag(50728, 5, 1, 1, 1, 1, 1, 1)
    tag(50778, 3, 21)

    head = bytearray(b"II*\x00\x08\x00\x00\x00" + struct.pack("<H", len(tags)))
    offset = len(head) + len(tags) * 12 + 4
    extra = bytearray()
    for number, (kind, data) in sorted(tags.items()):
        count = len(data) // {1: 1, 2: 1, 3: 2, 4: 4, 5: 8, 10: 8}[kind]
        head += struct.pack("<HHI", number, kind, count)
        if number == 273:
            strip = len(head)
        if len(data) > 4:
            head += struct.pack("<I", offset + len(extra))
            extra += data + b"\0" * (len(data) % 2)
        else:
            head += data.ljust(4, b"\0")
    head += b"\0" * 4 + extra
    struct.pack_into("<I", head, strip, len(head))
    pixels = (b"\xff\xff\0\0" * (width // 2) + bytes(width * 2)) * (height // 2)
    return head + pixels


def large_png():
    def chunk(name, data):
        return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))
    width, height = 4800, 3600
    header = struct.pack(">2I5B", width, height, 8, 2, 0, 0, 0)
    compressor = zlib.compressobj(1)
    row = b"\0" + b"\0\xff\0" * width
    compressed = b"".join(compressor.compress(row) for _ in range(height)) + compressor.flush()
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", compressed)
            + chunk(b"IEND", b""))


def fixtures(root, encoder):
    left, right = root / "media", root / "out"
    left.mkdir()
    right.mkdir()
    red = root / "source.png"
    red.write_bytes(PHOTOS["A.png"])
    (left / "A.dng").write_bytes(dng())
    subprocess.run(["heif-enc", "-q", "85", "-o", left / "B.HEIC", red],
                   check=True, timeout=30, stdout=subprocess.DEVNULL)
    (left / "C.png").write_bytes(large_png())
    for size, path in (("8000x6000", "D.jpg"), ("320x200", "E.mp4")):
        subprocess.run([encoder, "-v", "error", "-nostdin", "-f", "lavfi", "-i",
                        f"color=c=blue:size={size}:rate=1", "-frames:v", "1", "-threads", "1",
                        *(["-c:v", "mpeg4"] if path.endswith("mp4") else []), left / path],
                       check=True, timeout=45)
    return left, right


def real_previews(binary, left, right):
    with launch(binary, left, right, env=CELLS) as term:
        term.wait_panels()
        term.send(GRID)
        term.wait_screen("five real thumbnails", lambda s: "[ ]▶ E.mp4" in s and
                         "…" not in "".join(s.splitlines()[3:-5]) and "▀" in s
                         and "No preview" not in s, timeout=20)
        for index, (name, color) in enumerate((
            ("A.dng", 0), ("B.HEIC", 0), ("C.png", 1), ("D.jpg", 2), ("E.mp4", 2),
        )):
            start = len(term.output)
            term.send(HOME + RIGHT + FULL if index == 0 else RIGHT)
            term.wait_screen(name, lambda s: name in s and "Full-screen preview" in s and
                             "▀" in s and "…" not in s, timeout=12)
            if index == 0:  # The fixture's identity colour matrix leaves a little blue.
                raw_until(term, start, lambda b: re.search(rb"(?:38|48);2;25[0-5];0;[0-5]?\dm", b))
            else:
                frame_color(term, start, color)
        term.send(ESC)
        term.wait_for("Thumbnails")
        term.send(F10)

    with launch(binary, left, right, env=CELLS) as term:
        term.wait_panels()
        term.send(HOME + DOWN + CTRL_Q)
        term.wait_for("RAW image · Fit")
        term.send(DOWN)
        term.wait_for("HEIF image · Fit")
        term.send(DOWN)
        term.wait_for("PNG image · Fit")
        term.send(DOWN)
        term.wait_for("JPEG image · Fit")
        term.send(F10)


def missing_tools(binary, left, right):
    env = {**CELLS, "FARMA_HEIF_THUMBNAILER": "", "FARMA_DCRAW_EMU": "", "FARMA_FFMPEG": ""}
    doctor = subprocess.run([binary, "--doctor"], capture_output=True, text=True, timeout=20,
                            env={**os.environ, **env, "FARMA_HOME": str(right), "LC_ALL": "C"})
    assert "heif-thumbnailer not installed" in doctor.stdout and "dcraw_emu not installed" in doctor.stdout
    with launch(binary, left, right, env=env) as term:
        term.wait_panels()
        term.send(HOME + DOWN + FULL)
        term.wait_for("dcraw_emu not installed")
        term.send(RIGHT)
        term.wait_for("heif-thumbnailer not installed")
        term.send(RIGHT * 3)
        term.wait_for("ffmpeg not installed")
        term.send(ESC)
        term.wait_panels()
        term.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("--fixture-ffmpeg", default="ffmpeg")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="farma-gallery-media-") as tmp:
        paths = fixtures(Path(tmp), args.fixture_ffmpeg)
        real_previews(args.binary.resolve(strict=True), *paths)
        missing_tools(args.binary.resolve(strict=True), *paths)
    print("Gallery DNG, HEIC, 17 MP PNG, 48 MP JPEG, MP4, full-screen pixels and missing helpers passed.")

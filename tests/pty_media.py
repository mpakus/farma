"""Verify Quick View media navigation, native graphics and external playback in a PTY."""

import argparse
import base64
import json
import os
from pathlib import Path
import re
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import zipfile

from pty_smoke import DOWN, HOME, launch
from pty_rich import CTRL_Q, TOOL_ENV, panes


F10, ESC, ENTER = b"\x1b[21~", b"\x1b", b"\r"
KITTY = re.compile(rb"\x1b_G([^;]+);(.*?)\x1b\\", re.DOTALL)


def raw_until(term, start, predicate, timeout=15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        data = bytes(term.output[start:])
        if predicate(data):
            return data
        if select.select([term.master], [], [], .1)[0]:
            term.output.extend(os.read(term.master, 65536))
    raise AssertionError("Expected preview output was not received")


def fixtures(root, encoder=None):
    left, right = panes(root)
    ffmpeg = encoder or shutil.which("ffmpeg")
    if not ffmpeg:
        raise RuntimeError("ffmpeg is required for the media preview fixtures")
    base = [ffmpeg, "-nostdin", "-hide_banner", "-loglevel", "error"]
    source = ["-f", "lavfi", "-i", "testsrc2=size=576x360:rate=1", "-frames:v", "1", "-threads", "1"]
    gif, webp = left / "a-photo.gif", left / "b-photo.webp"
    for output in (gif, webp):
        subprocess.run([*base, *source, output], check=True, timeout=45)
    movie = left / "c-film $shot; one.mp4"
    # The solid RGB frames make each seek's displayed color independently checkable.
    pixels = b"".join(color * (320 * 160 * 4) for color in (b"\xff\0\0", b"\0\xff\0", b"\0\0\xff"))
    subprocess.run([*base, "-f", "rawvideo", "-pixel_format", "rgb24", "-video_size", "320x160",
                    "-framerate", "2", "-i", "pipe:0", "-c:v", "libx264", "-pix_fmt", "yuv420p",
                    "-threads", "1", "-movflags", "+faststart", movie], input=pixels, check=True, timeout=45)
    with zipfile.ZipFile(left / "d-media.zip", "w") as archive:
        archive.write(webp, "photo.webp")
        archive.write(movie, "clip.mp4")
    # A valid free atom makes this a large, seekable MP4 without writing its padding.
    size = movie.stat().st_size
    padding = 512 * 1024**2
    with movie.open("ab") as file:
        file.write(struct.pack(">I4s", padding, b"free"))
        file.truncate(size + padding)
    return left, right, movie


def helpers(root):
    env = {**TOOL_ENV, "FARMA_GRAPHICS": "cells"}
    for name in ("ffmpeg", "ffprobe"):
        tool = shutil.which(name)
        if not tool:
            raise RuntimeError(f"{name} is required")
        wrapper = root / f"observe-{name}"
        log = root / f"{name}.jsonl"
        wrapper.write_text(f"""#!{sys.executable}
import json, os, sys
st = os.fstat(0)
with open({str(log)!r}, "a") as out:
    print(json.dumps([st.st_dev, st.st_ino]), file=out)
os.execv({tool!r}, [{tool!r}, *sys.argv[1:]])
""")
        wrapper.chmod(0o755)
        env["FARMA_" + name.upper()] = str(wrapper)
    player = root / "player with spaces"
    player.write_text(f"""#!{sys.executable}
import json, sys
with open({str(root / 'played.json')!r}, "w") as out:
    json.dump(sys.argv[1:], out)
""")
    player.chmod(0o755)
    env["FARMA_PLAYER"] = str(player)
    return env


def frame_color(term, start, channel):
    # Look only at RGB colors emitted for this frame. The classic panel palette
    # stays below this threshold on these solid test frames.
    def primary(data):
        for rgb in re.findall(rb"(?:38|48);2;(\d+);(\d+);(\d+)m", data):
            values = list(map(int, rgb))
            if values[channel] >= 245 and all(v < 16 for i, v in enumerate(values) if i != channel):
                return True
        return False
    raw_until(term, start, primary)


def cell_previews(binary, root, left, right, movie):
    env = helpers(root)
    with launch(binary, left, right, env=env) as term:
        term.wait_for("a-photo.gif")
        term.send(HOME + DOWN + CTRL_Q)
        term.wait_for("GIF image")
        term.wait_for("576 × 360")
        term.wait_for("▀")
        term.send(DOWN)
        term.wait_for("WebP image", absent="GIF image")
        term.send(b"\x1b=")
        term.wait_for("2×")
        term.send(b"\x1b=")
        term.wait_for("4×")
        term.send(b"\x1b-")
        term.wait_for("2×", absent="4×")
        term.send(b"\x1b0")
        term.wait_for("WebP image · Fit", absent="2×")

        term.send(DOWN)
        term.wait_for("Duration: 6.0 s", timeout=30)
        for keys, label, color in ((b"\x1b2", "3.000", 1), (b"\x1b3", "5.500", 2),
                                   (b"\x1b1", "0.000", 0)):
            at = len(term.output)
            term.send(keys)
            term.wait_for(f"Position: {label} s", timeout=30)
            frame_color(term, at, color)
        term.send(b"]")
        term.wait_for("Position: 0.500 s", timeout=30)
        term.send(b"[")
        term.wait_for("Position: 0.000 s", timeout=30)
        term.send(b"\x10")  # Ctrl+P
        deadline = time.monotonic() + 10
        played = root / "played.json"
        while not played.exists() and time.monotonic() < deadline:
            time.sleep(.02)
        assert json.loads(played.read_text()) == [str(movie)]
        assert b"\x1b_G" not in term.output, "cell renderer emitted a graphics command"
        for name in ("ffmpeg", "ffprobe"):
            records = (root / f"{name}.jsonl").read_text().splitlines()
            assert records and all(json.loads(row) == [movie.stat().st_dev, movie.stat().st_ino]
                                   for row in records), f"{name} did not use the original file"

        term.send(DOWN + ENTER)
        term.wait_for("clip.mp4")
        term.send(HOME + DOWN)
        term.wait_for("Duration: 6.0 s", timeout=30)
        term.send(b"\x10")
        term.wait_for("Extract the video with F5 before playback.")
        term.send(DOWN)
        term.wait_for("WebP image")
        term.send(F10)


def native_image(binary, left, right):
    def placed(data):
        return any(b"a=p" in opts for opts, _ in KITTY.findall(data))

    def deleted(data):
        return any(b"a=d" in opts for opts, _ in KITTY.findall(data))

    def png_from_transfer(data):
        chunks = [payload for _, payload in KITTY.findall(data) if payload]
        png = base64.b64decode(b"".join(chunks), validate=True)
        assert png[:8] == b"\x89PNG\r\n\x1a\n"
        return png

    def assert_poster(data, channel):
        png = png_from_transfer(data)
        width, height = struct.unpack(">2I", png[16:24])
        assert (width, height) == (320, 160), "native video preview lost detail"
        pixel = subprocess.check_output(
            ["ffmpeg", "-v", "error", "-i", "pipe:0", "-vf", "scale=1:1", "-frames:v", "1",
             "-f", "rawvideo", "-pix_fmt", "rgb24", "-threads", "1", "pipe:1"],
            input=png, timeout=15)
        assert len(pixel) == 3 and pixel[channel] >= 245
        assert all(v < 16 for i, v in enumerate(pixel) if i != channel)

    with launch(binary, left, right, env={**TOOL_ENV, "FARMA_GRAPHICS": "kitty"}) as term:
        term.wait_for("a-photo.gif")
        term.send(HOME + DOWN + DOWN + CTRL_Q)
        data = raw_until(term, 0, placed)
        png = png_from_transfer(data)
        assert struct.unpack(">2I", png[16:24]) == (576, 360), "native pixels lost detail"
        at = len(term.output)
        term.send(b"\x1b=")
        zoom = raw_until(term, at, placed)
        before = next(opts for opts, _ in KITTY.findall(data) if b"a=p" in opts)
        after = next(opts for opts, _ in KITTY.findall(zoom) if b"a=p" in opts)
        assert before != after, "zoom kept the same pixel placement"
        at = len(term.output)
        term.send(b"\x1bOP")  # F1
        raw_until(term, at, deleted)
        at = len(term.output)
        term.send(ESC)
        raw_until(term, at, placed)
        at = len(term.output)
        term.send(DOWN)  # Switch from the still image to the video poster.
        start = raw_until(term, at, placed, timeout=30)
        assert deleted(start)
        assert_poster(start, 0)
        at = len(term.output)
        term.send(b"\x1b2")
        middle = raw_until(term, at, placed, timeout=30)
        assert_poster(middle, 1)
        at = len(term.output)
        term.send(b"\x1b[A")
        still = raw_until(term, at, placed)
        assert deleted(still)
        assert struct.unpack(">2I", png_from_transfer(still)[16:24]) == (576, 360)
        at = len(term.output)
        term.send(CTRL_Q)
        raw_until(term, at, deleted)
        term.send(F10)

    env = {**TOOL_ENV, "FARMA_GRAPHICS": "auto", "TERM": "xterm-kitty",
           "SSH_CONNECTION": "127.0.0.1 22 127.0.0.1 22"}
    with launch(binary, left, right, env=env) as term:
        term.wait_for("a-photo.gif")
        term.send(HOME + DOWN + CTRL_Q)
        term.wait_for("GIF image")
        term.wait_for("▀")
        assert b"\x1b_G" not in term.output, "auto mode used Kitty graphics over SSH"
        term.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", type=Path, default=Path("target/debug/farma"))
    parser.add_argument("--fixture-ffmpeg", type=Path, help="encoder for generating fixtures; previews use ffmpeg on PATH")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-media-") as temp:
        root = Path(temp).resolve()
        left, right, movie = fixtures(root, args.fixture_ffmpeg)
        cell_previews(binary, root, left, right, movie)
        native_image(binary, left, right)
    print("GIF/WebP, zoom/fit, Kitty pixel transfer, archive previews, video seeking and player handoff passed.")

"""TGK focus, fallback, cancellation and real frame colours. Pass --tg /path/to/tg for live tests."""
import argparse
import base64
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import zipfile
from unittest.mock import patch

import pty_smoke

from pty_gallery import GRID, RIGHT, FULL, COMPARE, F3, ESC, F10, PHOTOS
from pty_media import KITTY, frame_color, raw_until
from pty_rich import CTRL_Q, ENTER
from pty_smoke import DOWN, HOME, INSERT, launch

PLAY = b"\x1b6"
# Two solid frames, 200 ms each, infinite loop. Generated with ImageMagick.
GIF = base64.b64decode(
    "R0lGODlhWgBCAPAAAP8AAAAAACH/C05FVFNDQVBFMi4wAwEAAAAh+QQAFAAAACwAAAAAWgBCAAACVYSPqcvtD6OctNq"
    "Ls968+w+G4kiW5omm6sq27gvH8kzX9o3n+s73/g8MCofEovGITCqXzKbzCY1Kp9Sq9YrNarfcrvcLDovH5LL5jE6r"
    "1+y2+w3XFQAAIfkEABQAAAAsAAAAAFoAQgCAAAD/AAAAAlWEj6nL7Q+jnLTai7PevPsPhuJIluaJpurKtu4Lx/JM1"
    "/aN5/rO9/4PDAqHxKLxiEwql8ym8wmNSqfUqvWKzWq33K73Cw6Lx+Sy+YxOq9fstvsN1xUAADs=")


def fixtures(root):
    left, right = root / "shots", root / "out"
    left.mkdir()
    right.mkdir()
    (left / "A 雪.gif").write_bytes(GIF)
    movie = left / "B $clip.mp4"
    pixels = b"".join(c * (128 * 64 * 10) for c in (b"\xff\0\0", b"\0\xff\0", b"\0\0\xff"))
    subprocess.run(["ffmpeg", "-v", "error", "-f", "rawvideo", "-pixel_format", "rgb24",
                    "-video_size", "128x64", "-framerate", "10", "-i", "pipe:0",
                    "-c:v", "mpeg4", "-pix_fmt", "yuv420p", "-threads", "1", movie],
                   input=pixels, check=True, timeout=25)
    (left / "C.png").write_bytes(PHOTOS["A.png"])
    # At 2x device scale, cropping the raster at its CSS size loses the green corner.
    (left / "D.svg").write_text('<svg xmlns="http://www.w3.org/2000/svg" width="100" height="60">'
                                '<rect width="100" height="60" fill="#ff0000"/>'
                                '<rect x="60" y="36" width="40" height="24" fill="#00ff00"/></svg>')
    with zipfile.ZipFile(left / "E.zip", "w") as archive:
        archive.writestr("member.gif", GIF)
    return left, right


def fixture_server(root):
    helper = root / "tg fixture"
    helper.write_text(f"""#!{sys.executable}
import os, json, sys, base64, time
from pathlib import Path
assert sys.argv[1:] == ['serve', '--cache', 'cache']
assert os.environ.get('TGK_SCALE') == '1'
log = Path({str(root / 'calls')!r})
mode = os.environ.get('FIXTURE_MODE')
def emit(event, **fields):
    print(json.dumps(dict(event=event,view='farma',**fields)),flush=True)
emit('hello',protocol='1.3',cell=dict(width=8,height=16))
assert json.loads(input())['as']=='png'
count=0
for line in sys.stdin:
    msg=json.loads(line)
    if msg['op']=='open':
        assert list(msg['spec'])==['image']
        path=Path(msg['spec']['image'])
        assert path.name in ('picture.img','frame.png','picture.svg') and path==Path(path.name)
        data=path.read_bytes()
        with log.open('a') as out:
            print(json.dumps([os.getpid(),os.getcwd(),path.name]),file=out)
        if mode=='hang': time.sleep(40)
        if mode=='broken':
            emit('frame',frame=1,png='bad')
            break
    else:
        assert msg['op']=='ack' and msg['credit'] and msg['shown'] and msg['frame']==count
        time.sleep(0.15)
    count+=1
    if path.name=='frame.png':
        assert data.startswith(b'\\x89PNG')
        png=data
    else:
        png={PHOTOS['C.png']!r} if count%2 else {PHOTOS['A.png']!r}
    emit('frame',frame=count,png=base64.b64encode(png).decode())
""")
    helper.chmod(0o700)
    return helper


def settings(tg):
    return dict(FARMA_GRAPHICS="tgk", FARMA_TGK=str(tg), TERM_PROGRAM="", NO_COLOR="", COLORTERM="truecolor")


def fallback(binary, root, panes, fake):
    env = settings(fake)
    for change in ({"FARMA_TGK": ""}, {"FARMA_TGK": "relative"}, {"FARMA_GRAPHICS": "cells"}):
        with launch(binary, *panes, env={**env, **change}) as term:
            term.wait_panels()
            term.send(HOME + DOWN + CTRL_Q)
            term.wait_for("GIF image")
            frame_color(term, 0, 0)
            assert not (root / "calls").exists()
            term.send(F10)
    with launch(binary, *panes, env=dict(env, FIXTURE_MODE="broken")) as term:
        term.wait_panels()
        term.send(HOME + DOWN + CTRL_Q)
        term.wait_for("TGK unavailable")
        frame_color(term, 0, 0)
        term.send(F10)
    with launch(binary, *panes, env=dict(env, FIXTURE_MODE="hang")) as term:
        term.wait_panels()
        term.send(HOME + DOWN + CTRL_Q)
        term.wait_for("Stop preview")
        log = root / "calls"
        deadline = time.monotonic() + 4
        while len(log.read_text().splitlines()) < 2 and time.monotonic() < deadline:
            time.sleep(.02)
        pid, folder, _ = json.loads(log.read_text().splitlines()[1])
        assert Path(folder).is_dir()
        term.send(DOWN)
        term.wait_for("Play preview", timeout=4)
        deadline = time.monotonic() + 2
        while Path(folder).exists() and time.monotonic() < deadline:
            time.sleep(.02)
        assert not Path(folder).exists()
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            pass
        else:
            raise AssertionError("cancelled TGK still running")
        term.send(DOWN * 3 + ENTER)
        term.wait_for("member.gif")
        term.send(HOME + DOWN)
        term.wait_for("GIF image", absent="Stop preview")
        assert len(log.read_text().splitlines()) == 2
        term.send(F10)


def narrow_and_native(binary, panes, fake):
    env = settings(fake)
    with patch.object(pty_smoke, "COLS", 48), launch(
            binary, *panes, env=dict(env, LC_ALL="ja_JP.UTF-8")) as term:
        term.wait_for("A 雪.gif")
        term.send(HOME + DOWN + FULL)
        term.wait_for("Alt+6 プレビュー停止")
        term.send(PLAY)
        term.wait_for("Alt+6 プレビュー再生")
        term.send(ESC)
        term.wait_for("A 雪.gif", absent="Alt+6")
        term.send(F10)

    with patch.dict(os.environ, {}, clear=False):
        for key in ("SSH_CLIENT", "SSH_CONNECTION", "SSH_TTY", "TMUX", "STY"):
            os.environ.pop(key, None)
        with launch(binary, *panes, env=dict(env, TERM="xterm-kitty")) as term:
            term.wait_panels()
            term.send(HOME + DOWN + CTRL_Q)
            data = raw_until(term, 0, lambda b: b.count(b"a=d,d=I") >= 2)
            # While a replacement uploads and is placed, the previous frame must stay visible.
            visible = set()
            for opts, _ in KITTY.findall(data):
                fields = dict(field.split(b"=", 1) for field in opts.split(b","))
                if fields.get(b"a") == b"t":
                    assert fields[b"i"] not in visible
                elif fields.get(b"a") == b"p":
                    visible.add(fields[b"i"])
                elif fields.get(b"a") == b"d":
                    visible.remove(fields[b"i"])
                    assert visible, "animation removed the displayed frame before placing its successor"
            pos = len(term.output)
            term.send(CTRL_Q)
            raw_until(term, pos, lambda b: b"a=d,d=I" in b)
            term.send(F10)


def motion(binary, root, panes, tg, live):
    env = settings(tg)
    env["TGK_SCALE"] = "2"
    with launch(binary, *panes, env=env) as term:
        term.wait_panels()
        term.send(HOME + DOWN + CTRL_Q)
        term.wait_for("Alt+6 Stop preview")
        frame_color(term, 0, 2)
        term.send(PLAY)
        term.wait_for("Alt+6 Play preview")
        term.send(DOWN)
        term.wait_for("Position: 0.000 s")
        pos = len(term.output)
        term.send(PLAY)
        frame_color(term, pos, 1)
        term.wait_for("Stop preview")
        frame_color(term, pos, 2)
        term.wait_for("Play preview", absent="Stop preview")
        term.send(b"\x1b2")
        term.wait_for("Position: 1.500 s")
        pos = len(term.output)
        term.send(PLAY)
        frame_color(term, pos, 2)
        term.send(PLAY)
        term.wait_for("Play preview")
        term.wait_for("Position: 1.500 s")
        term.send(DOWN)
        term.wait_for("PNG image")
        term.wait_for("TGK ")
        if live:
            pos = len(term.output)
            term.send(DOWN)
            term.wait_for("SVG image")
            frame_color(term, pos, 1)
        term.send(F10)

    profile = root / "profile"
    profile.mkdir(exist_ok=True)
    (profile / "config.toml").write_text('[panels]\nmedia_play="Alt+7"\n')
    alt = b"\x1b7"
    with launch(binary, *panes, env=dict(env, FARMA_HOME=str(profile))) as term:
        term.wait_panels()
        term.send(GRID + HOME + RIGHT)
        term.wait_for("Alt+7 Stop preview")
        frame_color(term, 0, 2)
        term.send(RIGHT)
        term.wait_for("Alt+7 Play preview")
        for mode, title in ((b"", "Thumbnails"), (F3, "Photo · Fit"), (FULL, "Full-screen preview")):
            term.send(mode)
            term.wait_screen(title, lambda s: title in s and "Alt+7 Play preview" in s)
            pos = len(term.output)
            term.send(alt)
            term.wait_for("Alt+7 Stop preview")
            frame_color(term, pos, 1)
            term.send(alt)
            term.wait_for("Alt+7 Play preview")
        term.send(ESC)
        term.wait_for("Photo · Fit")
        term.send(ESC)
        term.wait_for("Thumbnails")
        term.send(HOME + RIGHT + INSERT * 2 + COMPARE)
        term.wait_for("Compare two shots")
        term.wait_for("Alt+7 Stop preview")
        term.send(b"\t")
        term.wait_for("Alt+7 Play preview")
        term.send(ESC)
        term.wait_for("2 selected")
        term.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("--tg", type=Path, help="Also test the installed TGK runtime")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-tgk-") as temp:
        root = Path(temp)
        panes = fixtures(root)
        fake = fixture_server(root)
        fallback(binary, root, panes, fake)
        narrow_and_native(binary, panes, fake)
        motion(binary, root, panes, fake, False)
        print("Fixture TGK playback, remapping, selection, archive, cancellation and fallback passed.",flush=True)
        if args.tg:
            motion(binary, root, panes, args.tg.resolve(strict=True), True)
            print("Live TGK still, SVG, GIF and FFmpeg video frames passed in Quick View and gallery.")

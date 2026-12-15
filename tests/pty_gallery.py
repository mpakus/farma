"""Exercise thumbnail panels and photo review with disposable independently encoded images."""
from pathlib import Path
import os
import re
import struct
import sys
import tempfile
import time
from unittest.mock import patch
import zipfile
import zlib

import pty_smoke
from pty_media import KITTY, frame_color, raw_until
from pty_panel_viewer import ENTER, ESC, F3, F9, F10, panel_command
from pty_rich import TOOL_ENV
from pty_smoke import DOWN, END, F5, HOME, INSERT, launch

LEFT, RIGHT, UP = b"\x1b[D", b"\x1b[C", b"\x1b[A"
F6, F8, SHIFT_F8 = b"\x1b[17~", b"\x1b[19~", b"\x1b[19;2~"
GRID = F9 + HOME + DOWN * 2 + ENTER
FULL, COMPARE = b"\x1b4", b"\x1b5"
CELLS = {**TOOL_ENV, "FARMA_GRAPHICS": "cells"}


def png(rgb):
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))
    header = struct.pack(">2I5B", 96, 48, 8, 2, 0, 0, 0)
    pixels = zlib.compress((b"\0" + bytes(rgb) * 96) * 48)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", pixels) + chunk(b"IEND", b"")


PHOTOS = {"A.png": png((255, 0, 0)), "B.PNG": png((0, 255, 0)), "C.png": png((0, 0, 255))}


def panes(root, case):
    left, right = root / case, root / (case + "-out")
    left.mkdir()
    right.mkdir()
    for name, data in PHOTOS.items():
        (left / name).write_bytes(data)
    return left, right


def contents(folder):
    return {p.name: p.read_bytes() for p in folder.iterdir()}


def review(term):
    term.send(GRID)
    term.wait_screen("three image tiles", lambda s: "Thumbnails" in s and
                     "▀" in s and "[ ]C.png" in s and "…" not in "".join(s.splitlines()[3:-5]))
    term.send(HOME + RIGHT + INSERT * 2 + F3)
    term.wait_screen("C enlarged and A+B marked", lambda s: "Photo · Fit" in s
                     and "[ ]C.png" in s and "2 selected" in s and "▀" in s)


def selection(binary, root):
    left, right = panes(root, "selection")
    (left / "B.txt").write_text("plain")
    with launch(binary, left, right, env=CELLS) as t:
        t.wait_panels()
        t.send(GRID + HOME + RIGHT + INSERT * 2 + RIGHT + F3)
        t.wait_screen("enlarge C", lambda s: "Photo · Fit" in s and "2 selected" in s
                      and "[ ]C.png" in s and "selection-out" in s and "▀" in s)
        start = len(t.output)
        t.send(LEFT)
        t.wait_for("[+]B.PNG", absent="[ ]C.png")
        frame_color(t, start, 1)
        start = len(t.output)
        t.send(RIGHT + b"\x1b=")
        t.wait_for("Photo · 2×")
        frame_color(t, start, 2)
        t.send(F8)
        t.wait_for("Move 2 selected items to Trash?")
        t.send(ESC)
        t.wait_for("2 selected", absent="Move to Trash")
        t.send(F5)
        t.wait_for("Copy selection")
        t.send(ENTER)
        t.wait_for("Copy finished · 2 copied")
        assert contents(right) == {k: v for k, v in PHOTOS.items() if k != "C.png"}
        assert contents(left) == {**PHOTOS, "B.txt": b"plain"}
        t.send(ESC)
        t.wait_for("[+]A.png", absent="Photo ·")
        panel_command(t, "Full")
        t.wait_for("2 selected", absent="Thumbnails")
        t.wait_selected("C.png")
        t.send(GRID + b"\t" + GRID)
        t.wait_screen("independent grids", lambda s: s.count("Thumbnails") == 2 and
                      "Names only" not in s and s.count("A.png") >= 2)
        t.send(b"\x15")  # swap
        t.wait_screen("focus follows destination", lambda s: "selection-out" in s.splitlines()[1][:70])
        t.send(F10)


def actions(binary, root):
    left, right = panes(root, "move")
    with launch(binary, left, right, env=CELLS) as t:
        t.wait_panels()
        review(t)
        t.send(F6)
        t.wait_for("Move selection")
        t.send(ESC)
        t.wait_for("2 selected", absent="Move selection")
        assert contents(left) == PHOTOS and not contents(right)
        t.send(F6 + ENTER)
        t.wait_for("Move finished · 2 moved")
        assert contents(right) == {k: v for k, v in PHOTOS.items() if k != "C.png"}
        assert contents(left) == {"C.png": PHOTOS["C.png"]}
        t.send(F10)

    left, right = panes(root, "delete")
    profile = root / "profile"
    profile.mkdir()
    (profile / "config.toml").write_text('use_trash = false\n[panels]\nview = "Ctrl+W"\n')
    (left / "D.png").write_bytes(PHOTOS["A.png"])
    with launch(binary, left, right, env={**CELLS, "FARMA_HOME": str(profile)}) as t:
        t.wait_panels()
        t.send(GRID + HOME + RIGHT + INSERT * 2 + b"\x17")
        t.wait_for("Photo · Fit")
        t.send(SHIFT_F8)
        t.wait_for("Permanently delete")
        t.send(b"y")
        t.wait_for("Delete finished · 1 deleted")
        t.wait_screen("next photo with marks", lambda s: "[ ]D.png" in s and "2 selected" in s
                      and "Photo · Fit" in s)
        assert contents(left) == {"A.png": PHOTOS["A.png"], "B.PNG": PHOTOS["B.PNG"],
                                  "D.png": PHOTOS["A.png"]}
        t.send(F8)
        t.wait_for("Delete 2 item(s)")
        t.send(b"y")
        t.wait_for("Delete finished · 2 deleted")
        assert contents(left) == {"D.png": PHOTOS["A.png"]}
        t.send(F10)


def contexts(binary, root):
    left, right = panes(root, "contexts")
    (left / "notes.txt").write_text("ordinary viewer")
    with launch(binary, left, right, env=CELLS) as t:
        t.wait_panels()
        t.send(GRID + HOME + RIGHT + b"ac" + LEFT + b"b")
        t.wait_for(">abc")
        t.send(ESC)
        t.wait_selected("A.png")
        t.send(F9 + RIGHT + ENTER)  # Files → View
        t.wait_for("Photo · Fit")
        t.send(b" ")
        t.wait_for("[+]A.png")
        t.send(INSERT)
        t.wait_for("[ ]B.PNG", absent="1 selected")
        t.send(F5 + ENTER)
        t.wait_for("Copy finished · 1 copied")
        assert contents(right) == {"B.PNG": PHOTOS["B.PNG"]}
        t.send(ESC)
        t.wait_for("Thumbnails", absent="Photo ·")
        t.send(END + F3)
        t.wait_for("ordinary viewer", absent="Thumbnails")
        t.send(ESC)
        t.wait_for("Thumbnails", absent="ordinary viewer")
        t.send(F10)


def fullscreen(binary, root):
    left, right = panes(root, "fullscreen")
    with launch(binary, left, right, env=CELLS) as t:
        t.wait_panels()
        review(t)  # A and B marked, C enlarged.
        start = len(t.output)
        t.send(COMPARE)
        t.wait_screen("pair excludes cursor", lambda s: "Compare two shots · Fit" in s
                      and "[+]A.png" in s and "[+]B.PNG" in s and "C.png" not in s)
        frame_color(t, start, 0)
        frame_color(t, start, 1)
        t.send(F8 + F5 + b"\t " + b"\x1b=")
        t.wait_screen("shared zoom and frozen pair", lambda s: "2× · 1 selected" in s
                      and "[+]A.png" in s and "[ ]B.PNG" in s)
        t.send(ESC)
        t.wait_screen("back on C", lambda s: "[ ]C.png" in s and "Photo · Fit" in s)
        t.send(COMPARE)
        t.wait_screen("one mark plus C", lambda s: "[+]A.png" in s
                      and "[ ]C.png" in s and "B.PNG" not in s and "Compare two shots · Fit" in s)
        t.send(ESC)
        t.wait_for("Photo · Fit")
        t.send(FULL)
        t.wait_for("Full-screen preview", absent="fullscreen-out")
        t.send(COMPARE)
        t.wait_for("Compare two shots · Fit")
        t.send(ESC)
        t.wait_screen("return to full-screen C", lambda s: "[ ]C.png" in s and "Full-screen preview" in s)
        t.send(LEFT + INSERT)
        t.wait_screen("mark B and advance", lambda s: "[ ]C.png" in s and "2 selected" in s)
        t.send(SHIFT_F8)
        t.wait_for("Move to Trash")
        t.send(ESC)
        t.wait_for("Full-screen preview", absent="Move to Trash")
        t.send(F6)
        t.wait_for("Move selection")
        t.send(ESC)
        t.wait_for("Full-screen preview", absent="Move selection")
        assert contents(left) == PHOTOS and not contents(right)
        t.send(F5 + ENTER)
        t.wait_for("Copy finished · 2 copied")
        assert contents(right) == {k: PHOTOS[k] for k in ("A.png", "B.PNG")}
        t.send(LEFT)
        t.wait_screen("review survives refresh", lambda s: "Full-screen preview" in s and "B.PNG" in s)
        t.send(ESC)
        t.wait_for("Photo · Fit")
        t.send(F10)


def review_bindings(binary, root):
    def open_and_close(keys, title):
        t.send(keys)
        # Wait for the entire review footer. A partial redraw can still contain
        # the old panel key bar, making the following Esc race the next F9.
        t.wait_screen(title, lambda s: title in s.splitlines()[-1] and "8Delete" not in s
                      and s.rstrip().endswith("· Esc") and "▀" in s)
        t.send(ESC)
        t.wait_panels(absent=title)

    left, right = panes(root, "bindings")
    profile = root / "review-profile"
    profile.mkdir()
    (profile / "config.toml").write_text(
        '[panels]\ngallery_fullscreen="Alt+7"\ngallery_compare="Alt+8"\n')
    with launch(binary, left, right, env={**CELLS, "FARMA_HOME": str(profile)}) as t:
        t.wait_panels()
        t.send(HOME + DOWN + b"\x1b8")
        t.wait_for("Mark two photos")
        open_and_close(INSERT + b"\x1b8", "Compare two shots · Fit")
        open_and_close(b"\x1b7", "Full-screen preview · Fit")
        open_and_close(F9 + RIGHT + END + UP + ENTER, "Compare two shots · Fit")
        open_and_close(F9 + RIGHT + END + UP * 2 + ENTER, "Full-screen preview · Fit")
        t.send(F10)


def navigation(binary, root):
    left, right = panes(root, "layout")
    (left / "D.png").write_bytes(b"bad image")
    (left / "E.png").symlink_to(left / "A.png")
    with zipfile.ZipFile(left / "Z.zip", "w") as archive:
        archive.writestr("inside.png", PHOTOS["C.png"])
    with launch(binary, left, right, env=CELLS) as t:
        t.wait_panels()
        t.send(GRID)
        screen = t.wait_for("No preview")
        rows = screen.splitlines()
        row = next(i for i, line in enumerate(rows) if "[ ]B.PNG" in line)
        col = rows[row].index("[ ]B.PNG")
        t.send(f"\x1b[<0;{col+1};{row+1}M".encode())
        t.wait_for("[+]B.PNG")
        t.send(f"\x1b[<0;{col+5};{row-1}M".encode())
        t.wait_for("Photo · Fit")
        t.wait_selected("B.PNG")
        t.send(ESC)
        t.wait_for("Thumbnails", absent="Photo ·")
        t.send(HOME + DOWN)
        t.wait_selected("C.png")
        t.send(UP + b"\x1b=" + DOWN)
        t.wait_selected("B.PNG")
        t.send(END + ENTER)
        t.wait_for("inside.png", absent="Thumbnails")
        t.send(HOME + DOWN + FULL)
        t.wait_for("Thumbnails require a local folder.")
        t.send(GRID)
        t.wait_for("Thumbnails require a local folder.")
        t.send(HOME + DOWN + F5 + ENTER)
        t.wait_for("Copy finished · 1 copied")
        assert contents(right) == {"inside.png": PHOTOS["C.png"]}
        t.send(HOME + ENTER)
        t.wait_for("1 selected", absent="ZIP archive")
        t.send(HOME)
        t.wait_for("[+]B.PNG")
        t.send(F10)

    with patch.object(pty_smoke, "COLS", 48), launch(
        binary, left, right, env={**CELLS, "LC_ALL": "ja_JP.UTF-8"}
    ) as t:
        t.wait_for("A.png")
        t.send(GRID + HOME + RIGHT + F3)
        t.wait_for("写真 ·")
        t.send(ESC)
        t.wait_for("サムネイル")
        t.send(INSERT + COMPARE)
        screen = t.wait_screen("narrow stacked comparison", lambda s: "2 枚を比較" in s
                               and "[+]A.png" in s and "[ ]B.PNG" in s)
        assert not any("A.png" in row and "B.PNG" in row for row in screen.splitlines())
        t.send(ESC)
        t.wait_for("サムネイル")
        t.send(F10)


def native(binary, root):
    def ids(data, action):
        return {re.search(rb"i=(\d+)", opts)[1] for opts, _ in KITTY.findall(data)
                if opts.startswith(action)}
    left, right = panes(root, "native")
    with launch(binary, left, right, env={**TOOL_ENV, "FARMA_GRAPHICS": "kitty"}) as t:
        t.wait_panels()
        t.send(GRID)
        first = raw_until(t, 0, lambda b: len(ids(b, b"a=p")) == 3)
        placed = ids(first, b"a=p")
        assert placed == ids(first, b"a=t")
        start = len(t.output)
        t.send(F9)
        raw_until(t, start, lambda b: ids(b, b"a=d") == placed)
        start = len(t.output)
        t.send(ESC)
        raw_until(t, start, lambda b: len(ids(b, b"a=p")) == 3)
        start = len(t.output)
        t.send(HOME + RIGHT + INSERT * 2 + COMPARE)
        pair = raw_until(t, start, lambda b: len(ids(b, b"a=p")) == 2)
        assert ids(pair, b"a=t") == ids(pair, b"a=p")
        start = len(t.output)
        t.send(FULL)
        single = raw_until(t, start, lambda b: len(ids(b, b"a=p")) == 1
                           and ids(b, b"a=d") == ids(pair, b"a=p"))
        start = len(t.output)
        t.send(ESC)
        raw_until(t, start, lambda b: ids(b, b"a=d") == ids(single, b"a=p"))
        t.send(F10)


def cancellation(binary, root):
    left, right = panes(root, "cancel")
    source = left / "0.heic"
    source.write_bytes(b"\0\0\0\x18ftypheic" + bytes(12))
    marker = root / "helper-started"
    helper = root / "slow decoder"
    helper.write_text(f"""#!{sys.executable}
import os, time
assert os.fstat(0).st_ino == {source.stat().st_ino}
with open({str(marker)!r}, "w") as out:
    out.write(os.getcwd())
time.sleep(20)
""")
    helper.chmod(0o755)
    with launch(binary, left, right, env={**CELLS, "FARMA_HEIF_THUMBNAILER": str(helper)}) as t:
        t.wait_panels()
        t.send(HOME + DOWN + FULL)
        t.wait_for("Full-screen preview")
        deadline = time.monotonic() + 3
        while (not marker.exists() or not marker.stat().st_size) and time.monotonic() < deadline:
            time.sleep(.02)
        scratch = Path(marker.read_text())
        assert scratch.is_dir()
        t.send(RIGHT)
        t.wait_screen("next image", lambda s: "[ ]A.png" in s and "▀" in s, timeout=3)
        deadline = time.monotonic() + 3
        while scratch.exists() and time.monotonic() < deadline:
            time.sleep(.02)
        assert not scratch.exists(), "cancelled helper scratch directory survived"
        t.send(ESC)
        t.wait_panels()
        t.send(F10)


def scrolling(binary, root):
    left, right = panes(root, "scroll")
    for i in range(10_000):
        os.link(left / "A.png", left / f"frame{i:04}.png")
    with launch(binary, left, right, env=CELLS) as t:
        t.wait_panels()
        t.send(GRID + (END + HOME) * 5 + END + F3)
        t.wait_screen("last image", lambda s: "[ ]frame9999.png" in s and "Photo · Fit" in s and "▀" in s)
        (left / "frame9999.png").unlink()
        (left / "frame9999.png").write_bytes(b"replaced")
        t.send(b"\x12")
        t.wait_for("No preview", absent="▀")
        t.send(F10)


if __name__ == "__main__":
    executable = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-gallery-") as tmp:
        for check in (selection, actions, contexts, fullscreen, review_bindings, navigation,
                      native, cancellation, scrolling):
            check(executable, Path(tmp))
    print("Thumbnail grids, full-screen review, comparison, remaps, file operations, ZIP, mouse and Kitty passed.")

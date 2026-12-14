"""Exercise Far panel geometry, focus and range selection through terminal input."""
from pathlib import Path
import sys
import tempfile
import zipfile

import pty_smoke as pty
from pty_smoke import DOWN, END, F5, HOME, INSERT, launch

QUIT, ENTER, ESC = b"\x1b[21~", b"\r", b"\x1b"
LEFT, RIGHT = b"\x1b[1;5D", b"\x1b[1;5C"
SHORT, TALL = b"\x1b[1;5A", b"\x1b[1;5B"
ACTIVE_SHORT, ACTIVE_TALL = b"\x1b[1;6A", b"\x1b[1;6B"
WIDTH, HEIGHT = b"\x1b[1;7D", b"\x1b[1;7A"
TOGGLE_LEFT, TOGGLE_RIGHT = b"\x1b[1;5P", b"\x1b[1;5Q"
PASSIVE, CONSOLE, KEYS = b"\x10", b"\x0f", b"\x02"
SWAP, REFRESH, SAME = b"\x15", b"\x12", b"\x1b[115;7u"
UP_MARK, DOWN_MARK = b"\x1b[1;2A", b"\x1b[1;2B"
FIRST_MARK, LAST_MARK = b"\x1b[1;2H", b"\x1b[1;2F"
PGUP_MARK, PGDN_MARK = b"\x1b[5;2~", b"\x1b[6;2~"
RESTORE = b"\x1b[114;7u"
COMMANDS = b"\x1b[20~" + b"\x1b[C" * 2


def layout(binary, root):
    left, right = root / "left", root / "right"
    left.mkdir()
    right.mkdir()
    (left / "alpha").touch()
    (right / "beta").touch()
    with launch(binary, left, right) as t:
        t.wait_panels()

        def border(keys, row, text, column=0):
            t.send(keys)
            t.wait_screen(f"{text} at {row},{column}",
                          lambda s: s.split("\n")[row].startswith(text, column))

        border(RIGHT * 3, 1, "╗╔", 42)
        # Column 41 moved from the right to the left panel.
        t.send(b"\x1b[<0;42;5M")
        t.wait_selected("alpha")
        border(LEFT, 1, "╗╔", 41)
        border(WIDTH, 1, "╗╔", 39)
        border(SHORT * 2, 20, "╝╚", 39)
        border(ACTIVE_SHORT, 19, "╚")
        border(ACTIVE_TALL, 20, "╝╚", 39)
        border(TALL, 21, "╝╚", 39)
        border(HEIGHT, 22, "╝╚", 39)
        border(KEYS, 23, "╝╚", 39)
        t.send(KEYS)
        t.wait_for("10Quit")
        t.send(PASSIVE)
        t.wait_for("alpha", absent="beta")
        t.send(b"\t" + CONSOLE)
        t.wait_for("left>", absent="alpha")
        t.send(CONSOLE)
        t.wait_for("alpha", absent="beta")
        t.send(TOGGLE_RIGHT)
        t.wait_for("beta")
        t.send(TOGGLE_LEFT)
        t.wait_for("right>", absent="alpha")
        t.send(TOGGLE_RIGHT)
        t.wait_for("right>", absent="beta")
        t.send(TOGGLE_LEFT)
        t.wait_for("left>", absent="beta")
        t.send(TOGGLE_RIGHT)
        t.wait_for("beta")
        t.send(SWAP)
        t.wait_screen("swapped", lambda s: "beta" in s.splitlines()[4][:40] and "left>" in s)
        # F9 starts on Right after the swap.
        t.send(b"\x1b[20~" + b"\x1b[D" * 2 + DOWN + ENTER)
        t.wait_screen("menu swap", lambda s: "alpha" in s.splitlines()[4][:40] and "left>" in s)
        (left / "fresh").touch()
        (right / "passive").touch()
        t.send(REFRESH)
        t.wait_for("fresh", absent="passive")
        t.send(HOME + DOWN + INSERT + SAME)
        t.wait_screen("same folder and cursor", lambda s: s.count("fresh") >= 4 and "beta" not in s)
        t.wait_for("1 selected")
        t.send(b"\t" + INSERT + SAME)
        t.wait_screen("matching folder keeps both sets of marks", lambda s: s.count("1 selected") == 2)
        t.send(QUIT)


def ranges(binary, root, archive):
    left = root / ("zip" if archive else "local")
    right = root / (left.name + "-out")
    left.mkdir()
    right.mkdir()
    files = {c: (c + " data").encode() for c in "ABCDE"}
    if archive:
        with zipfile.ZipFile(left / "test.zip", "w") as z:
            for name, data in files.items():
                z.writestr(name, data)
    else:
        for name, data in files.items():
            (left / name).write_bytes(data)
    with launch(binary, left, right) as t:
        t.wait_panels()
        if archive:
            t.send(HOME + DOWN + ENTER)
            t.wait_for("ZIP archive")
        t.send(HOME + DOWN + DOWN_MARK * 2)
        t.wait_for("2 selected")
        t.wait_selected("C")
        t.send(END + UP_MARK)
        t.wait_for("3 selected")
        t.send(HOME + DOWN + DOWN_MARK * 2)
        t.wait_for("1 selected")
        t.send(RESTORE)
        t.wait_for("3 selected")
        t.send(HOME + DOWN * 3 + LAST_MARK)
        t.wait_for("5 selected")
        t.send(END + FIRST_MARK)
        t.wait_selected("..")
        t.send(HOME + DOWN + DOWN_MARK * 2)
        t.wait_for("2 selected")
        t.send(F5)
        t.wait_for("Copy 2 item(s)" if archive else "Copy selection")
        t.send(ESC)
        t.wait_for("2 selected", absent="Copy 2 item(s)" if archive else "Copy selection")
        assert not list(right.iterdir())
        t.send(F5 + ENTER)
        t.wait_for("Copy finished · 2 copied")
        assert {f.name: f.read_bytes() for f in right.iterdir()} == {c: files[c] for c in "AB"}
        if archive:
            with zipfile.ZipFile(left / "test.zip", "w") as z:
                z.writestr("replacement", "content")
            t.send(REFRESH)
            t.wait_for("replacement", absent="2 selected")
            t.send(END + SAME)
            t.wait_screen("opposite archive and entry", lambda s: s.count("replacement") >= 4)
        t.send(QUIT)


def pages(binary, root):
    left = root / "pages"
    left.mkdir()
    for i in range(40):
        (left / f"entry{i:02}").touch()
    profile = root / "profile"
    profile.mkdir()
    (profile / "config.toml").write_text('[panels]\ndivider_left="Ctrl+Alt+V"\nrange_down="Ctrl+Alt+W"\n')
    with launch(binary, left, root, env={"FARMA_HOME": str(profile)}) as t:
        t.wait_panels()
        t.send(LEFT + b"\x1b[118;7u")
        t.wait_screen("remapped divider", lambda s: s.split("\n")[1][38:40] == "╗╔")
        t.send(HOME + DOWN + PGDN_MARK)
        t.wait_for("16 selected")
        t.wait_selected("entry16")
        t.send(END + PGUP_MARK)
        t.wait_for("32 selected")
        t.wait_selected("entry23")
        t.send(PASSIVE)
        t.wait_for("entry23", absent="profile")
        t.send(PASSIVE)
        t.wait_for("profile")
        t.wait_selected("entry23")
        t.send(b"\x1b[119;7u")
        t.wait_for("33 selected")
        t.send(QUIT)


def localized(binary, root):
    pty.COLS, pty.ROWS = 44, 12
    with launch(binary, root / "left", root / "right", env={"LC_ALL": "ja_JP.UTF-8"}) as t:
        t.wait_for("設定")
        t.send(COMMANDS + END)
        t.wait_for("下のページまで選択")
        t.send(ESC + RIGHT * 4)
        t.wait_screen("Japanese split", lambda s: "╗╔" in s.split("\n")[1] and "下のページまで選択" not in s)
        t.send(QUIT)


if __name__ == "__main__":
    exe = Path(sys.argv[1]).resolve(strict=True)
    pty.ROWS, pty.COLS = 25, 80
    with tempfile.TemporaryDirectory(prefix="farma-layout-") as work:
        root = Path(work)
        layout(exe, root)
        for archive in (False, True):
            ranges(exe, root, archive)
        pages(exe, root)
        localized(exe, root)
    print("Panel sizing, focus, visibility, swap, reread, same folder, remaps and local/ZIP range selection passed.")

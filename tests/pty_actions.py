"""P07 and P08 through the normal terminal dispatch and profile storage."""
import json
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_smoke import HOME, DOWN, END, INSERT, launch
from pty_editor import open_editor, ESC, ENTER, F2, F10, F11, CTRL_Z, CTRL_Y

RECORD = b"\x1b[46;5u"
PLAY = b"\x1b[107;7u"


def action(t, row):
    t.send(F11)
    t.wait_for("Editor actions")
    t.send(HOME + DOWN * row + ENTER)
    t.wait_for("Ln ", absent="Editor actions")


def editor(exe, root):
    note = root / "text.txt"
    note.write_bytes("«straße [雪]»\r\n".encode())
    with launch(exe, root, root) as t:
        open_editor(t, note.name)
        action(t, 0)
        t.wait_for("Ln 1, Col 12")
        action(t, 1)
        action(t, 2)
        t.wait_for("«STRASSE [雪]»")
        t.send(CTRL_Z)
        t.wait_for("«straße [雪]»")
        t.send(CTRL_Y + F2)
        t.wait_for("Saved")
        t.send(ESC)
        t.wait_panels(absent="Ln 1")
        t.send(F10)
    assert note.read_bytes() == "«STRASSE [雪]»\r\n".encode()
    note.write_bytes(b"  one  two\r\n  three\r\n\r\nlast\r\n")
    with launch(exe, root, root) as t:
        open_editor(t, note.name)
        action(t, 4)
        t.wait_for("one two three")
        t.send(CTRL_Z)
        t.wait_for("one  two")
        t.send(CTRL_Y + F2)
        t.wait_for("Saved")
        t.send(ESC)
        t.wait_panels(absent="Ln 1")
        t.send(F10)
    assert note.read_bytes() == b"  one two three\r\n\r\nlast\r\n"


EXTENSION = '''
import json, struct, sys, time
def read():
    raw = sys.stdin.buffer
    size, = struct.unpack(">I", raw.read(4))
    return json.loads(raw.read(size))
def send(result):
    data = json.dumps(result).encode()
    sys.stdout.buffer.write(struct.pack(">I", len(data)) + data)
    sys.stdout.buffer.flush()
assert read()["major"] == 1
send({"major":1})
request = read()
assert request["method"] == "editor.action"
assert request["text"] == "雪" and "path" not in request
mode = sys.argv[1]
if mode == "slow":
    time.sleep(8)
send(dict(revision=request["revision"] + int(mode == "stale"),
          start_byte=request["start_byte"] - int(mode == "outside"),
          end_byte=request["end_byte"], replacement="OK"))
'''


def extension(exe, root):
    note = root / "text.txt"
    for mode in ("stale", "outside", "slow", "ok"):
        note.write_text("[雪] private")
        env = {"FARMA_EDITOR_ACTION": sys.executable,
               "FARMA_EDITOR_ACTION_ARGS": json.dumps(["-c", EXTENSION, mode])}
        with launch(exe, root, root, env=env) as t:
            open_editor(t, note.name)
            action(t, 1)
            action(t, 5)
            if mode == "slow":
                t.wait_for("Running extension")
                t.send(ESC)
                t.wait_for("operation cancelled")
            elif mode != "ok":
                t.wait_for("Invalid editor action.")
            else:
                t.wait_for("[OK] private")
                t.send(CTRL_Z)
                t.wait_for("[雪] private")
                t.send(CTRL_Y + F2)
                t.wait_for("Saved")
            t.send(ESC)
            t.wait_panels(absent="Ln 1")
            t.send(F10)
        assert note.read_text() == ("[OK] private" if mode == "ok" else "[雪] private")


def macros(exe, root, profile):
    for n in ("a", "b", "c"):
        (root / n).touch()
    env = {"FARMA_HOME": str(profile)}
    with launch(exe, root, root, env=env) as t:
        t.wait_panels()
        t.send(F2)
        t.wait_for("Record macro")
        t.send(END + ENTER)
        t.wait_for("Recording · 0 steps")
        t.send(HOME + DOWN + INSERT)
        t.wait_for("Recording · 3 steps")
        t.send(F2)
        t.wait_for("Save macro")
        t.send(b"Pick" + ENTER)
        t.wait_for("Macro saved · Pick")
        t.send(RECORD + END + RECORD)
        t.wait_for("Save macro")
        t.send(b"Pick" + ENTER)
        t.wait_for("Choose a new macro name.")
        t.send(ESC)
        t.wait_panels(absent="Save macro")
        t.send(RECORD)
        t.wait_for("Recording · 0 steps")
        t.send(b"\x1b[19~")  # F8 is never recorded or executed
        t.wait_for("Action unavailable while recording.")
        t.send(ESC)
        t.wait_for("operation cancelled")
        t.send(F10)
    store = profile / "macros.json"
    data = json.loads(store.read_text())
    assert data == {"Pick": ["first", "down", "mark_advance"]}, data
    (profile / "config.toml").write_text(
        '[panels]\ndown="Up"\nup="Down"\nmark_advance="Ctrl+Alt+V"\n'
        '[macro_keys]\nPick="Ctrl+Alt+K"\n')
    with launch(exe, root, root, env=env) as t:
        t.wait_panels()
        t.send(END + PLAY)
        t.wait_for("Macro finished · Pick")
        t.wait_for("1 selected")
        t.wait_selected("b")
        t.send(F2)
        t.wait_for("Macro · Pick")
        t.send(END + ENTER)
        t.wait_screen("F2 replay cleared the mark", lambda s:
                      "Macro finished · Pick" in s and "1 selected" not in s and "Macro · Pick" not in s)
        t.send(F10)
    # An actual dialog takes control. A saved name cannot invoke a shell or
    # answer the prompt even when the file is edited outside Farma.
    for seq, step in ((["first", "filter", "mark_advance"], 2), (["delete"], 1)):
        store.write_text(json.dumps({"Pick": seq}))
        with launch(exe, root, root, env=env) as t:
            t.wait_panels()
            t.send(PLAY)
            t.wait_for(f"Macro stopped at step {step}.")
            if step == 2:
                t.wait_for("Filter")
                t.send(ESC)
                t.wait_panels(absent="Filter")
            t.send(F10)
    archive = root / "z.zip"
    with zipfile.ZipFile(archive, "w") as z:
        z.writestr("inner.txt", "safe")
    store.write_text(json.dumps({"Pick": ["switch_panel", "down", "mark"]}))
    with launch(exe, root, root, env=env) as t:
        t.wait_panels()
        t.send(END + ENTER)
        t.wait_for("inner")
        t.send(b"\t" + PLAY)
        screen = t.wait_for("Macro stopped at step 2.")
        assert "1 selected" not in screen
        t.send(F10)


def japanese(exe, root):
    (root / "sample").write_text("雪")
    with patch.object(pty_smoke, "COLS", 52), launch(exe, root, root, env={"LC_ALL":"ja_JP.UTF-8"}) as t:
        t.wait_for("設定")
        t.send(RECORD)
        t.wait_for("記録中")
        t.send(HOME + RECORD)
        t.wait_for("先頭の項目")
        t.send(ESC)
        t.wait_for("設定", absent="先頭の項目")
        t.send(HOME + DOWN + b"\x1bOS")
        t.wait_for("1 行、1 列")
        t.send(F11)
        t.wait_for("括弧内を選択")
        t.send(ESC)
        t.wait_for("エディター", absent="括弧内を選択")
        t.send(ESC)
        t.wait_for("設定")
        t.send(F10)


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        for folder in ("docs", "panels", "profile", "ja"):
            (base / folder).mkdir()
        editor(binary, base / "docs")
        extension(binary, base / "docs")
        macros(binary, base / "panels", base / "profile")
        japanese(binary, base / "ja")
    print("Editor actions, undo, extension bounds, named macro replay, remaps, dialog and archive stops and Japanese passed.")

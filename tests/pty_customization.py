"""Real terminal coverage for history protection and in-place configuration."""
import json
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch

import pty_smoke
from pty_commands import setup, mark, recorded, CURSOR, FIRST, SECOND, F3
from pty_documents import ALT_F8, ALT_F11
from pty_editor import ENTER, ESC, F2, F4, F10
from pty_folders import HISTORY, DELETE, REMOVE
from pty_smoke import DOWN, END, HOME, INSERT, launch

RULES = b"\x1b[20~\x1b[C\x1b[C" + END + ENTER
MOVE_DOWN, MOVE_UP = b"\x1b[1;5B", b"\x1b[1;5A"
HINT = "Ins Add"
NEXT = "Next field"


def histories(binary, root):
    left, right, profile, env = setup(root)
    history, folders = profile / "histories.json", profile / "folders.json"
    history.write_text(json.dumps({"commands": ["echo original"], "documents": []}))
    child = left / "subdir"
    child.mkdir()
    (child / "note.txt").write_text("history document")
    keys = (ALT_F8, ALT_F11, HISTORY)
    with launch(binary, left, right, env=env) as t:
        t.wait_for("subdir")
        t.send(HOME + DOWN + ENTER)
        t.wait_for("note.txt")
        t.send(HOME + DOWN + F3)
        t.wait_for("history document")
        t.send(F3)
        t.wait_panels()
        for key in keys:
            t.send(key)
            t.wait_for("Shift+Del")
            t.send(INSERT)
            t.wait_for("[+]")
            t.send(ESC)
            t.wait_panels(absent="Shift+Del")
        t.send(F10)
    for file, name in ((history, "commands"), (history, "documents"), (folders, "history")):
        assert "locked" in json.loads(file.read_text())[name][0]
    with launch(binary, left, right, env=env) as t:
        t.wait_panels()
        for key in keys:
            t.send(key)
            screen = t.wait_for("[+]")
            index = next(i for i, line in enumerate(screen.split("history", 1)[1].splitlines()[1:])
                         if "[+]" in line)
            t.send(HOME + DOWN * index + REMOVE + INSERT)
            t.wait_for("Shift+Del", absent="[+]")
            t.send(REMOVE + ESC)
            t.wait_panels(absent="Shift+Del")
        t.send(F10)
    assert json.loads(history.read_text()) == {"commands": [], "documents": []}
    assert all("locked" not in row for row in json.loads(folders.read_text())["history"])
    assert (child / "note.txt").read_text() == "history document"


def scoped_keys(binary, root):
    left, right, profile, env = setup(root)
    config = profile / "config.toml"
    config.write_text("""remember_commands = false
[[user_menu]]
name = "Scoped"
key = "x"
command = "cmdprobe unexpected"
[panels]
user_menu = "F5"
copy = "F2"
""")
    with launch(binary, left, right, env=env) as t:
        t.wait_panels()
        t.send(b"\x1b[15~")
        t.wait_for("Scoped")
        t.send(F4 + b"x")
        t.wait_for("Scopedx")
        t.send(ESC)
        t.wait_for("Scoped", absent=NEXT)
        t.send(ESC)
        t.wait_panels(absent=HINT)
        t.send(HOME + DOWN + F4)
        t.wait_for("viewer fixture")
        t.send(b"x" + F2)
        t.wait_for("xviewer fixture")
        t.send(F10)
        t.wait_panels(absent="xviewer fixture")
        t.send(b"cmdprobe session" + ENTER)
        recorded(t, root, "session", [])
        before = (profile / "histories.json").read_bytes()
        t.send(ALT_F8 + INSERT)
        t.wait_for("[+]")
        t.send(INSERT + REMOVE)
        t.wait_for("(empty)")
        t.send(ESC)
        t.wait_panels(absent="Command history")
        t.send(F10)
    assert (profile / "histories.json").read_bytes() == before
    assert (left / FIRST).read_text().startswith("xviewer fixture")
    assert not (root / "unexpected").exists()


def customize(binary, root):
    left, right, profile, env = setup(root)
    config = profile / "config.toml"
    original = "# keep me\n[panels]\ncopy = 'C' # custom binding\n[user_menu]\nLegacy = 'pwd'\n"
    config.write_text(original)
    with launch(binary, left, right, env=env) as t:
        t.wait_panels()
        t.send(F2 + INSERT)
        t.wait_for(NEXT)
        t.send(b"discard" + ESC)
        t.wait_for("Legacy", absent=NEXT)
        assert config.read_text() == original
        t.send(INSERT + F2 + b"Tools\tx" + ENTER)
        t.wait_for("Tools", absent=NEXT)
        t.send(MOVE_DOWN)
        t.wait_screen("moved below Legacy", lambda s: "Legacy" in s and s.find("Tools") > s.find("Legacy"))
        t.send(MOVE_UP + b"x")
        t.wait_for("(empty)")
        t.send(INSERT + b"Probe\tx\tcmdprobe nested !.! !& !?Value?test!" + ENTER)
        t.wait_for("Probe", absent=NEXT)
        saved = config.read_bytes()
        t.send(INSERT + b"Conflict\tX\tfalse" + ENTER)
        t.wait_for("unique letter")
        t.send(ESC)
        t.wait_for("Probe", absent=NEXT)
        assert config.read_bytes() == saved
        t.send(F4 + b"\x15Edited" + ENTER)
        t.wait_for("Edited", absent=NEXT)
        t.send(ESC)
        t.wait_for("Tools", absent="Edited")
        t.send(DELETE)
        t.wait_for("nested entries")
        t.send(ENTER)
        t.wait_for("Tools", absent="nested entries")
        t.send(ESC)
        t.wait_panels(absent=HINT)
        t.send(RULES)
        t.wait_for(HINT)
        t.send(INSERT + b"*.txt|excluded*\tTest rule" + ENTER)
        t.wait_for("at least one command")
        t.send(b"\tcmdprobe opened !.! !&" + ENTER)
        t.wait_for("Test rule", absent=NEXT)
        t.send(F4 + b"\t\x15First rule" + ENTER)
        t.wait_for("First rule", absent=NEXT)
        t.send(INSERT + b"*.txt\tOther rule\tfalse" + ENTER)
        t.wait_for("Other rule", absent=NEXT)
        t.send(MOVE_DOWN)
        t.wait_screen("ordered rules", lambda s: "First rule" in s and s.find("Other rule") > s.find("First rule"))
        t.send(DELETE + DELETE)
        t.wait_for("First rule", absent="Other rule")
        t.send(ESC)
        t.wait_panels(absent=HINT)
        t.send(F10)
    assert not (root / "nested").exists() and not (root / "opened").exists()
    assert config.stat().st_mode & 0o077 == 0
    assert "# keep me" in config.read_text() and "copy = 'C' # custom binding" in config.read_text()
    with launch(binary, left, right, env=env) as t:
        t.wait_panels()
        mark(t)
        t.send(F2 + b"xx")
        t.wait_for("Value")
        t.send(ENTER)
        recorded(t, root, "nested", [CURSOR, FIRST, SECOND, "test"])
        t.send(HOME + DOWN + DOWN + DOWN + ENTER)
        recorded(t, root, "opened", [CURSOR, FIRST, SECOND], foreground=True)
        t.send(F2 + DELETE + DELETE)
        t.wait_for("Legacy", absent="Tools")
        t.send(ESC)
        t.wait_panels(absent=HINT)
        t.send(RULES + DELETE + DELETE)
        t.wait_for("(empty)")
        t.send(ESC)
        t.wait_panels(absent=HINT)
        t.send(F10)
    assert "Tools" not in config.read_text() and "cmdprobe" not in config.read_text()


def concurrent(binary, root):
    left, right, profile, env = setup(root)
    with launch(binary, left, right, env=env) as a, launch(binary, left, right, env=env) as b:
        for t in (a, b):
            t.wait_panels()
            t.send(F2 + INSERT)
            t.wait_for(NEXT)
        a.send(b"Winner\tw\tpwd" + ENTER)
        a.wait_for("Winner", absent=NEXT)
        b.send(b"Stale\ts\tpwd" + ENTER)
        b.wait_for("Settings changed")
        b.send(ESC)
        b.wait_for(HINT, absent=NEXT)
        for t in (a, b):
            t.send(ESC)
            t.wait_panels(absent=HINT)
            t.send(F10)
    config = (profile / "config.toml").read_text()
    assert "Winner" in config and "Stale" not in config
    with patch.object(pty_smoke, "COLS", 48), launch(
            binary, left, right, env={**env, "LC_ALL": "ja_JP.UTF-8"}) as t:
        t.wait_for("設定")
        t.send(F2 + INSERT)
        t.wait_for("メニューキー")
        t.send("日本語\tあ\tpwd".encode() + ENTER)
        t.wait_for("日本語", absent="メニューキー")
        t.send(ESC)
        t.wait_for("設定", absent="日本語")
        t.send(F10)


if __name__ == "__main__":
    for test in (histories, customize, concurrent, scoped_keys):
        with tempfile.TemporaryDirectory() as tmp:
            test(Path(sys.argv[1]).resolve(), Path(tmp))
    print("History locks and removal, nested F2 menus, association edits and concurrent saves passed.")

"""Run command-line insertion, completion, associations and F2 prompts through a real PTY."""
import json
import os
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_editor import ENTER, ESC, F2, F4, F10
from pty_smoke import DOWN, END, HOME, INSERT, launch

F3, TAB, CTRL_O = b"\x1bOR", b"\t", b"\x0f"
ACTIVE_NAME, PASSIVE_NAME = b"\x1b[13;5u", b"\x1b[13;6u"
MARKS, FULL_NAME = b"\x1b[106;7u", b"\x1b[112;7u"
FIRST, SECOND, CURSOR = "a day's work.txt", "b;$rate.txt", "c 雪.txt"


def setup(root):
    left, right, profile = (root / name for name in ("left", "right", "profile"))
    for directory in (left, right, profile):
        directory.mkdir()
    for name in (FIRST, SECOND, CURSOR, "excluded.txt"):
        (left / name).write_text("viewer fixture " + name)
    (right / "passive data.md").touch()
    probe = root / "cmdprobe"
    probe.write_text(
        f"#!{sys.executable}\n"
        "import json, os, sys\nfrom pathlib import Path\n"
        "dest = Path(os.environ['COMMAND_RECORDS']) / sys.argv[1]\n"
        "tmp = dest.with_suffix('.tmp')\n"
        "tmp.write_text(json.dumps([os.getcwd(), sys.argv[2:], os.isatty(0)]))\n"
        "tmp.replace(dest)\n"
        "if not os.isatty(0): (dest.parent / 'right' / ('done-' + sys.argv[1])).touch()\n"
        "print('probe-finished-' + sys.argv[1])\n"
    )
    probe.chmod(0o755)
    return left, right, profile, {
        "PATH": str(root) + os.pathsep + os.environ["PATH"],
        "COMMAND_RECORDS": str(root), "FARMA_HOME": str(profile),
    }


def mark(term):
    # Mark two files, then leave the cursor on a third.
    term.send(HOME + DOWN + INSERT + INSERT)
    term.wait_selected(CURSOR)


def returned(term, label, redraw=b"Delete"):
    # Wait for the external program to finish and Farma to redraw using its new input stream.
    marker = ("probe-finished-" + label).encode()
    term.wait_screen(label + " returned to Farma", lambda _:
                     redraw in bytes(term.output).partition(marker)[2].partition(b"\x1b[?1049h")[2])


def recorded(term, root, label, expected, foreground=False):
    dest = root / label
    if foreground:
        returned(term, label)
    else:
        term.wait_screen(label + " completed", lambda s: dest.exists() and "probe-finished-" + label in s)
    cwd, args, tty = json.loads(dest.read_text())
    assert Path(cwd) == (root / "left").resolve(), cwd
    assert args == expected, (label, args, expected)
    assert tty == foreground, (label, tty, foreground)
    if not foreground:
        term.send(CTRL_O)
        # The child can print its marker before the shell exits. Farma refreshes
        # the passive listing only after it reaps the job and accepts another Enter.
        term.wait_for("done-" + label, absent="probe-finished-" + label)


def command_line(binary, root):
    left, right, _, env = setup(root)
    with launch(binary, left, right, env=env) as term:
        term.wait_panels()
        # Set an independent cursor on the right; empty Tab still switches panels.
        term.send(TAB + END + TAB)
        mark(term)
        # Keep the shell alive after the probe prints. Enter must preserve a new
        # draft and indicate the busy shell until Farma has reaped it.
        term.send(b"cmdprobe current " + ACTIVE_NAME
                  + b"; while test ! -f ../continue; do sleep 0.02; done" + ENTER)
        term.wait_for("probe-finished-current")
        term.send(b"cmdprobe retained draft" + ENTER)
        term.wait_for("A shell command is already running.")
        assert not (root / "retained").exists()
        (root / "continue").touch()
        recorded(term, root, "current", [CURSOR])
        term.send(ENTER)
        recorded(term, root, "retained", ["draft"])
        term.send(b"cmdprobe passive " + PASSIVE_NAME + ENTER)
        recorded(term, root, "passive", ["passive data.md"])
        term.send(b"cmdprobe marked " + MARKS + ENTER)
        recorded(term, root, "marked", [FIRST, SECOND])
        term.send(b"cmdprobe full " + FULL_NAME + ENTER)
        recorded(term, root, "full", [str((left / CURSOR).resolve())])
        term.send(b"cmdprobe unique a" + TAB)
        term.wait_screen("unique filename inserted into prompt", lambda s: any(
            ">cmdprobe unique" in line and "work.txt" in line for line in s.splitlines()))
        term.send(ENTER)
        recorded(term, root, "unique", [FIRST])
        (left / "prefix-A.md").touch()
        (left / "prefix-B.md").touch()
        term.send(b"cmdprobe picked prefix-")
        for cancel in (ESC, b"\x03"):
            term.send(TAB)
            term.wait_for("Command completions")
            term.send(b"\x1b[200~ignored paste\x1b[201~" + cancel)
            term.wait_for(">cmdprobe picked prefix-", absent="Command completions")
            assert not (root / "picked").exists()
        term.send(TAB)
        term.wait_for("Command completions")
        term.send(HOME + DOWN + ENTER)
        term.wait_for("prefix-B.md", absent="Command completions")
        term.send(ENTER)
        recorded(term, root, "picked", ["prefix-B.md"])
        term.send(b"cmdprob" + TAB)
        term.wait_for(">cmdprobe")
        term.send(b" executable ok" + ENTER)
        recorded(term, root, "executable", ["ok"])
        term.send(b"cmdprobe from-menu " + b"\x1b[20~\x1b[C\x1b[C")
        term.wait_for("Insert active name")
        term.send(b"i" + ENTER)
        term.wait_for(">cmdprobe from-menu", absent="Insert active name")
        term.send(ENTER)
        recorded(term, root, "from-menu", [CURSOR])
        term.send(F10)


def user_menu(binary, root):
    left, right, profile, env = setup(root)
    # TOML literal strings preserve Far's path marker and the shell's quotes.
    template = r"cmdprobe menu !.! !& !\!.! !#!\ !?First value?default! !?Second value?!"
    (profile / "config.toml").write_text(f"[user_menu]\nCollect = '{template}'\n")
    with launch(binary, left, right, env=env) as term:
        term.wait_panels()
        mark(term)
        for cancel in (True, False):
            term.send(F2)
            term.wait_for("Collect")
            term.send(ENTER)
            term.wait_for("First value")
            term.wait_for("default")
            term.send(ENTER)
            term.wait_for("Second value")
            if cancel:
                term.send(ESC)
                term.wait_panels(absent="Second value")
                assert not (root / "menu").exists()
            else:
                value = "snow 雪; owner's $value"
                term.send(value.encode() + ENTER)
                recorded(term, root, "menu", [CURSOR, FIRST, SECOND, str((left / CURSOR).resolve()),
                                              str(right.resolve()) + "/", "default", value])
        term.send(F10)


def associations(binary, root):
    left, right, profile, env = setup(root)
    (profile / "config.toml").write_text("""
[[associations]]
mask = "*.txt|excluded*"
description = "First action"
open = "cmdprobe opened !.! !&"
view = "cmdprobe first !.!"
edit = "cmdprobe edited !?Comment?edited! !.!"

[[associations]]
mask = "c*.txt"
description = "Second action"
view = "cmdprobe second !.!"
""")
    with launch(binary, left, right, env=env) as term:
        term.wait_panels()
        mark(term)
        term.send(ENTER)
        recorded(term, root, "opened", [CURSOR, FIRST, SECOND], foreground=True)
        term.send(F3)
        term.wait_for("Second action")
        term.send(ESC)
        term.wait_panels(absent="File associations")
        assert not (root / "first").exists() and not (root / "second").exists()
        term.send(F3)
        term.wait_for("Second action")
        term.send(HOME + DOWN + ENTER)
        recorded(term, root, "second", [CURSOR], foreground=True)
        term.send(F4)
        term.wait_for("Comment")
        term.send(ENTER)
        recorded(term, root, "edited", ["edited", CURSOR], foreground=True)
        term.send(END + F3)
        term.wait_for("viewer fixture excluded.txt")
        term.send(F3)
        term.wait_panels(absent="Text viewer")
        term.send(F10)
    with zipfile.ZipFile(left / "z.zip", "w") as archive:
        archive.writestr("c-member.txt", "archive member contents")
    with launch(binary, left, right, env=env) as term:
        term.wait_for("z.zip")
        term.send(END + ENTER)
        term.wait_for("c-member.txt")
        term.send(END + F3)
        term.wait_for("archive member contents")
        term.send(F3)
        term.wait_panels(absent="Text viewer")
        term.send(F4)
        term.wait_for("extract before editing")
        term.send(F10)


def search_associations(binary, root):
    from pty_advanced_search import criteria, results

    left, _, profile, env = setup(root)
    files = [left / "one" / "linked.s27", left / "two" / "other.s27"]
    for file in files:
        file.parent.mkdir()
        file.touch()
    (profile / "config.toml").write_text("""
[[associations]]
mask = "*.s27"
description = "First search action"
view = "cmdprobe unexpected !.!"
edit = "cmdprobe resultedit !.! !&"

[[associations]]
mask = "*.s27"
description = "Second search action"
view = "cmdprobe resultview !.! !& !?Search parameter?answer!"
""")
    with launch(binary, left, left, env=env) as term:
        term.wait_panels()
        term.send(END)  # The panel cursor is unrelated to either search result.
        criteria(term, "*.s27")
        screen = results(term, 2, "linked.s27", "other.s27")
        marked, cursor = sorted(files, key=lambda p: screen.index(p.name))

        term.send(HOME + INSERT + F3)
        term.wait_for("Second search action")
        term.send(ESC)
        term.wait_for("Search results", absent="File associations")
        for cancel in (True, False):
            term.send(F3)
            term.wait_for("Second search action")
            term.send(HOME + DOWN + ENTER)
            term.wait_for("Search parameter")
            term.send(ESC if cancel else ENTER)
            term.wait_for("Search results", absent="Search parameter")
            if cancel:
                assert not (root / "resultview").exists()
            else:
                returned(term, "resultview", b"Search results")
                cwd, args, tty = json.loads((root / "resultview").read_text())
                assert Path(cwd) == cursor.parent.resolve() and tty
                assert args == [cursor.name, str(marked.resolve()), "answer"], args
        term.send(F4)
        returned(term, "resultedit", b"Search results")
        term.wait_for("Search results")
        cwd, args, tty = json.loads((root / "resultedit").read_text())
        assert Path(cwd) == cursor.parent.resolve() and tty
        assert args == [cursor.name, str(marked.resolve())], args
        assert not (root / "unexpected").exists()
        term.send(ESC)
        term.wait_panels(absent="Search results")
        term.send(F10)


def japanese(binary, root):
    left, right, profile, env = setup(root)
    (profile / "config.toml").write_text('[user_menu]\n"名前を指定" = "cmdprobe jp !?表示名?雪!"\n')
    with patch.object(pty_smoke, "COLS", 48), launch(binary, left, right,
                env={**env, "LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("設定")
        term.send(F2)
        term.wait_for("名前を指定")
        term.send(ENTER)
        term.wait_for("表示名")
        term.send(ENTER)
        term.wait_for("probe-finished-jp")
        assert json.loads((root / "jp").read_text())[1] == ["雪"]
        term.send(F10)


if __name__ == "__main__":
    executable = Path(sys.argv[1]).resolve(strict=True)
    for check in (command_line, user_menu, associations, search_associations, japanese):
        with tempfile.TemporaryDirectory(prefix="farma-commands-") as tmp:
            check(executable, Path(tmp))
    print("Command path insertion, completion, F2 prompts, argument boundaries, association choice and fallback passed.")

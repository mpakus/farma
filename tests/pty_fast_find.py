"""Move the real panel cursor by name in local folders and ZIPs."""
import argparse
from pathlib import Path
import tempfile
from unittest.mock import patch
import zipfile

import pty_smoke
from pty_panel_viewer import panel_command
from pty_smoke import DOWN, PARENT, HOME, INSERT, confirm_copy, launch

FIND, ESC, ENTER, F10 = b"\x06", b"\x1b", b"\r", b"\x1b[21~"
UP = b"\x1b[A"


def check(binary, root):
    left, right = root / "left", root / "right"
    left.mkdir()
    right.mkdir()
    for name in ("alpha.txt", "Amber.log", "mark.txt", "東京.txt"):
        (left / name).write_text(name)
    (left / "apart").mkdir()
    (left / "apart" / "only-inside").touch()
    with zipfile.ZipFile(left / "sample.zip", "w") as archive:
        archive.writestr("東京.txt", "member text")
        archive.writestr("folder/item", "nested")

    with launch(binary, left, right) as term:
        term.wait_panels()
        term.send(FIND + b"mark")
        term.wait_selected("mark.txt")
        term.send(ESC)
        term.wait_panels(absent="Fast find:")
        term.send(INSERT + HOME)
        term.send(b"\x1ba")
        term.wait_for("Fast find: a")
        term.wait_selected("apart")
        term.send(DOWN)
        term.wait_selected("Amber.log")
        term.send(UP)
        term.wait_selected("apart")
        term.send(UP)
        term.wait_selected("alpha.txt")
        # Kitty / CSI-u encodings let terminals distinguish modified Enter.
        term.send(b"\x1b[13;5u")
        term.wait_selected("apart")
        term.send(b"\x1b[13;6u")
        term.wait_selected("alpha.txt")
        term.send(b"\x1b[200~lphZZ\x1b[201~")
        term.wait_for("Fast find: alph")
        term.send(b"\x7f\x7f\x7f?b")
        term.wait_selected("Amber.log")
        term.send(ESC)
        term.wait_panels(absent="Fast find:")
        confirm_copy(term)
        term.wait_for("1 copied")
        assert [p.name for p in right.iterdir()] == ["mark.txt"]
        assert (right / "mark.txt").read_text() == "mark.txt"

        panel_command(term, "Filter")
        term.wait_for("Filter", absent="Names only")
        term.send(b"*.log" + ENTER)
        term.wait_for("Amber.log", absent="alpha.txt")
        term.send(HOME + FIND + b"al")
        term.wait_for("Fast find: a")
        term.send(DOWN)
        term.wait_selected("Amber.log")
        term.send(DOWN)
        term.wait_selected("apart")
        term.send(ESC)
        term.wait_panels(absent="Fast find:")
        panel_command(term, "Filter")
        term.wait_for("*.log", absent="Names only")
        term.send(b"\x7f" * 5 + ENTER)
        term.wait_for("alpha.txt")

        term.send(FIND + b"a*/" + ENTER)
        term.wait_for("only-inside")
        term.send(PARENT)
        term.wait_for("sample.zip", absent="only-inside")
        term.send(FIND + b"sam" + ENTER)
        term.wait_for("folder", absent="Amber.log")
        term.send(FIND + "東".encode())
        term.wait_selected("東京.txt")
        term.send(b"\x1bOR")
        term.wait_for("member text")
        term.send(ESC)
        term.wait_panels()
        term.send(F10)

    with patch.object(pty_smoke, "COLS", 48), launch(
        binary, left, right, env={"LC_ALL": "ja_JP.UTF-8"}
    ) as term:
        term.wait_for("設定")
        term.send(FIND + "東京".encode())
        term.wait_for("クイック検索: 東京")
        term.wait_selected("東京.txt")
        term.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        check(args.binary.resolve(), Path(tmp))
    print("Local and archive fast find, wildcard and Unicode input, cycling, paste and marks passed.")

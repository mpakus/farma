"""Verify group selection through real panel keys and the files F5 transfers."""
import argparse
from pathlib import Path
import tempfile
import zipfile

from pty_panel_viewer import ENTER, ESC, F10, ordered, panel_command
from pty_smoke import DOWN, HOME, confirm_copy, launch


def selection(binary, root, archive):
    left, right = root / "left", root / "right"
    left.mkdir()
    right.mkdir()
    files = ["z.rs", "b.toml", "a.csv", "test.rs", "a,b"]
    if archive:
        with zipfile.ZipFile(left / "sources.zip", "w") as package:
            for name in files:
                package.writestr(name, name)
    else:
        for name in files:
            (left / name).write_text(name)

    with launch(binary, left, right) as term:
        if archive:
            term.wait_for("sources.zip")
            term.send(HOME + DOWN + ENTER)
        term.wait_for("z.rs")
        term.send(b"+")
        term.wait_for("File masks:")
        term.send(b'*.rs;*.toml,"a,b" | test*' + ENTER)
        term.wait_for("3 matching files marked")
        term.send(b"-")
        term.wait_for("Unmark by mask")
        term.send(b"*.toml" + ENTER)
        term.wait_for("Unmarked: 1")
        term.send(b"*")
        term.wait_for("3 selected")
        panel_command(term, "Restore selection")
        term.wait_for("2 selected")
        term.send(b"-")
        term.wait_for("Unmark by mask")
        term.send(ESC)
        term.wait_panels(absent="Unmark by mask")
        panel_command(term, "Restore selection")
        term.wait_for("3 selected")
        panel_command(term, "Restore selection")
        term.wait_for("2 selected")
        panel_command(term, "Sort by extension")
        ordered(term, "a,b", "a.csv", "test.rs", "z.rs", "b.toml")
        confirm_copy(term)
        term.wait_screen("transferred selection", lambda _: all((right / n).exists() for n in ["a,b", "z.rs"]))
        assert {p.name: p.read_text() for p in right.iterdir()} == {"a,b": "a,b", "z.rs": "z.rs"}
        term.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    binary = parser.parse_args().binary.resolve(strict=True)
    for archive in (False, True):
        with tempfile.TemporaryDirectory(prefix="farma-group-") as temp:
            selection(binary, Path(temp), archive)
    print("Group masks, unmark, invert, restore, extension sort and marked F5 transfers passed locally and in ZIP.")

"""Exercise Alt+F7 through an xterm-compatible PTY on macOS or Linux."""

import argparse
from pathlib import Path
import tempfile

from pty_smoke import DOWN, HOME, INSERT, F5, launch

ALT_F7 = b"\x1b[18;3~"
F2, F3, F4 = b"\x1bOQ", b"\x1bOR", b"\x1bOS"
F10, ESC, ENTER, TAB = b"\x1b[21~", b"\x1b", b"\r", b"\t"


def find(term, mask, text):
    term.send(ALT_F7)
    term.wait_for("File mask")
    term.send(mask.encode() + TAB + text.encode() + ENTER)
    term.wait_for("Search results")


def search_actions(binary, root):
    left, right = root / "left", root / "right"
    nested = left / "subfolder"
    nested.mkdir(parents=True)
    right.mkdir()
    files = []
    for name in ("alpha", "beta", "gamma"):
        folder = nested / name
        folder.mkdir()
        path = folder / f"{name}.toml"
        path.write_text(f'entry = "{name}"\nproject = "shoreline"\n')
        files.append(path)
    (nested / "wrong-type.txt").write_text("shoreline")
    (nested / "wrong-content.toml").write_text("inland")
    (right / "passive.toml").write_text("shoreline")

    with launch(binary, left, right, env={"FARMA_LSP": "", "FARMA_HIGHLIGHTER": ""}) as term:
        term.wait_for("subfolder")
        find(term, "*.toml", "shoreline")
        screen = term.wait_screen("three completed search results", lambda s: (
            "Finished" in s and "3 found" in s and all(p.name in s for p in files)))
        # The filesystem determines arrival order; keep that same result across commands.
        order = sorted(files, key=lambda p: screen.index(p.name))
        chosen = order[1]
        term.send(HOME + DOWN + F3)
        term.wait_for("Text viewer")
        term.wait_for(f'entry = "{chosen.stem}"')
        term.send(F3)
        term.wait_for("3 found", absent="Text viewer")
        term.send(F4)
        term.wait_for("Editor")
        term.wait_for(f'entry = "{chosen.stem}"')
        term.send(HOME + b"# " + F2)
        term.wait_for("Saved")
        assert chosen.read_text().startswith("# entry")
        term.send(ESC)
        term.wait_for("3 found", absent="Editor")

        term.send(TAB)
        term.wait_panels(absent="Search results")
        term.send(ALT_F7)
        term.wait_for("3 found")
        term.send(F3)
        term.wait_for(f'# entry = "{chosen.stem}"')
        term.send(F3)
        term.wait_for("3 found", absent="Text viewer")

        term.send(HOME + INSERT + INSERT + F5)
        term.wait_for("Copy selection")
        term.send(ENTER)
        term.wait_for("2 copied")
        for path in order[:2]:
            assert (right / path.name).read_bytes() == path.read_bytes()
        assert not (right / order[2].name).exists(), "copied the unmarked cursor entry"
        term.send(ALT_F7)
        term.wait_for("3 found")
        term.send(ENTER)
        term.wait_panels(absent="Search results")
        term.wait_selected(order[2].name)
        term.send(F10)


def cancel_and_restart(binary, root):
    left, right = root / "cancel-left", root / "cancel-right"
    left.mkdir()
    right.mkdir()
    with (left / "large.log").open("wb") as source:
        source.truncate(4 * 1024**3)
    (left / "small.txt").write_text("needle")
    with launch(binary, left, right) as term:
        term.wait_for("large.log")
        find(term, "*.log", "needle")
        term.wait_for("Searching")
        term.send(ESC)
        term.wait_for("Stopped")
        term.send(b"\x0e")  # Ctrl+N reopens the criteria.
        term.wait_for("File mask", absent="Search results")
        term.send(b"\x15*.txt" + ENTER)  # Replace only the mask, retain the content filter.
        term.wait_screen("new results", lambda s: "Finished" in s and "1 found" in s and "small.txt" in s)
        term.send(ESC)
        term.wait_panels(absent="Search results")
        term.send(F10)


def menu_and_remap(binary, root):
    left, right, profile = (root / name for name in ("menu-left", "menu-right", "profile"))
    for folder in (left, right, profile):
        folder.mkdir()
    source = left / "result.txt"
    source.touch()
    (profile / "config.toml").write_text('[panels]\nfind_files = "Ctrl+F"\n')
    with launch(binary, left, right, env={"FARMA_HOME": str(profile)}) as term:
        term.wait_for(source.name)
        # The menu works even when the terminal or user has reassigned Alt+F7.
        f9, right_arrow = b"\x1b[20~", b"\x1b[C"
        term.send(f9 + right_arrow * 2)
        term.wait_for("Find files")
        term.send(b"f" + ENTER)
        term.wait_for("File mask")
        term.send(ENTER)
        term.wait_screen("blank criteria match all regular files",
                         lambda s: "Finished" in s and "1 found" in s and source.name in s)
        term.send(TAB)
        term.wait_panels(absent="Search results")
        term.send(b"\x06")  # Ctrl+F resumes the same result.
        term.wait_for("1 found")
        source.unlink()
        term.send(ENTER)
        term.wait_for("Result no longer exists")
        term.send(ESC)
        term.wait_panels(absent="Search results")
        term.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", type=Path, default=Path("target/debug/farma"))
    binary = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-find-") as temp:
        search_actions(binary, Path(temp))
        cancel_and_restart(binary, Path(temp))
        menu_and_remap(binary, Path(temp))
    print("Alt+F7 filters, result viewing/editing, background/resume, marking, copy, reveal and cancellation passed.")

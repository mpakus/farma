"""Exercise contextual help, remapped commands and saved panels in a Unix PTY."""

import argparse
from pathlib import Path
import signal
import tempfile

from pty_smoke import DOWN, F5, HOME, launch


F1 = b"\x1bOP"
F4 = b"\x1bOS"
F10 = b"\x1b[21~"
ALT_H = b"\x1bh"
ENTER = b"\r"
ESC = b"\x1b"


def check_settings(binary, root):
    left, right, home = root / "left", root / "right", root / "profile"
    child, fallback = left / "child", root / "fallback"
    for directory in (left, right, home, child, fallback):
        directory.mkdir()
    source = left / "alpha.txt"
    source.write_text("original text\n")
    saved_marker = child / "restored-panel.txt"
    saved_marker.touch()
    (fallback / "fallback-panel.txt").touch()
    (home / "config.toml").write_text(
        '[panels]\ncopy = "c"\n[editor]\nsave = "Ctrl+W"\n'
    )
    environment = {"FARMA_HOME": str(home), "FARMA_LSP": "", "FARMA_HIGHLIGHTER": ""}
    with launch(binary, left, right, env=environment) as term:
        term.wait_for("alpha.txt")
        term.send(F1)
        term.wait_for("Help · Panels")
        # The binding list can span several screens as panel commands are added.
        binding = "c                      Copy"
        for _ in range(16):
            try:
                term.wait_for(binding, timeout=0.3)
                break
            except AssertionError:
                # Overlap successive 32-row screens even with the help frame.
                term.send(DOWN * 12)
        else:
            term.wait_for(binding)
        term.send(ESC)
        term.wait_for("alpha.txt", absent="Help · Panels")
        term.send(HOME + DOWN + DOWN)
        term.wait_selected("alpha.txt")
        # Old F5 must not invoke the reconfigured action.
        term.send(F5 + F1)
        term.wait_for("Help · Panels", absent="Copy selection")
        term.send(ESC)
        term.wait_for("alpha.txt", absent="Help · Panels")
        term.send(b"c")
        term.wait_for("Copy selection")
        term.send(ENTER)
        term.wait_for("Copy finished")
        assert (right / source.name).read_bytes() == source.read_bytes()

        term.send(F4)
        term.wait_for("Editor")
        term.send(HOME + b"edited ")
        term.wait_for("edited original text")
        term.send(ALT_H)
        term.wait_for("Help · Editor")
        term.wait_for("Ctrl+W")
        # Enter runs the selected Save item even though F2 was unbound.
        term.send(ENTER)
        term.wait_for("Saved", absent="Help · Editor")
        assert source.read_text() == "edited original text\n"
        term.send(HOME + b"again ")
        term.wait_for("again edited original text")
        term.send(b"\x17")
        term.wait_for("Saved")
        assert source.read_text() == "again edited original text\n"
        term.send(ESC)
        term.wait_panels(absent="Editor")

        term.send(HOME + DOWN + ENTER)
        term.wait_for(saved_marker.name)
        term.send(F10)
    assert (home / "state.json").is_file()

    with launch(binary, env=environment, cwd=fallback) as term:
        term.wait_for(saved_marker.name)
        term.wait_for(source.name)
        # Let the initial draw reach the footer before stopping the process.
        term.wait_panels()
        term.process.send_signal(signal.SIGTERM)

    saved_marker.unlink()
    child.rmdir()
    with launch(binary, env=environment, cwd=fallback) as term:
        term.wait_for("fallback-panel.txt")
        term.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", type=Path, default=Path("target/debug/farma"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="farma-settings-") as temp:
        check_settings(args.binary.resolve(strict=True), Path(temp))
    print("Contextual help, panel and editor remaps, saved panels and terminal restoration passed.")

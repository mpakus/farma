"""Test the editor and its language providers through a real Unix PTY."""

import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from pty_smoke import DOWN, END, HOME, launch


F2 = b"\x1bOQ"
F4 = b"\x1bOS"
F10 = b"\x1b[21~"
F11 = b"\x1b[23~"
ESC = b"\x1b"
ENTER = b"\r"
CTRL_F = b"\x06"
CTRL_N = b"\x0e"
CTRL_R = b"\x12"
CTRL_Y = b"\x19"
CTRL_Z = b"\x1a"


def open_editor(term, filename):
    term.wait_for(filename)
    term.send(HOME + DOWN + F4)
    term.wait_for("Editor")


def files(binary, root):
    left, right = root / "left", root / "right"
    left.mkdir()
    right.mkdir()
    path = left / "sample.rs"
    bom = b"\xef\xbb\xbf"
    original = bom + b"fn main() {\r\n    let alphabet = 7;\r\n    let value = al\r\n}\n"
    path.write_bytes(original)
    clean_env = {"FARMA_LSP": "", "FARMA_HIGHLIGHTER": ""}
    with launch(binary, left, right, env=clean_env) as term:
        open_editor(term, path.name)
        term.send(HOME + DOWN + DOWN + END + CTRL_N)
        term.wait_for("Completion")
        term.send(ENTER)
        term.wait_for("let value = alphabet")
        term.send(CTRL_Z)
        term.wait_for("let value = al", absent="let value = alphabet")
        term.send(CTRL_Y)
        term.wait_for("let value = alphabet")
        term.send(b"\x1b[200~ paste\nwith two lines\x1b[201~")
        term.wait_for("with two lines")
        term.send(CTRL_Z)
        term.wait_for("let value = alphabet", absent="with two lines")

        term.send(CTRL_F)
        term.wait_for("Find text")
        term.send(b"value = alphabet" + ENTER)
        term.wait_for("let value = alphabet", absent="Find text")
        term.send(CTRL_R)
        term.wait_for("Replace text")
        term.send(b"value = alphabet" + ENTER)
        term.wait_for("Replacement")
        term.send(b"value = renamed" + ENTER)
        term.wait_for("let value = renamed")
        term.send(F2)
        term.wait_for("Saved")
        assert path.read_bytes() == original.replace(
            b"value = al\r\n", b"value = renamed\r\n"
        )
        term.send(ESC)
        term.wait_panels(absent="Editor")
        term.send(b"\x1b[21~")

    with launch(binary, left, right, env=clean_env) as term:
        open_editor(term, path.name)
        term.send(HOME + b"edited")
        term.wait_for("editedfn")
        path.write_bytes(b"changed externally\n")
        term.send(F2)
        term.wait_for("changed on disk")
        assert path.read_bytes() == b"changed externally\n"
        term.send(ESC)
        term.wait_for("Editor", absent="Save conflict")
        term.send(ESC)
        term.wait_for("Unsaved changes")
        term.send(ESC)
        term.wait_for("editedfn", absent="Unsaved changes")
        term.send(F10)
        term.wait_for("Unsaved changes")
        term.send(b"n")
        term.wait_panels(absent="Editor")
        term.send(b"\x1b[21~")


def check_service_menu(term, services):
    term.send(F11)
    term.wait_for("Plugins")
    term.send(END)
    for index, (service, status) in enumerate(services):
        if index:
            term.send(b"\x1b[A")
        term.wait_screen(f"{service} reports {status}", lambda screen: (
            service in screen and status in screen
        ))
    term.send(ESC)
    term.wait_panels(absent="Plugins")


def highlighter(binary, root, diagnostics):
    left, right = root / "highlight-left", root / "highlight-right"
    left.mkdir()
    right.mkdir()
    source = left / "highlight.txt"
    source.write_text("external_highlight_fixture\n")
    marker = root / "highlight.log"
    fixture = Path(__file__).with_name("highlight_fixture.py").resolve()
    config = {
        "FARMA_LSP": "",
        "FARMA_HIGHLIGHTER": sys.executable,
        "FARMA_HIGHLIGHTER_ARGS": json.dumps([str(fixture), str(marker)]),
    }
    with launch(binary, left, right, env=config) as term:
        open_editor(term, source.name)
        term.wait_for("external_highlight_fixture")
        term.wait_for("External highlighter")
        assert marker.read_text() == "highlight response sent"
        term.send(ESC)
        term.wait_panels(absent="Editor")
        if diagnostics:
            check_service_menu(term, [("FARMA_HIGHLIGHTER", "Last request succeeded")])
        term.send(F10)


def failed_plugin(binary, root, diagnostics):
    left, right = root / "failed-plugin-left", root / "failed-plugin-right"
    left.mkdir()
    right.mkdir()
    source = left / "sample.rs"
    source.write_text("let candle = 1;\nlet value = ca\n")
    config = {
        "FARMA_HIGHLIGHTER": sys.executable if diagnostics else "",
        "FARMA_HIGHLIGHTER_ARGS": json.dumps(["-c", "raise SystemExit(1)"]),
        "FARMA_LSP": sys.executable,
        "FARMA_LSP_ARGS": json.dumps(["-c", "raise SystemExit(1)"]),
    }
    with launch(binary, left, right, env=config) as term:
        open_editor(term, source.name)
        if diagnostics:
            term.wait_for("Highlighter unavailable")
        term.send(HOME + DOWN + END + b"n" + CTRL_N)
        term.wait_for("LSP unavailable")
        term.wait_for("Completion")
        term.send(ENTER + F2)
        term.wait_for("Saved")
        assert source.read_text() == "let candle = 1;\nlet value = candle\n"
        term.send(ESC)
        term.wait_panels(absent="Editor")
        if diagnostics:
            check_service_menu(term, [
                ("FARMA_LSP", "Last request failed"),
                ("FARMA_HIGHLIGHTER", "Last request failed"),
            ])
        term.send(F10)


def language_server(binary, root, server):
    project = root / "language-project"
    left, right = project / "src", root / "language-right"
    left.mkdir(parents=True)
    right.mkdir()
    (project / "Cargo.toml").write_text(
        '[package]\nname = "farma-editor-fixture"\nversion = "0.1.0"\nedition = "2024"\n'
    )
    source = left / "main.rs"
    original = "struct Item { unique_language_field: i32 }\n"
    original += 'fn example(item: Item) { let _ = "🙂"; item.unique_language_f\n}\nfn main() {}\n'
    source.write_text(original)
    config = {"FARMA_HIGHLIGHTER": "", "FARMA_LSP": str(server), "FARMA_LSP_ARGS": "[]"}
    with launch(binary, left, right, env=config) as term:
        open_editor(term, source.name)
        term.send(HOME + DOWN + END + CTRL_N)
        term.wait_for("LSP completion", timeout=20)
        term.wait_for("unique_language_field", timeout=20)
        term.send(ENTER + F2)
        term.wait_for("Saved")
        assert source.read_text() == original.replace(
            "item.unique_language_f", "item.unique_language_field"
        )
        term.send(ESC)
        term.wait_panels(absent="Editor")
        term.send(b"\x1b[21~")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, nargs="?", default=Path("target/debug/farma"))
    parser.add_argument("--rust-analyzer", type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    version = subprocess.check_output([binary, "--version"], text=True).split()[1]
    diagnostics = tuple(map(int, version.split(".")[:2])) >= (0, 7)
    with tempfile.TemporaryDirectory(prefix="farma-editor-") as temp:
        directory = Path(temp)
        files(binary, directory)
        highlighter(binary, directory, diagnostics)
        failed_plugin(binary, directory, diagnostics)
        if args.rust_analyzer:
            language_server(binary, directory, args.rust_analyzer.absolute())
            print("rust-analyzer completion passed.")
    print("Editor input, completion, undo/redo, search/replace, safe save and highlighter passed.")

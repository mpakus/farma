"""Check F3 and F4 cell colors in a Unix PTY (uses benchmarks/requirements.txt)."""

import argparse
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "benchmarks"))
from pty_bench import DOWN, F3, F4, HOME, Terminal, isolated_profile


def line_colors(term, text):
    for row, line in enumerate(term.screen.display):
        column = line.find(text)
        if column >= 0:
            return tuple(term.screen.buffer[row][column + index].fg for index in range(len(text)))
    return ()


def check_screens(binary, root, filename, text, markers, *, prefix=""):
    left, right = root / filename / "left", root / filename / "right"
    left.mkdir(parents=True)
    right.mkdir()
    file = left / filename
    contents = (prefix + text + "\n").encode()
    file.write_bytes(contents)
    environment = isolated_profile(root / filename / "profile")
    with Terminal([binary, left, right], environment, left) as term:
        def panels():
            return term.shows("8Delete") and any(
                row.startswith("║" + filename + " ") for row in term.screen.display
            )

        term.wait(filename, panels)
        term.send(HOME + DOWN)
        colors = []
        for key, title in [(F3, "Text viewer"), (F4, "Editor")]:
            term.send(key)
            term.wait(title, lambda: term.shows(title))

            def rendered():
                cells = line_colors(term, text)
                if not cells:
                    return False
                if markers:
                    return len({cells[text.index(marker)] for marker in markers}) == len(markers)
                return len(set(cells)) == 1

            term.wait(f"{filename} token colors in {title}", rendered)
            colors.append(line_colors(term, text))
            if key == F4 and prefix.startswith("#!"):
                term.send(HOME + b"#")
                term.wait("edited shebang", lambda: term.shows("##!"))
                term.wait("plain text after disabling the shebang",
                          lambda: len(set(line_colors(term, text))) == 1)
                term.send(b"\x1a")
                term.wait("syntax colors restored by undo", rendered)
            # Wait for the footer of this frame before sending Escape. PTY reads can
            # split a draw after the code line while the old panel footer is visible.
            term.wait("viewer or editor footer", lambda: not term.shows("8Delete"))
            term.send(b"\x1b")
            term.wait("panels", panels)
        assert colors[0] == colors[1], f"Viewer and editor colors differ for {filename}"
    assert file.read_bytes() == contents


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, nargs="?", default=Path("target/debug/farma"))
    binary = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-pty-syntax-") as tmp:
        root = Path(tmp)
        script = 'if enabled: print("café")  # colored comment'
        for filename, prefix in [("sample.py", ""), ("script", "#!/usr/bin/env python3\n")]:
            check_screens(binary, root, filename, script, ("if", "café", "comment"), prefix=prefix)
        check_screens(binary, root, "settings.json", '{"name": "café", "count": 42}', ("café", "42"))
        check_screens(binary, root, "page.html", '<div class="notice">Welcome</div>', ("div", "notice"))
        check_screens(binary, root, "sample.unknown-farma", script, ())
    print("F3 and F4 display matching token colors for Python, JSON, HTML, shebangs and plain text.")

"""Compare real panel entries and run an independently installed Quick View plugin."""

import argparse
import base64
import json
import os
from pathlib import Path
import re
import tempfile
import zipfile

from pty_smoke import DOWN, F5, HOME, INSERT, confirm_copy, launch, release_series


ENTER, ESC, TAB = b"\r", b"\x1b", b"\t"
F9, F10, F11 = b"\x1b[20~", b"\x1b[21~", b"\x1b[23~"
CTRL_Q, RIGHT = b"\x11", b"\x1b[C"


def compare_dialog(term, shortcut=False):
    if shortcut:
        term.send(b"\x1b\x04")  # Ctrl+Alt+D
        term.wait_for("Size and time")
        return
    term.send(F9)
    term.wait_for("Names only")
    term.send(RIGHT * 2)
    screen = term.wait_screen("Compare folders in Commands",
                              lambda s: "User menu" in s and "Compare folders" in s)
    rows = screen.splitlines()
    first = next(i for i, row in enumerate(rows) if "User menu" in row)
    choice = next(i for i, row in enumerate(rows) if "Compare folders" in row)
    term.send(HOME + DOWN * (choice - first) + ENTER)
    term.wait_for("Size and time", absent="User menu")


def compare_and_copy(binary, root, contents):
    mode = "content" if contents else "metadata"
    left, right = root / f"{mode}-left", root / f"{mode}-right"
    left.mkdir()
    right.mkdir()
    timestamp = 1_700_000_000
    for panel, side, offset in [(left, b"left", 0), (right, b"rght", 11)]:
        (panel / "same.txt").write_bytes(b"unchanged")
        (panel / "bytes.dat").write_bytes(side)
        (panel / "clock.txt").write_bytes(b"same bytes, different time")
        (panel / "size.bin").write_bytes(side * (1 + offset))
        for entry in panel.iterdir():
            time = timestamp + (offset if entry.name == "clock.txt" else 0)
            os.utime(entry, (time, time))
        paired = panel / "sub"
        paired.mkdir()
        (paired / "deep.txt").write_bytes(side)
    (left / "left-only.txt").write_bytes(b"left exclusive")
    (right / "right-only.txt").write_bytes(b"right exclusive")

    # Metadata copies right-to-left, Contents left-to-right. The previous mark for
    # the unchanged directory must be replaced, and the paired directory stays shallow.
    src, dst = (left, right) if contents else (right, left)
    unique = "left-only.txt" if contents else "right-only.txt"
    usual = "clock.txt" if contents else "bytes.dat"
    unchanged = {name: (dst / name).stat().st_ino for name in ["same.txt", usual]}
    original_nested = (dst / "sub/deep.txt").read_bytes()
    with launch(binary, left, right) as term:
        term.wait_for("right-only.txt")
        term.send(HOME + DOWN + INSERT)
        term.wait_for("1 selected")
        compare_dialog(term, shortcut=contents)
        term.send(b"c" if contents else ENTER)
        left_count = 3 if contents or release_series(binary) < (0, 17) else 2
        term.wait_for(f"Compare finished · {left_count} left marked · 3 right marked")
        if not contents:
            term.send(TAB)
        confirm_copy(term)
        for name in sorted(["size.bin", "bytes.dat" if contents else "clock.txt"]):
            term.wait_screen(f"collision for {name}", lambda screen: (
                "Destination exists" in screen and f"/{name}" in screen
            ))
            term.send(b"o")
        term.wait_for("Copy finished · 3 copied · 0 skipped · 0 errors")
        assert (dst / unique).read_bytes() == (src / unique).read_bytes()
        assert (dst / "size.bin").read_bytes() == (src / "size.bin").read_bytes()
        assert (dst / "sub/deep.txt").read_bytes() == original_nested
        assert all((dst / name).stat().st_ino == inode for name, inode in unchanged.items())
        assert ((dst / "bytes.dat").read_bytes() == (src / "bytes.dat").read_bytes()) == contents
        term.send(F10)


def cancel_compare(binary, root):
    left, right = root / "cancel-left", root / "cancel-right"
    left.mkdir()
    right.mkdir()
    for panel, name in [(left, "a-left"), (right, "a-right")]:
        (panel / name).write_text(name)
        with (panel / "z-sparse").open("wb") as stream:
            stream.truncate(16 << 30)
    with launch(binary, left, right) as term:
        term.wait_for("a-left")
        term.send(HOME + DOWN + INSERT + TAB + HOME + DOWN + INSERT + TAB)
        term.wait_screen("one mark on each side", lambda s: s.count("1 selected") == 2)
        compare_dialog(term)
        term.send(b"c")
        term.wait_for("Comparing")
        term.send(ESC)
        term.wait_screen("cancelled comparison retaining both marks", lambda screen: (
            "cancelled" in screen.lower() and screen.count("1 selected") == 2
        ))
        confirm_copy(term)
        term.wait_for("Copy finished · 1 copied · 0 skipped · 0 errors")
        assert (right / "a-left").read_text() == "a-left"
        term.send(TAB)
        confirm_copy(term)
        term.wait_for("Copy finished · 1 copied · 0 skipped · 0 errors", absent="Copy selection")
        # Both jobs have the same summary. Wait for the destination panel to refresh.
        term.wait_screen("second marked copy in left panel", lambda screen: any(
            row.startswith("║a-right") for row in screen.splitlines()
        ))
        term.send(F10)
    assert (left / "a-right").read_text() == "a-right"


def compare_archive(binary, root):
    left, right = root / "archive-left", root / "archive-right"
    left.mkdir()
    right.mkdir()
    with zipfile.ZipFile(left / "pack.zip", "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("both", b"equal")
        archive.writestr("zip-only", b"from archive")
    (right / "both").write_bytes(b"equal")
    (right / "local-only").write_bytes(b"local")
    with launch(binary, left, right) as term:
        term.wait_for("pack.zip")
        term.send(HOME + DOWN + ENTER)
        term.wait_for("zip-only")
        compare_dialog(term)
        term.send(b"c")
        term.wait_for("Compare finished · 1 left marked · 1 right marked")
        confirm_copy(term)
        term.wait_for("Copy finished · 1 copied · 0 skipped · 0 errors")
        assert (right / "zip-only").read_bytes() == b"from archive"
        term.send(F10)


PLUGIN = """#!/usr/bin/env python3
import base64, json, struct, sys
from pathlib import Path

def frame():
    length, = struct.unpack(">I", sys.stdin.buffer.read(4))
    return json.loads(sys.stdin.buffer.read(length))

def send(message):
    data = json.dumps(message).encode()
    sys.stdout.buffer.write(struct.pack(">I", len(data)) + data)
    sys.stdout.buffer.flush()

hello = frame()
assert hello["method"] == "hello" and hello["major"] == 1
send({"major": 1})
request = frame()
assert request["method"] == "preview.render"
params = request["params"]
Path(__file__).with_name("request.json").write_text(json.dumps(params))
send({"id": request["id"], "result": {"heading": "Third-party preview",
      "lines": [base64.b64decode(params["data"])[:15].decode().upper()]}})
"""


def install_plugin(directory, name, extension, script):
    directory.mkdir(parents=True)
    manifest = (f'id = "qa.{directory.name}"\nname = "{name}"\nexecutable = "preview"\n'
                f'protocol_major = 1\nroles = ["preview.render"]\nextensions = ["{extension}"]\n')
    (directory / "plugin.toml").write_text(manifest)
    if script:
        executable = directory / "preview"
        executable.write_text(script)
        executable.chmod(0o755)


def independent_plugin(binary, root):
    profile = root / "profile"
    plugins = profile / "plugins"
    left, right = root / "plugin-left", root / "plugin-right"
    left.mkdir()
    right.mkdir()
    good = plugins / "fixture"
    install_plugin(good, "Fixture provider", "fixture", PLUGIN)
    install_plugin(right / "plugins" / "decoy", "Browsed decoy", "fixture", PLUGIN)
    payload = b"fixture message" + b"!" * 70000
    source = left / "a sample.fixture"
    source.write_bytes(payload)
    (left / "b.broken").write_bytes(b"fallback still renders")
    log = good / "request.json"
    with launch(binary, left, right, env={"FARMA_HOME": str(profile)}) as term:
        term.wait_for(source.name)
        term.send(F11)
        screen = term.wait_screen("discovered fixture with supported format", lambda text: all(
            part in text for part in ("qa.fixture", "Fixture provider", "preview.render", "Formats  .fixture")
        ))
        assert "Browsed decoy" not in screen and not log.exists()
        install_plugin(plugins / "broken", "Broken provider", "broken",
                       "#!/nonexistent/farma-test-interpreter\n")
        install_plugin(plugins / "missing", "Missing executable", "missing", None)
        invalid = plugins / "invalid"
        invalid.mkdir()
        (invalid / "plugin.toml").write_text("id = [")
        term.send(F5)
        term.wait_for("qa.broken")
        term.send(HOME + DOWN * 2)
        term.wait_for("invalid plugin.toml")
        term.send(DOWN)
        term.wait_for("No such file or directory")
        term.wait_for("missing/plugin.toml")
        assert not log.exists()
        term.send(ESC)
        term.wait_panels(absent="Broken provider")
        term.send(HOME + DOWN + CTRL_Q)
        term.wait_for("Third-party preview")
        term.wait_for("FIXTURE MESSAGE")
        request = json.loads(log.read_text())
        assert request["name"] == source.name and request["extension"] == "fixture"
        assert request["size"] == len(payload) and request["truncated"] is True
        assert base64.b64decode(request["data"]) == payload[:65536]
        term.send(F11)
        term.wait_for("qa.broken")
        term.send(DOWN)
        term.wait_for("Last preview succeeded")
        term.send(ESC)
        term.wait_for("Third-party preview", absent="Last preview succeeded")
        term.send(DOWN)
        term.wait_for("fallback still renders", absent="Third-party preview")
        term.send(F11)
        term.wait_screen("startup failure with OS diagnostic", lambda text: (
            "qa.broken" in text and re.search(r"Preview failed · [^\s║]", text)
        ))
        term.send(ESC)
        term.wait_for("fallback still renders", absent="Broken provider")
        term.send(F10)


def bundled_plugin(binary, root):
    table = root / "data"
    table.mkdir()
    (table / "report.CSV").write_text('city,count\n"Paris, France",17\nLima,5\n')
    with launch(binary, table, table) as term:
        term.wait_for("report.CSV")
        term.send(HOME + DOWN + CTRL_Q)
        term.wait_for("Table preview")
        term.wait_for("2 columns · 2 data rows")
        term.wait_for("Paris, France │ 17")
        term.send(F11)
        term.wait_screen("bundled provider formats and last result", lambda text: all(
            part in text for part in ("org.farma.delimited", "Delimited table", ".csv, .tsv",
                                      "Last preview succeeded")
        ))
        term.send(ESC)
        term.wait_for("Table preview", absent="org.farma.delimited")
        term.send(F10)
    print("The installed Delimited table plugin rendered a quoted CSV and reported success in F11.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", type=Path, default=Path("target/debug/farma"))
    binary = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-compare-") as fixture:
        root = Path(fixture)
        compare_and_copy(binary, root, False)
        compare_and_copy(binary, root, True)
        cancel_compare(binary, root)
        compare_archive(binary, root)
        independent_plugin(binary, root)
        if (binary.parent.parent / "share/farma/plugins/delimited").is_dir():
            bundled_plugin(binary, root)
    print("Panel comparison, marked F5 copies, cancellation, F11 discovery and independent previews passed.")

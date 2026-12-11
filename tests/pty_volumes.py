"""Exercise panel-specific volume menus with real mount points."""
from contextlib import contextmanager
from pathlib import Path
import subprocess
import sys
import tempfile
import zipfile
from unittest.mock import patch

import pty_smoke
from pty_smoke import DOWN, END, HOME, INSERT, launch

LEFT, RIGHT = b"\x1b[1;3P", b"\x1b[1;3Q"
ESC, ENTER, F10 = b"\x1b", b"\r", b"\x1b[21~"


@contextmanager
def test_volume(base):
    if sys.platform != "darwin":
        yield Path("/dev/shm"), None
        return
    mount = base / ("Volume " + base.name)
    mount.mkdir()
    image = base / "volume.dmg"
    subprocess.run(["hdiutil", "create", "-quiet", "-size", "16m", "-fs", "APFS",
                    "-volname", "Farma volume test", image], check=True)
    subprocess.run(["hdiutil", "attach", "-quiet", "-nobrowse", "-mountpoint", mount, image], check=True)
    attached = True

    def detach():
        nonlocal attached
        subprocess.run(["hdiutil", "detach", "-quiet", mount], check=True)
        attached = False

    try:
        yield mount, detach
    finally:
        if attached:
            detach()


def check(binary, base, volume, detach):
    left = base / "left"
    left.mkdir()
    (left / "left-mark").touch()
    right = Path(tempfile.mkdtemp(prefix="farma-vol-", dir=volume))
    profile = base / "profile"
    profile.mkdir()
    (right / "right-mark").touch()
    try:
        with launch(binary, left, right, env={"FARMA_HOME": str(profile)}) as term:
            term.wait_for("right-mark")
            term.send(HOME + DOWN + INSERT + RIGHT)
            term.wait_for("Right panel volumes")
            term.send(ESC)
            term.wait_for("right-mark", absent="Right panel volumes")
            term.wait_for("1 selected")
            term.send(RIGHT)
            term.wait_for("Right panel volumes")
            term.send(ENTER)  # The volume containing the right panel starts highlighted.
            term.wait_for(right.name, absent="right-mark")
            term.wait_for("1 selected")
            term.send(b"\t")  # Focus stayed on the left when selecting for the right.
            term.wait_for(str(volume) + ">")
            term.send(LEFT)
            term.wait_for("Left panel volumes")
            term.send(HOME + ENTER)
            term.wait_screen("only the left panel moved to /", lambda s:
                             "left-mark" not in s and right.name in s and str(volume) + ">" in s)
            term.send(F10)

        # Use the menu fallback to change the passive panel while the left has focus.
        with launch(binary, left, right) as term:
            term.wait_for("right-mark")
            term.send(b"\x1br")  # Alt+R opens the right panel menu.
            term.wait_for("Mounted volumes")
            term.send(END + ENTER)
            term.wait_for("Right panel volumes")
            term.send(ENTER)
            term.wait_for(right.name, absent="right-mark")
            term.wait_for(str(left) + ">")
            term.send(F10)

        # Leave an archive panel for its containing volume.
        with zipfile.ZipFile(right / "sample.zip", "w") as archive:
            archive.writestr("archived-marker", "inside")
        try:
            with launch(binary, right, left) as term:
                term.wait_for("sample.zip")
                term.send(END + ENTER)
                term.wait_for("archived-marker")
                term.send(LEFT)
                term.wait_for("Left panel volumes")
                term.send(ENTER)
                term.wait_for(right.name, absent="archived-marker")
                term.wait_for(str(volume) + ">")
                term.wait_for("left-mark")
                term.send(F10)
        finally:
            (right / "sample.zip").unlink()

        (profile / "config.toml").write_text('[panels]\nleft_volumes = "Ctrl+W"\n')
        with patch.object(pty_smoke, "COLS", 44), launch(binary, left, right, env={
                "FARMA_HOME": str(profile), "LC_ALL": "ja_JP.UTF-8"}) as term:
            term.wait_for("left-mark")
            term.send(b"\x17")
            screen = term.wait_for("左パネルのボリューム")
            title_row = next(i for i, row in enumerate(screen.splitlines()) if "左パネルのボリューム" in row)
            term.send(HOME)
            # The root is the first entry. Mouse coordinates count terminal cells from one.
            term.send(f"\x1b[<0;22;{title_row + 2}M".encode())
            term.wait_for("/>", absent="left-mark")
            term.send(F10)
    finally:
        (right / "right-mark").unlink()
        right.rmdir()

    if detach:
        # Start elsewhere so detaching the image can succeed while the picker is open.
        with launch(binary, left, left) as term:
            term.wait_for("left-mark")
            term.send(RIGHT)
            screen = term.wait_for(volume.name)
            rows = screen.splitlines()
            header = next(i for i, row in enumerate(rows) if "Right panel volumes" in row)
            choice = next(i for i, row in enumerate(rows) if volume.name in row)
            term.send(HOME + DOWN * (choice - header - 1))
            detach()
            term.send(ENTER)
            term.wait_for("Volume is no longer mounted")
            assert "left-mark" in term.wait_panels()
            term.send(F10)


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-volumes-") as d:
        root = Path(d).resolve()
        with test_volume(root) as (volume, detach):
            check(binary, root, volume, detach)
    print("Mounted-volume menus passed for both panels, focus, cancellation, keymaps and Japanese.")

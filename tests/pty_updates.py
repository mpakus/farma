"""Exercise update consent and package publication in a disposable profile and prefix."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile
import tempfile
import time
from unittest.mock import patch

import pty_smoke
from pty_smoke import DOWN, HOME, launch

ENTER, ESC, F10 = b"\r", b"\x1b", b"\x1b[21~"
LEFT, RIGHT, OPTIONS = b"\x1b[D", b"\x1b[C", b"\x1bo"


def option(term, row, label="Check for updates"):
    term.send(OPTIONS)
    term.wait_for(label)
    term.send(HOME + DOWN * row + ENTER)


def prompt(term):
    term.wait_for("Skip this version")
    term.wait_for("Fixture release notes")


def fixture(root, version, target):
    package = f"farma-{version}-{target}"
    blob = root / "archive"
    with tarfile.open(blob, "w:gz") as tar:
        for name, data, mode in [
            ("bin/farma", f"#!/bin/sh\necho 'farma {version}'\n".encode(), 0o755),
            ("build.json", json.dumps({"version": version, "target": target}).encode(), 0o644),
            ("share/farma/plugins/sample", b"updated plugin", 0o644),
        ]:
            info = tarfile.TarInfo(f"{package}/{name}")
            info.size, info.mode = len(data), mode
            tar.addfile(info, io.BytesIO(data))
    asset = {"name": package + ".tar.gz", "size": blob.stat().st_size,
             "digest": "sha256:" + hashlib.sha256(blob.read_bytes()).hexdigest()}
    (root / "latest").write_text(json.dumps({"tag_name": "v" + version, "body": "Fixture release notes",
                                              "prerelease": False, "draft": False, "assets": [asset]}))


def install_copy(binary, root, current, target):
    exe = root / "bin/farma"
    exe.parent.mkdir(parents=True)
    shutil.copy2(binary, exe)
    (root / "build.json").write_text(json.dumps({"version": current, "target": target}))
    return exe


def check(binary, tmp):
    current = subprocess.check_output([binary, "--version"], text=True).strip().split()[1]
    major = int(current.split(".")[0])
    version, newer = f"{major+1}.0.0", f"{major+2}.0.0"
    metadata = binary.parent.parent / "build.json"
    arch = platform.machine().replace("arm64", "aarch64")
    target = (json.loads(metadata.read_text())["target"] if metadata.is_file() else
              arch + ("-apple-darwin" if platform.system() == "Darwin" else "-unknown-linux-gnu"))
    profile, helpers, home, cwd = [tmp / s for s in ("profile", "helpers", "home", "panels")]
    for d in (profile, helpers, home, cwd):
        d.mkdir()
    env = {"FARMA_HOME": str(profile), "HOME": str(home), "PATH": str(helpers) + ":" + os.environ["PATH"],
           "FIXTURE_ROOT": str(tmp)}
    curl = helpers / "curl"
    curl.write_text("""#!/usr/bin/env python3
import os, pathlib, shutil, sys, time
root = pathlib.Path(os.environ['FIXTURE_ROOT'])
url = sys.argv[-1]
assert url.startswith('https://')
src = 'latest' if url == 'https://api.github.com/repos/mpakus/farma/releases/latest' else 'archive'
with (root/'calls').open('a') as log: print(src, file=log)
if src == 'archive':
    assert url.startswith('https://github.com/mpakus/farma/releases/download/v')
    if (root/'slow').exists(): time.sleep(20)
    if (root/'fail').exists(): sys.exit(22)
shutil.copyfile(root/src, sys.argv[sys.argv.index('--output')+1])
""")
    curl.chmod(0o755)
    calls = tmp / "calls"
    package = tmp / "standalone"
    exe = install_copy(binary, package, current, target)
    original = hashlib.sha256(exe.read_bytes()).hexdigest()
    (package / "user-file").write_text("preserve me")
    fixture(tmp, version, target)
    with launch(exe, cwd, cwd, env=env) as term:
        term.wait_panels()
        option(term, 1)
        prompt(term)
        assert calls.read_text().splitlines() == ["latest"]
        term.send(ENTER)  # Later is the initial focus.
        term.wait_panels(absent="Skip this version")
        option(term, 1)
        prompt(term)
        term.send(RIGHT + ENTER)
        term.wait_panels(absent="Skip this version")
        assert (profile / "skip-update").read_text().strip() == version
        assert "archive" not in calls.read_text()
        option(term, 2)
        term.wait_for("Automatic checks enabled.")
        term.send(F10)

    def due():
        (profile / "last-update-check").write_text("0")
    due()
    with launch(exe, cwd, cwd, env=env) as term:
        term.wait_panels()
        # A manual check still offers the version that automatic checks skip.
        for _ in range(100):
            if calls.read_text().count("latest") >= 3:
                break
            time.sleep(0.03)
        assert calls.read_text().count("latest") == 3
        time.sleep(0.15)
        option(term, 1)
        prompt(term)
        term.send(ESC)
        term.wait_panels(absent="Skip this version")
        option(term, 2)
        term.wait_for("Automatic checks disabled.")
        term.send(F10)
    due()
    old_calls = calls.read_text()
    with launch(exe, cwd, cwd, env=env) as term:
        term.wait_panels()
        time.sleep(0.2)
        assert calls.read_text() == old_calls
        fixture(tmp, newer, target)
        option(term, 2)
        prompt(term)
        term.wait_for(newer)
        (tmp / "fail").touch()
        term.send(LEFT + ENTER)
        term.wait_for("Update download failed.")
        (tmp / "fail").unlink()
        option(term, 1)
        prompt(term)
        (tmp / "slow").touch()
        term.send(LEFT + ENTER)
        term.wait_for("Installing update")
        term.send(ESC)
        term.wait_for("Update cancelled.")
        (tmp / "slow").unlink()
        option(term, 1)
        prompt(term)
        data = (tmp / "archive").read_bytes()
        (tmp / "archive").write_bytes(b"!" + data[1:])
        term.send(LEFT + ENTER)
        term.wait_for("Update checksum verification failed.")
        assert hashlib.sha256(exe.read_bytes()).hexdigest() == original
        assert not list(tmp.glob(".farma-update-*"))
        (tmp / "archive").write_bytes(data)
        option(term, 1)
        prompt(term)
        term.send(LEFT + ENTER)
        term.wait_for("Update installed.")
        term.send(F10)
    assert subprocess.check_output([exe, "--version"], text=True).strip() == f"farma {newer}"
    assert (package / "share/farma/plugins/sample").read_bytes() == b"updated plugin"
    assert next(tmp.glob(".farma-update-*/package/user-file")).read_text() == "preserve me"

    # The per-user installer keeps its previous release and switches a single symlink.
    store = home / ".local/share/farma"
    old = store / f"farma-{current}-{target}"
    managed = install_copy(binary, old, current, target)
    (old / ".farma-release").write_text(original)
    link = home / ".local/bin/farma"
    link.parent.mkdir(parents=True)
    link.symlink_to(managed)
    with launch(link, cwd, cwd, env=env) as term:
        term.wait_panels()
        option(term, 1)
        prompt(term)
        term.send(LEFT + ENTER)
        term.wait_for("Update installed.")
        term.send(F10)
    assert link.resolve() == store / f"farma-{newer}-{target}/bin/farma"
    assert hashlib.sha256(managed.read_bytes()).hexdigest() == original
    assert (link.resolve().parents[1] / ".farma-release").read_text().strip() == hashlib.sha256(data).hexdigest()

    # Homebrew owns its Cellar. Exercise that route without changing a real tap during tests.
    prefix = tmp / "brew"
    keg = prefix / f"Cellar/farma/{current}"
    brewed = install_copy(binary, keg, current, target)
    brew = prefix / "bin/brew"
    brew.parent.mkdir()
    brew.write_text(f'''#!/bin/sh
echo "$*" >> "$FIXTURE_ROOT/brew-calls"
case "$1" in
update) exit 0 ;;
info) echo '{{"formulae":[{{"versions":{{"stable":"{newer}"}}}}]}}' ;;
upgrade) exit 0 ;;
*) exit 1 ;;
esac
''')
    brew.chmod(0o755)
    opt = prefix / "opt/farma/bin/farma"
    opt.parent.mkdir(parents=True)
    opt.symlink_to(exe)
    with launch(brewed, cwd, cwd, env=env) as term:
        term.wait_panels()
        option(term, 1)
        prompt(term)
        term.send(LEFT + ENTER)
        term.wait_for("Update installed.")
        term.send(F10)
    assert (tmp / "brew-calls").read_text().splitlines() == [
        "update", "info --json=v2 mpakus/tap/farma", "upgrade mpakus/tap/farma"]
    assert hashlib.sha256(brewed.read_bytes()).hexdigest() == original

    with patch.object(pty_smoke, "COLS", 48), launch(binary, cwd, cwd,
            env={**env, "LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("設定")
        option(term, 1, "更新を確認")
        term.wait_for("このバージョンをスキップ")
        term.send(ESC)
        term.wait_for("設定", absent="このバージョンをスキップ")
        term.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        check(args.binary.resolve(), Path(temp).resolve())
    print("Update consent, persistent preferences, cancellation, checksum failures and all three installation channels passed.")

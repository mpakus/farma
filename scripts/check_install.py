"""Verify and exercise a Farma package from a read-only installation and a fresh profile."""

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import sys
import tarfile
import tempfile


ROOT = Path(__file__).resolve().parents[1]
MEDIA_TOOLS = ("ffmpeg", "ffprobe", "pdfinfo", "pdftotext", "pdftoppm")


def verify_checksum(archive):
    sidecar = archive.with_suffix(archive.suffix + ".sha256")
    expected = sidecar.read_text(encoding="ascii").split()
    with archive.open("rb") as stream:
        actual = hashlib.file_digest(stream, "sha256").hexdigest()
    if expected != [actual, archive.name]:
        raise RuntimeError(f"Checksum mismatch for {archive.name}")
    return actual


def unpack(archive, parent):
    prefix = archive.name.removesuffix(".tar.gz")
    maximum = 256 * 1024 * 1024
    with tarfile.open(archive, mode="r:gz") as package:
        for member in package:
            name = PurePosixPath(member.name)
            if (not member.isfile() or member.size < 0 or len(name.parts) < 2
                    or name.parts[0] != prefix or ".." in name.parts):
                raise RuntimeError(f"Unexpected archive entry {member.name!r}")
            maximum -= member.size
            if maximum < 0:
                raise RuntimeError("Package exceeds the installation test size limit")
            destination = parent.joinpath(*name.parts)
            destination.parent.mkdir(parents=True, exist_ok=True)
            with package.extractfile(member) as source, destination.open("xb") as target:
                shutil.copyfileobj(source, target)
            destination.chmod(0o555 if member.mode & 0o111 else 0o444)
    return parent / prefix


def verify_install(args):
    archive = args.archive.resolve(strict=True)
    verify_checksum(archive)
    if os.geteuid() == 0:
        raise RuntimeError("Run the clean-install tests as an unprivileged account")
    with tempfile.TemporaryDirectory(prefix="farma-install-") as work:
        work = Path(work)
        prefix = unpack(archive, work)
        info = json.loads((prefix / "build.json").read_text(encoding="utf-8"))
        required = ("README.md", "THIRD_PARTY.md", "config/farma.toml", "docs/install.md")
        has_find = (prefix / "docs/PLAN.md").is_file()
        if has_find:
            required += ("LICENSE",)
        for name in required:
            if not (prefix / name).is_file():
                raise RuntimeError(f"Package is missing {name}")
        directories = [prefix, *(path for path in prefix.rglob("*") if path.is_dir())]
        for directory in directories:
            directory.chmod(0o555)
        try:
            if os.access(prefix, os.W_OK):
                raise RuntimeError("Installation prefix is writable")
            binary = prefix / "bin/farma"
            environment = {key: value for key, value in os.environ.items()
                           if not key.startswith("FARMA_")}
            environment["FARMA_HOME"] = str(work / "profile")
            version = subprocess.check_output([binary, "--version"], env=environment, text=True).strip()
            if version != f'farma {info["version"]}':
                raise RuntimeError(f"Version mismatch in installed binary: {version!r}")
            if info["macos_signature"] is not None:
                subprocess.run(["codesign", "--verify", "--strict", binary], check=True)

            suites = ["pty_smoke.py", "pty_milestone2.py", "pty_editor.py", "pty_settings.py"]
            if (prefix / "docs/classic-ui.md").is_file():
                suites.extend(("pty_classic.py", "pty_foreground.py"))
            if has_find:
                suites.append("pty_search.py")
            major_minor = tuple(map(int, info["version"].split(".")[:2]))
            if major_minor >= (0, 4):
                suites.append("pty_panel_viewer.py")
            if major_minor >= (0, 6):
                suites.append("pty_file_ops.py")
            if major_minor >= (0, 7):
                plugin = prefix / "share/farma/plugins/delimited"
                if not (plugin / "plugin.toml").is_file() or not os.access(plugin / "preview.py", os.X_OK):
                    raise RuntimeError("Packaged table preview plugin is missing or not executable")
                suites.append("pty_compare_plugins.py")
            if major_minor >= (0, 8):
                suites.append("pty_language.py")
            if major_minor >= (0, 9):
                suites.append("pty_panel_open.py")
            if major_minor >= (0, 10):
                suites.append("pty_encoding.py")
            if major_minor >= (0, 11):
                suites.append("pty_pack.py")
            if major_minor >= (0, 12):
                suites.append("pty_archive_formats.py")
            if major_minor >= (0, 13):
                suites.append("pty_git.py")
            if major_minor >= (0, 14):
                suites.append("pty_fast_find.py")
            if major_minor >= (0, 15):
                suites.append("pty_folders.py")
            if major_minor >= (0, 16):
                suites.append("pty_updates.py")
            if major_minor >= (0, 17):
                suites.append("pty_cursor_ops.py")
            if major_minor >= (0, 18):
                suites.append("pty_volumes.py")
            if major_minor >= (0, 19):
                suites.append("pty_selection.py")
            if major_minor >= (0, 20):
                suites.append("pty_folder_panels.py")
            if major_minor >= (0, 21):
                suites.append("pty_documents.py")
            if major_minor >= (0, 22):
                suites.append("pty_advanced_search.py")
            if major_minor >= (0, 23):
                suites.append("pty_commands.py")
            if major_minor >= (0, 24):
                suites.append("pty_advanced_documents.py")
            if major_minor >= (0, 25):
                suites.extend(("pty_advanced_copy.py", "pty_links.py", "pty_attributes.py"))
            if major_minor >= (0, 26):
                plugin = prefix / "share/farma/plugins/search-results"
                if not (plugin / "plugin.toml").is_file() or not os.access(plugin / "panel.sh", os.X_OK):
                    raise RuntimeError("Packaged search results panel provider is missing or not executable")
                suites.append("pty_temp_panel.py")
            if major_minor >= (0, 27):
                suites.append("pty_docker.py")
            if major_minor >= (0, 28):
                suites.append("pty_kubernetes.py")
            if major_minor >= (0, 29):
                example = prefix / "docs/agent-runs/example"
                for filename in ("run.json", "task.md", "transcript.md", "files.txt", "change.diff"):
                    if not (example / filename).is_file():
                        raise RuntimeError(f"Missing agent run example file {filename}")
                suites.append("pty_agent_runs.py")
            if major_minor >= (0, 30):
                suites.append("pty_processes.py")
            if major_minor >= (0, 31):
                suites.append("pty_recursive.py")
            if major_minor >= (0, 32):
                suites.append("pty_batch.py")
            if major_minor >= (0, 33):
                suites.append("pty_actions.py")
            if major_minor >= (0, 34):
                suites.append("pty_sftp.py")
            if major_minor >= (0, 35):
                suites.append("pty_working_sets.py")
            if major_minor >= (0, 36):
                suites.append("doctor.py")
            if major_minor >= (0, 37):
                suites.append("pty_panel_controls.py")
            if major_minor >= (0, 38):
                suites.append("pty_copy_commands.py")
            if major_minor >= (0, 39):
                suites.append("pty_filter_scope.py")
            if major_minor >= (0, 40):
                suites.append("pty_document_controls.py")
            if major_minor >= (0, 41):
                suites.append("pty_customization.py")
            if major_minor >= (0, 44):
                suites.append("pty_gallery.py")
                if args.with_gallery_media:
                    suites.append("pty_gallery_media.py")
            if args.with_helpers:
                missing = [tool for tool in MEDIA_TOOLS if shutil.which(tool) is None]
                if missing:
                    raise RuntimeError("Missing optional test helpers: " + ", ".join(missing))
                suites.append("pty_rich.py")
                if major_minor >= (0, 5):
                    suites.append("pty_media.py")
                if major_minor >= (0, 45):
                    suites.append("pty_tgk.py")
            for suite in suites:
                command = [sys.executable, ROOT / "tests" / suite, binary]
                if suite == "pty_media.py" and args.fixture_ffmpeg:
                    command.extend(("--fixture-ffmpeg", args.fixture_ffmpeg.resolve()))
                if suite == "pty_editor.py" and args.rust_analyzer:
                    command.extend(("--rust-analyzer", args.rust_analyzer))
                if suite == "pty_file_ops.py" and args.cross_device_dir:
                    command.extend(("--cross-device-dir", args.cross_device_dir.resolve()))
                subprocess.run(command, cwd=work, env=environment, check=True)
        finally:
            for directory in directories:
                directory.chmod(0o755)
    print(f"Verified {archive.name} from a read-only installation")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--with-helpers", action="store_true", help="require and test FFmpeg and Poppler")
    parser.add_argument("--fixture-ffmpeg", type=Path, help="use a separate encoder for media test fixtures")
    parser.add_argument("--with-gallery-media", action="store_true",
                        help="test HEIC, DNG, large photos and video posters with FFmpeg, libheif and LibRaw")
    parser.add_argument("--rust-analyzer", type=Path, help="run the editor PTY against this language server")
    parser.add_argument("--cross-device-dir", type=Path, help="writable test directory on a second filesystem")
    verify_install(parser.parse_args())

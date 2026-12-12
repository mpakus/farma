"""Check the preview helper diagnostics without relying on installed media tools."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile

TOOLS = ("ffmpeg", "ffprobe", "pdfinfo", "pdftotext", "pdftoppm")


def check(binary, root):
    env = {k: v for k, v in os.environ.items() if not k.startswith("FARMA_")}
    env.update(PATH=str(root), FARMA_HOME=str(root / "profile"), LC_ALL="C")

    def run(*args, code=0, **overrides):
        result = subprocess.run([binary, *args], env={**env, **overrides}, capture_output=True,
                                timeout=12, text=True, check=False)
        assert result.returncode == code, result
        return result.stdout

    assert "--doctor" in run("--help")
    missing = run("--doctor", code=1)
    for tool in TOOLS:
        assert f"{tool} not installed" in missing and f"FARMA_{tool.upper()}" in missing
        path = root / tool
        flag = "-version" if tool.startswith("ff") else "-v"
        path.write_text(f'#!/bin/sh\n[ "$#" = 1 ] && [ "$1" = "{flag}" ]\n')
        path.chmod(0o755)

    override = root / "custom probe"
    (root / "ffprobe").rename(override)
    output = run("--doctor", FARMA_FFPROBE=str(override))
    assert str(override) in output and output.count("Available") == 5
    (root / "pdftotext").chmod(0o644)
    (root / "pdftoppm").write_text("#!/bin/sh\nexit 8\n")
    output = run("--doctor", code=1, FARMA_FFMPEG="", FARMA_FFPROBE="relative")
    assert "ffmpeg not installed" in output and "FARMA_FFPROBE must be an absolute" in output
    assert str(root / "pdftotext") in output and "pdftoppm failed" in output
    assert output.count("Available") == 1
    assert "インストール" in run("--doctor", code=1, LC_ALL="ja_JP.UTF-8")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        check(Path(sys.argv[1]).resolve(strict=True), Path(folder))
    print("Preview helper lookup, version flags, overrides, missing and broken programs and Japanese passed.")

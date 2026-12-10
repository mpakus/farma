"""Exercise the generated shell installer's publication and recovery without a network."""
import hashlib
import io
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest

TEMPLATE = (Path(__file__).resolve().parents[1] / "scripts/install.sh.in").read_text()
TARGET = "x86_64-unknown-linux-gnu"


class InstallerTest(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.home = self.root / "home with spaces"
        self.home.mkdir()
        self.bin = self.home / ".local/bin/farma"
        self.store = self.home / ".local/share/farma"
        tools = self.root / "tools"
        tools.mkdir()
        self.env = {**os.environ, "HOME": str(self.home), "PATH": f"{tools}:/usr/bin:/bin",
                    "SHELL": "/bin/sh", "FAKE_GLIBC": "glibc 2.36"}
        # Exercise the Linux distribution logic as well on macOS.
        for name, code in {
            "uname": 'case "$1" in -s) echo Linux;; -m) echo x86_64;; esac',
            "getconf": 'printf "%s\\n" "$FAKE_GLIBC"',
            "curl": 'while [ "$1" != --output ]; do shift; done\ncp "$FIXTURE" "$2"',
        }.items():
            exe = tools / name
            exe.write_text("#!/bin/sh\n" + code + "\n")
            exe.chmod(0o755)

    def release(self, version):
        package = f"farma-{version}-{TARGET}"
        asset = self.root / (package + ".tar.gz")
        with tarfile.open(asset, "w:gz") as archive:
            for name, contents, mode in [
                ("bin/farma", f"#!/bin/sh\necho 'farma {version}'\n", 0o755),
                ("THIRD_PARTY.md", "notices\n", 0o644),
            ]:
                encoded = contents.encode()
                entry = tarfile.TarInfo(f"{package}/{name}")
                entry.size, entry.mode = len(encoded), mode
                archive.addfile(entry, io.BytesIO(encoded))
        self.env["FIXTURE"] = str(asset)
        triple = TARGET.upper().replace("-", "_")
        self.script = TEMPLATE.replace("@VERSION@", version).replace(
            f"@SHA256_{triple}@", hashlib.sha256(asset.read_bytes()).hexdigest()
        ).replace(f"@MIN_{triple}@", "2.34")
        return asset

    def install(self, *, ok=True):
        result = subprocess.run(["sh"], input=self.script, text=True, capture_output=True, env=self.env)
        self.assertEqual(result.returncode == 0, ok, result.stderr)
        self.assertFalse(list(self.store.glob(".stage.*")))
        self.assertFalse(list(self.bin.parent.glob(".farma-link.*")))
        return result

    def active_version(self):
        return subprocess.check_output([self.bin, "--version"], text=True).strip()

    def test_install_repeat_and_upgrade(self):
        settings = self.home / ".config/farma/config.toml"
        settings.parent.mkdir(parents=True)
        settings.write_text("quick_view = true\n")
        self.release("1.0.0")
        self.assertIn('export PATH="$HOME/.local/bin:$PATH"', self.install().stdout)
        self.env["SHELL"] = "/usr/local/bin/fish"
        self.assertIn("fish_add_path", self.install().stdout)
        self.release("1.1.0")
        self.install()
        self.assertEqual(self.active_version(), "farma 1.1.0")
        self.assertEqual((self.bin.resolve().parents[1] / "THIRD_PARTY.md").read_text(), "notices\n")
        self.assertEqual(settings.read_text(), "quick_view = true\n")

    def test_checksum_failure_preserves_old_install(self):
        self.release("1.0.0")
        self.install()
        self.release("1.1.0").write_bytes(b"broken")
        self.assertIn("Checksum", self.install(ok=False).stderr)
        self.assertEqual(self.active_version(), "farma 1.0.0")

    def test_existing_file_and_unmanaged_symlink(self):
        self.release("1.0.0")
        self.bin.parent.mkdir(parents=True)
        self.bin.write_text("keep")
        self.install(ok=False)
        self.assertEqual(self.bin.read_text(), "keep")
        self.bin.unlink()
        outside = self.root / "other"
        self.bin.symlink_to(outside)
        self.install(ok=False)
        self.assertEqual(self.bin.readlink(), outside)

    def test_reject_unsupported_abi_and_busy_publisher(self):
        self.release("1.0.0")
        for libc in ("musl 1.2.4", "glibc 2.33"):
            self.env["FAKE_GLIBC"] = libc
            self.assertIn("glibc 2.34", self.install(ok=False).stderr)
        self.env["FAKE_GLIBC"] = "glibc 2.34"
        lock = self.store / ".install-lock"
        lock.mkdir(parents=True)
        self.install(ok=False)
        self.assertTrue(lock.is_dir())
        self.assertFalse(self.bin.exists())
        lock.rmdir()
        self.install()


if __name__ == "__main__":
    unittest.main()

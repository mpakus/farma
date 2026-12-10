"""Verify the notarization decision and payload without an Apple account."""

import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import package


class NotarizeTest(unittest.TestCase):
    def test_only_an_accepted_submission_can_be_packaged(self):
        with tempfile.TemporaryDirectory() as work:
            binary = Path(work) / "farma"
            binary.write_bytes(b"signed executable")
            for status in ("Accepted", "Invalid", "In Progress"):
                def response(command):
                    self.assertEqual(command[:3], ["xcrun", "notarytool", "submit"])
                    with zipfile.ZipFile(command[3]) as payload:
                        self.assertEqual(payload.namelist(), ["farma"])
                        self.assertEqual(payload.read("farma"), binary.read_bytes())
                    self.assertEqual(command[4:], ["--keychain-profile", "test", "--wait", "--output-format", "json"])
                    return json.dumps({"id": "test-submission", "status": status})

                with self.subTest(status=status), patch.object(package, "output", response):
                    if status == "Accepted":
                        self.assertEqual(package.notarize(binary, "test"), "test-submission")
                    else:
                        with self.assertRaisesRegex(RuntimeError, status):
                            package.notarize(binary, "test")
                self.assertEqual(list(Path(work).iterdir()), [binary])


if __name__ == "__main__":
    unittest.main()

"""Generate the Homebrew formula and user installer from verified release archives."""

import argparse
import json
from pathlib import Path
import re
import tempfile
import tomllib

from check_install import unpack, verify_checksum
from package import ROOT, TARGETS


def generate(directory, version):
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:[-+][0-9A-Za-z.-]+)*", version):
        raise ValueError(f"Invalid release version {version!r}")

    values = {"VERSION": version}
    outputs = ("install.sh", "farma.rb")
    with tempfile.TemporaryDirectory(dir=directory) as temporary:
        work = Path(temporary)
        for target in TARGETS:
            archive = directory / f"farma-{version}-{target}.tar.gz"
            digest = verify_checksum(archive)
            package = unpack(archive, work)
            info = json.loads((package / "build.json").read_text(encoding="utf-8"))
            if info["version"] != version or info["target"] != target:
                raise ValueError(f"Build manifest does not match {archive.name}")
            runtime = "macos" if target.endswith("-darwin") else "glibc"
            minimum = info["minimum_runtime"][runtime]
            if not re.fullmatch(r"[0-9]+(?:\.[0-9]+)+", minimum):
                raise ValueError(f"Invalid minimum {runtime} in {archive.name}")
            if not (package / "bin/farma").is_file():
                raise ValueError(f"No bin/farma in {archive.name}")
            key = target.upper().replace("-", "_")
            values[f"SHA256_{key}"] = digest
            values[f"MIN_{key}"] = minimum

        for name in outputs:
            template = (ROOT / "scripts" / f"{name}.in").read_text(encoding="utf-8")
            result = re.sub(r"@([A-Z][A-Z0-9_]+)@", lambda m: values[m[1]], template)
            (work / name).write_text(result, encoding="utf-8")
        (work / "install.sh").chmod(0o755)
        for name in outputs:
            (work / name).replace(directory / name)
            print(directory / name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dist", type=Path, default=ROOT / "dist",
                        help="directory containing all four archives and their checksums")
    parser.add_argument("--version", help="release version (defaults to Cargo.toml)")
    args = parser.parse_args()
    version = args.version or tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]
    generate(args.dist, version)

"""Build a locked Farma release and package it for macOS or Linux."""

import argparse
import gzip
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import zipfile


ROOT = Path(__file__).resolve().parents[1]
TARGETS = (
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
)


def output(command):
    return subprocess.check_output(command, cwd=ROOT, text=True).strip()


def cargo_release(target):
    subprocess.run(["cargo", "build", "--release", "--locked", "--target", target], cwd=ROOT, check=True)
    return json.loads(output([
        "cargo", "metadata", "--locked", "--offline", "--format-version", "1",
        "--filter-platform", target,
    ]))


def write_notices(metadata, destination):
    root = metadata["resolve"]["root"]
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    selected = set()
    pending = [root]
    while pending:
        package_id = pending.pop()
        if package_id in selected:
            continue
        selected.add(package_id)
        pending.extend(dep["pkg"] for dep in nodes[package_id]["deps"]
                       if any(kind["kind"] != "dev" for kind in dep["dep_kinds"]))

    notices = ["# Third-party notices", "", "Dependencies resolved for this target from Cargo.lock.", ""]
    bundled = destination / "licenses"
    for package in sorted(metadata["packages"], key=lambda package: (package["name"], package["version"])):
        if package["id"] not in selected or package["id"] == root:
            continue
        crate = Path(package["manifest_path"]).parent
        label = f'{package["name"]}-{package["version"]}'
        paths = [item for item in crate.iterdir() if item.is_file() and item.name.upper().startswith(
            ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE")
        )]
        if package["license_file"]:
            paths.append(crate / package["license_file"])
        if package["name"] == "two-face":
            # The bundled grammars have separate licenses in upstream generated/acknowledgements_full.md.
            paths.append(ROOT / "scripts/licenses" / f"{label}-syntaxes.md")
        if label in ("objc2-0.6.5", "objc2-encode-4.1.0", "objc2-foundation-0.3.2"):
            # These crates ship their MIT notice only in the shared upstream repository.
            paths.append(ROOT / "scripts/licenses/objc2-LICENSE.md")
        if package["name"] == "onig_sys":
            paths.append(crate / "oniguruma/COPYING")
        if not paths:
            raise RuntimeError(f"No license text found for {label}")
        for path in sorted(set(paths)):
            copy = bundled / label / path.name
            copy.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, copy)
        declaration = package["license"] or "See bundled license file"
        notices.append(f"- {label} · {declaration} · [license files](licenses/{label}/)")

    rustdoc = Path(output(["rustc", "--print", "sysroot"])) / "share/doc/rust"
    copyright = rustdoc / "COPYRIGHT-library.html"
    if copyright.is_file():
        standard_library = bundled / "rust"
        shutil.copytree(rustdoc / "licenses", standard_library / "licenses")
        shutil.copyfile(copyright, standard_library / copyright.name)
        notices.extend(("", "[Rust standard library notices](licenses/rust/COPYRIGHT-library.html)."))
    else:
        notices.extend(("", "Builds use the Rust standard library. "
                        "[Rust standard library notices](https://doc.rust-lang.org/COPYRIGHT-library.html)."))
    (destination / "THIRD_PARTY.md").write_text("\n".join(notices) + "\n", encoding="utf-8")


def minimum_runtime(binary, target):
    if target.endswith("-darwin"):
        for command in output(["otool", "-l", str(binary)]).split("Load command "):
            if "LC_BUILD_VERSION" in command or "LC_VERSION_MIN_MACOSX" in command:
                match = re.search(r"(?m)^\s*(?:minos|version)\s+(\d+(?:\.\d+)+)", command)
                if match:
                    return {"macos": match.group(1)}
        raise RuntimeError("Missing minimum OS in Mach-O load commands")
    versions = re.findall(r"\bGLIBC_(\d+(?:\.\d+)+)\b", output(["readelf", "--version-info", str(binary)]))
    if not versions:
        raise RuntimeError("Missing glibc symbol versions in ELF binary")
    return {"glibc": max(versions, key=lambda value: tuple(map(int, value.split("."))))}


def git_source():
    try:
        return {
            "commit": output(["git", "rev-parse", "HEAD"]),
            "dirty": bool(output(["git", "status", "--porcelain"])),
        }
    except (OSError, subprocess.CalledProcessError):
        return None


def write_archive(package, destination):
    with destination.open("wb") as stream, gzip.GzipFile(fileobj=stream, mode="wb", mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w") as archive:
            for path in sorted(package.rglob("*")):
                if path.is_dir():
                    continue
                name = path.relative_to(package.parent).as_posix()
                entry = archive.gettarinfo(str(path), arcname=name)
                entry.uid = entry.gid = entry.mtime = 0
                entry.uname = entry.gname = ""
                executable = path.relative_to(package).as_posix() in {
                    "bin/farma", "share/farma/plugins/delimited/preview.py",
                    "share/farma/plugins/search-results/panel.sh",
                }
                entry.mode = 0o755 if executable else 0o644
                with path.open("rb") as content:
                    archive.addfile(entry, content)


def notarize(binary, profile):
    # Apple accepts a ZIP submission. Distribute the very same signed Mach-O in the tarball.
    with tempfile.TemporaryDirectory(dir=binary.parent) as work:
        submission = Path(work) / "farma.zip"
        with zipfile.ZipFile(submission, "w", compression=zipfile.ZIP_DEFLATED) as contents:
            contents.write(binary, arcname=binary.name)
        result = json.loads(output(["xcrun", "notarytool", "submit", str(submission),
                                    "--keychain-profile", profile, "--wait", "--output-format", "json"]))
    if result.get("status") != "Accepted" or not result.get("id"):
        raise RuntimeError(f"Apple notarization {result.get('id', 'unknown')}: {result.get('status', 'unknown')}")
    return result["id"]


def package(args):
    compiler = output(["rustc", "-vV"])
    target = args.target or re.search(r"(?m)^host: (\S+)", compiler)[1]
    if target not in TARGETS:
        raise RuntimeError(f"Unsupported package target {target}")
    if args.sign_identity is not None and not target.endswith("-darwin"):
        raise RuntimeError("Code signing is available for macOS packages")
    if args.notary_profile is not None and (not args.notary_profile or args.sign_identity in (None, "", "-")):
        raise RuntimeError("--notary-profile requires a keychain profile and a Developer ID Application signing identity")

    source_revision = git_source()
    metadata = cargo_release(target)
    manifest = next(package for package in metadata["packages"] if package["id"] == metadata["resolve"]["root"])
    name = f'farma-{manifest["version"]}-{target}'
    destination = args.output.resolve()
    destination.mkdir(parents=True, exist_ok=True)
    archive = destination / f"{name}.tar.gz"
    with tempfile.TemporaryDirectory(dir=destination) as work:
        package_dir = Path(work) / name
        binary = package_dir / "bin/farma"
        binary.parent.mkdir(parents=True)
        shutil.copy2(Path(metadata["target_directory"]) / target / "release/farma", binary)
        signed = None
        submission_id = None
        if args.sign_identity is not None:
            options = [] if args.sign_identity == "-" else ["--options", "runtime", "--timestamp"]
            subprocess.run(["codesign", "--force", *options, "--sign", args.sign_identity, binary], check=True)
            subprocess.run(["codesign", "--verify", "--strict", binary], check=True)
            signed = "ad-hoc" if args.sign_identity == "-" else "identity"
            if args.notary_profile:
                submission_id = notarize(binary, args.notary_profile)
        docs = ROOT / "docs"
        for package, program in (("delimited", "preview.py"), ("search-results", "panel.sh")):
            plugin = package_dir / "share/farma/plugins" / package
            plugin.mkdir(parents=True)
            for name in ("plugin.toml", program):
                shutil.copyfile(ROOT / "examples/plugins" / package / name, plugin / name)
        documents = (*sorted(docs.glob("*.md")), *sorted((docs / "screenshots").glob("*.png")),
                     *sorted((docs / "agent-runs" / "example").glob("*")))
        for source in (ROOT / "README.md", ROOT / "CHANGELOG.md", ROOT / "LICENSE", ROOT / "config/farma.toml", *documents):
            destination = package_dir / source.relative_to(ROOT)
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, destination)
        write_notices(metadata, package_dir)
        info = {
            "version": manifest["version"],
            "target": target,
            "source": source_revision,
            "compiler": compiler,
            "minimum_runtime": minimum_runtime(binary, target),
            "macos_signature": signed,
            "macos_notarization_id": submission_id,
        }
        (package_dir / "build.json").write_text(json.dumps(info, indent=2) + "\n", encoding="utf-8")
        staged = Path(work) / archive.name
        write_archive(package_dir, staged)
        staged.replace(archive)
    with archive.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    checksum = archive.with_suffix(archive.suffix + ".sha256")
    checksum.write_text(f"{digest}  {archive.name}\n", encoding="ascii")
    print(archive.resolve())
    print(checksum.resolve())
    print(json.dumps(info["minimum_runtime"], sort_keys=True))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "target/dist")
    parser.add_argument("--target", choices=TARGETS)
    parser.add_argument("--sign-identity", help="macOS signing identity or - for an ad-hoc signature")
    parser.add_argument("--notary-profile", help="notarytool keychain profile for Developer ID signing and notarization")
    package(parser.parse_args())

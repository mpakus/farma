"""Exercise rich Quick View and writable ZIPs using real terminal input."""

import argparse
import io
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tarfile
import tempfile
import time
import zipfile
import zlib

from pty_smoke import DOWN, F5, HOME, INSERT, launch

CTRL_Q = b"\x11"
ENTER = b"\r"
ESC = b"\x1b"
BACKSPACE = b"\x7f"
F8 = b"\x1b[19~"
TOOL_ENV = {"NO_COLOR": "", "COLORTERM": "truecolor"}
DIMENSIONS = "16 × 12"
QUICK_TITLE = " Quick view "
NAME_FIELD = "New name"
HELPERS = ("ffmpeg", "ffprobe", "pdfinfo", "pdftoppm", "pdftotext")


def panes(root):
    left, right = root / "left", root / "right"
    left.mkdir(parents=True)
    right.mkdir()
    return left, right


def png():
    def chunk(kind, data):
        return (
            struct.pack(">I", len(data))
            + kind + data
            + struct.pack(">I", zlib.crc32(kind + data))
        )

    width, height = 16, 12
    rows = (b"\0" + bytes([240, 10, 80]) * width) * (height // 2)
    rows += (b"\0" + bytes([10, 130, 200]) * width) * (height // 2)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">2I5B", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(rows))
        + chunk(b"IEND", b"")
    )


def pdf():
    def contents(line):
        stream = b"BT /F1 12 Tf 12 70 Td (" + line + b") Tj ET"
        return f"<< /Length {len(stream)} >>\nstream\n".encode() + stream + b"\nendstream"

    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 180 100] /Resources "
        b"<< /Font << /F1 5 0 R >> >> /Contents 6 0 R >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 180 100] /Resources "
        b"<< /Font << /F1 5 0 R >> >> /Contents 7 0 R >>",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        contents(b"PDF first page marker"),
        contents(b"PDF second page marker"),
    ]
    output = bytearray(b"%PDF-1.4\n")
    locations = []
    for index, obj in enumerate(objects, 1):
        locations.append(len(output))
        output.extend(f"{index} 0 obj\n".encode() + obj + b"\nendobj\n")
    crossref = len(output)
    output.extend(f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode())
    for location in locations:
        output.extend(f"{location:010} 00000 n \n".encode())
    output.extend(
        f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n"
        f"{crossref}\n%%EOF\n".encode()
    )
    return output


def office(left):
    with zipfile.ZipFile(left / "d-office.docx", "w", zipfile.ZIP_DEFLATED) as file:
        file.writestr(
            "[Content_Types].xml",
            '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
            '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
            "</Types>",
        )
        file.writestr(
            "_rels/.rels",
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
            "</Relationships>",
        )
        file.writestr(
            "word/document.xml",
            '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
            '<w:body><w:p><w:r><w:t xml:space="preserve">DOCX first </w:t></w:r>'
            "<w:r><w:t>&amp; second run</w:t></w:r></w:p>"
            "<w:p><w:r><w:t>DOCX second paragraph</w:t></w:r></w:p></w:body></w:document>",
        )
    with zipfile.ZipFile(left / "e-office.odt", "w", zipfile.ZIP_DEFLATED) as file:
        file.writestr("mimetype", "application/vnd.oasis.opendocument.text", zipfile.ZIP_STORED)
        file.writestr(
            "META-INF/manifest.xml",
            '<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2">'
            '<manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/>'
            '<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>'
            "</manifest:manifest>",
        )
        file.writestr(
            "content.xml",
            '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" '
            'xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2">'
            "<office:body><office:text><text:p>ODT first &amp; complete paragraph</text:p>"
            "<text:p>ODT second paragraph</text:p></office:text></office:body></office:document-content>",
        )


def media_fixtures(left):
    image = left / "a-image.png"
    image.write_bytes(png())
    output_jpeg = left / "b-image.jpg"
    output_mp4 = left / "f-video.mp4"
    ffmpeg = shutil.which("ffmpeg")
    if ffmpeg is None:
        raise RuntimeError("ffmpeg is required to generate the JPEG and MP4 test fixtures")
    command = [ffmpeg, "-nostdin", "-hide_banner", "-loglevel", "error"]
    subprocess.run(
        command + ["-i", image, "-frames:v", "1", "-threads", "1", output_jpeg],
        check=True,
        timeout=20,
    )
    subprocess.run(
        command + [
            "-loop", "1", "-framerate", "4", "-i", image, "-t", "1",
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-threads", "1", output_mp4,
        ],
        check=True,
        timeout=20,
    )
    (left / "c-paper.pdf").write_bytes(pdf())
    office(left)


def previews(binary, root):
    left, right = panes(root)
    media_fixtures(left)
    (right / "passive-marker").touch()
    environment = TOOL_ENV.copy()
    for name in HELPERS:
        executable = shutil.which(name)
        assert executable is not None, f"{name} is required for the preview tests"
        environment[f"FARMA_{name.upper()}"] = str(Path(executable).absolute())
    with launch(binary, left, right, env=environment) as term:
        term.wait_for("passive-marker")
        term.send(HOME + DOWN + CTRL_Q)
        term.wait_for(QUICK_TITLE, absent="passive-marker")
        term.wait_for("PNG image")
        term.wait_for(DIMENSIONS)
        term.wait_for("▀")

        term.send(DOWN)
        term.wait_for("JPEG image", absent="PNG image")
        term.wait_for(DIMENSIONS)
        term.wait_for("▀")

        term.send(DOWN)
        term.wait_for("PDF first page marker", absent="JPEG image")
        term.wait_for("Page 1 of 2")
        term.wait_for("▀")
        term.send(b"]")
        term.wait_for("PDF second page marker", absent="PDF first page marker")
        term.wait_for("Page 2 of 2")
        term.send(b"[")
        term.wait_for("PDF first page marker", absent="PDF second page marker")

        term.send(DOWN)
        term.wait_for("DOCX preview", absent="PDF preview")
        term.wait_for("DOCX first & second run")
        term.wait_for("DOCX second paragraph")
        term.send(DOWN)
        term.wait_for("ODT preview", absent="DOCX preview")
        term.wait_for("ODT first & complete paragraph")
        term.wait_for("ODT second paragraph")
        term.send(DOWN)
        term.wait_for("Video preview", absent="ODT preview")
        term.wait_for("Codec: h264")
        term.wait_for(DIMENSIONS)
        term.wait_for("▀")

        term.send(HOME + DOWN * 5)
        term.wait_for("ODT second paragraph", absent="Video preview")
        term.send(CTRL_Q)
        term.wait_for("passive-marker", absent=QUICK_TITLE)
        term.send(b"\x1b[21~")

    unavailable = {f"FARMA_{name.upper()}": "" for name in HELPERS}
    with launch(binary, left, right, env={**unavailable, "NO_COLOR": "1", "PATH": ""}) as term:
        term.wait_for("passive-marker")
        term.send(HOME + DOWN + CTRL_Q)
        term.wait_for("PNG image", absent="▀")
        term.wait_for(DIMENSIONS, absent="▀")
        term.wait_for("=" * 16, absent="▀")
        term.send(DOWN * 2)
        term.wait_for("pdftotext not installed", absent="▀")
        term.wait_for("pdfinfo not installed", absent="▀")
        term.send(HOME + DOWN * 6)
        term.wait_for("ffprobe not installed", absent="▀")
        term.send(b"\x1b[21~")

    with launch(binary, left, right, env={**environment, "FARMA_PDFTOPPM": "", "FARMA_FFMPEG": ""}) as term:
        term.wait_for("passive-marker")
        term.send(HOME + DOWN * 3 + CTRL_Q)
        term.wait_for("PDF first page marker", absent="▀")
        term.wait_for("pdftoppm not installed", absent="▀")
        term.send(HOME + DOWN * 6)
        term.wait_for("Codec: h264", absent="PDF first page marker")
        term.wait_for("ffmpeg not installed", absent="▀")
        term.send(b"\x1b[21~")


def contents(path):
    with zipfile.ZipFile(path) as file:
        names = file.namelist()
        assert len(names) == len(set(names)), f"Duplicate entries in {path}"
        assert file.testzip() is None, f"CRC validation failed for {path}"
        return {name: file.read(name) for name in names if not name.endswith("/")}


def entry_metadata(path, member):
    with zipfile.ZipFile(path) as file:
        entry = file.getinfo(member)
        return entry.date_time, entry.external_attr, entry.compress_type


def zip_writes(binary, root):
    from pty_smoke import release_series
    create = b"\x1b[1;2P" if release_series(binary) >= (0, 17) else b"\x1b[15;2~"
    left, right = panes(root)
    folder = left / "folder"
    folder.mkdir()
    picture = png()
    (folder / "inside.png").write_bytes(picture)
    (left / "alpha.txt").write_bytes(b"original")
    (left / "beta.txt").write_bytes(b"added")
    file_time = 1_700_000_001
    folder_time = file_time - 3600
    os.utime(left / "alpha.txt", (file_time, file_time))
    os.utime(folder, (folder_time, folder_time))
    archive = right / "snapshot.zip"
    built = {"folder/inside.png": picture, "alpha.txt": b"original"}

    with launch(binary, left, right, env=TOOL_ENV) as term:
        term.wait_for("beta.txt")
        term.send(HOME + DOWN + INSERT + INSERT + create)
        term.wait_for(NAME_FIELD)
        term.send(b"snapshot.zip" + ENTER)
        term.wait_for("ZIP finished", absent=NAME_FIELD)
        assert contents(archive) == built
        for member, seconds in (("alpha.txt", file_time), ("folder/", folder_time)):
            expected = time.localtime(seconds - seconds % 2)[:6]
            actual = entry_metadata(archive, member)[0]
            assert actual == expected, (member, actual, expected)
        original = archive.read_bytes()
        term.send(create)
        term.wait_for(NAME_FIELD)
        term.send(b"snapshot.zip" + ENTER)
        term.wait_for("ZIP already exists", absent=NAME_FIELD)
        assert archive.read_bytes() == original
        term.send(b"\x1b[21~")

    original_metadata = entry_metadata(archive, "folder/inside.png")
    with launch(binary, left, right, env=TOOL_ENV) as term:
        term.wait_for("snapshot.zip")
        term.send(b"\t" + HOME + DOWN + ENTER)
        term.wait_for("ZIP archive")
        term.send(b"\t" + HOME + DOWN * 3 + F5)
        term.wait_for("Update ZIP")
        term.send(ENTER)
        term.wait_for("ZIP finished", absent="Update ZIP")
        built["beta.txt"] = b"added"
        assert contents(archive) == built

        (left / "alpha.txt").write_bytes(b"replaced")
        replacement_time = file_time + 7200
        os.utime(left / "alpha.txt", (replacement_time, replacement_time))
        term.send(HOME + DOWN * 2 + F5)
        term.wait_for("Update ZIP")
        term.send(ESC)
        term.wait_for("alpha.txt", absent="Update ZIP")
        assert contents(archive) == built
        term.send(F5)
        term.wait_for("Update ZIP")
        term.send(ENTER)
        term.wait_for("ZIP finished", absent="Update ZIP")
        built["alpha.txt"] = b"replaced"
        assert entry_metadata(archive, "alpha.txt")[0] == time.localtime(replacement_time - 1)[:6]
        assert contents(archive) == built
        assert entry_metadata(archive, "folder/inside.png") == original_metadata

        term.send(b"\t" + HOME + DOWN + ENTER)
        term.wait_for("inside.png")
        term.send(DOWN + CTRL_Q)
        term.wait_for("PNG image")
        term.wait_for(DIMENSIONS)
        term.wait_for("▀")
        term.send(CTRL_Q)
        term.wait_for("beta.txt", absent=QUICK_TITLE)
        term.send(BACKSPACE + F8)
        term.wait_for("Delete from ZIP")
        term.send(ESC)
        term.wait_for("folder", absent="Delete from ZIP")
        assert contents(archive) == built
        term.send(F8)
        term.wait_for("Delete from ZIP")
        term.send(b"y")
        term.wait_for("ZIP finished", absent="Delete from ZIP")
        del built["folder/inside.png"]
        assert contents(archive) == built
        term.send(b"\x1b[21~")


def tar_remains_read_only(binary, root):
    left, right = panes(root)
    path = left / "read-only.tar"
    data = b"keep this entry"
    with tarfile.open(path, "w") as archive:
        member = tarfile.TarInfo("member.txt")
        member.size = len(data)
        archive.addfile(member, io.BytesIO(data))
    before = path.read_bytes()
    with launch(binary, left, right) as term:
        term.wait_for("read-only.tar")
        term.send(HOME + DOWN + ENTER)
        term.wait_for("Read-only archive")
        term.send(DOWN + F8)
        term.wait_for("The archive is read-only.")
        assert path.read_bytes() == before
        term.send(b"\x1b[21~")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", type=Path, default=Path("target/debug/farma"))
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="farma-pty-rich-") as directory:
        root = Path(directory)
        previews(binary, root / "previews")
        print("Image pixels, both PDF pages, DOCX/ODT text, video poster and no-helper fallbacks passed.")
        zip_writes(binary, root / "zip")
        tar_remains_read_only(binary, root / "tar")
        print("ZIP create, add, replace, cancellation, archive previews and delete passed independent CRC/entry checks.")

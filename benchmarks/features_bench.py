"""Measure the editor and rich Quick View at their visible PTY boundaries."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import shutil
import statistics
import subprocess
import tempfile
import threading
import time
import zipfile

from pty_bench import (
    DOWN, END, HEIGHT, HOME, MIB, WIDTH, Terminal, command_output, comparison, isolated_profile,
    monotonic_ms, quantile, sha256,
)


UP, F4, F2 = b"\x1b[A", b"\x1bOS", b"\x1bOQ"
CTRL_Q, CTRL_N, ESC, BACKSPACE = b"\x11", b"\x0e", b"\x1b", b"\x7f"
FIRST_FUNCTION = "pub fn benchmark_open"
ECHO = "BENCH_ECHO="
SAMPLE_INTERVAL = 0.02
PREVIEWS = [
    ("left-000000.jpg", ("JPEG image", "4000 × 3000", "▀")),
    ("left-000001.pdf", ("PDF preview", "Page 1 of 20", "PDF fixture page 1 marker", "▀")),
    ("left-000002.docx", ("DOCX preview", "DOCX fixture first paragraph", "DOCX fixture last paragraph")),
    ("left-000003.odt", ("ODT preview", "ODT fixture first paragraph", "ODT fixture last paragraph")),
    ("left-000004.mp4", ("Video preview", "Codec: h264", "1920 × 1080", "Duration: 2.0 s", "Position: 0.000 s", "▀")),
]
TOOLS = ("ffmpeg", "ffprobe", "pdfinfo", "pdftoppm", "pdftotext")


def panels(root):
    left, right = root / "left", root / "right"
    left.mkdir(parents=True)
    right.mkdir()
    (right / "right-000000.txt").touch()
    return left, right


def editor_fixture(root):
    left, right = panels(root)
    data = bytearray((FIRST_FUNCTION + "() {}\n// " + ECHO + "x\n").encode())
    index = 0
    while True:
        line = f"pub fn fixture_{index:05}() -> u32 {{ let _s = \"café déjà vu\"; 0x{index:05x} + 1 }}\n".encode()
        if len(data) + len(line) > 2 * MIB - 3:
            break
        data.extend(line)
        index += 1
    data.extend(b"//" + b" " * (2 * MIB - len(data) - 3) + b"\n")
    source = left / "left-000000.rs"
    source.write_bytes(data)
    return (left, right), source


def pdf_fixture(path):
    pages = 20
    kids = " ".join(f"{4 + index * 2} 0 R" for index in range(pages))
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        f"<< /Type /Pages /Count {pages} /Kids [{kids}] >>".encode(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]
    for index in range(pages):
        page = (f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
                f"/Resources << /Font << /F1 3 0 R >> >> /Contents {5 + index * 2} 0 R >>")
        lines = [f"PDF fixture page {index + 1} marker"] + [
            f"Paragraph {line:02d}. A representative page of text for terminal preview timing."
            for line in range(1, 30)
        ]
        contents = f"BT /F1 12 Tf 50 740 Td 22 TL ({lines[0]}) Tj "
        contents += "".join(f"T* ({line}) Tj " for line in lines[1:])
        contents = (contents + "ET").encode()
        objects.extend([page.encode(), f"<< /Length {len(contents)} >>\nstream\n".encode()
                        + contents + b"\nendstream"])
    data = bytearray(b"%PDF-1.4\n")
    offsets = []
    for index, obj in enumerate(objects, 1):
        offsets.append(len(data))
        data.extend(f"{index} 0 obj\n".encode() + obj + b"\nendobj\n")
    xref = len(data)
    data.extend(f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode())
    data.extend("".join(f"{offset:010} 00000 n \n" for offset in offsets).encode())
    data.extend(f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode())
    path.write_bytes(data)


def docx_fixture(path):
    paragraphs = ["DOCX fixture first paragraph", "DOCX fixture last paragraph"]
    body = "".join(f"<w:p><w:r><w:t>{paragraph}</w:t></w:r></w:p>" for paragraph in paragraphs)
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, xml in {
            "[Content_Types].xml": (
                '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                '<Override PartName="/word/document.xml" '
                'ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
                "</Types>"),
            "_rels/.rels": (
                '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                '<Relationship Id="rId1" Target="word/document.xml" '
                'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument"/>'
                "</Relationships>"),
            "word/document.xml": (
                '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
                f"<w:body>{body}</w:body></w:document>"),
        }.items():
            info = zipfile.ZipInfo(name)
            info.compress_type = zipfile.ZIP_DEFLATED
            archive.writestr(info, xml)


def odt_fixture(path):
    with zipfile.ZipFile(path, "w") as archive:
        archive.writestr(zipfile.ZipInfo("mimetype"), "application/vnd.oasis.opendocument.text")
        archive.writestr(
            zipfile.ZipInfo("META-INF/manifest.xml"),
            '<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">'
            '<manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/>'
            '<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>'
            "</manifest:manifest>",
        )
        archive.writestr(
            zipfile.ZipInfo("content.xml"),
            '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" '
            'xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">'
            "<office:body><office:text><text:p>ODT fixture first paragraph</text:p>"
            "<text:p>ODT fixture last paragraph</text:p></office:text></office:body>"
            "</office:document-content>",
        )


def preview_fixtures(root, ffmpeg):
    left, right = panels(root)
    common = [ffmpeg, "-nostdin", "-hide_banner", "-loglevel", "error", "-fflags", "+bitexact",
              "-f", "lavfi", "-i"]
    subprocess.run(common + ["testsrc2=size=4000x3000", "-frames:v", "1", "-q:v", "3", "-threads", "1",
                             left / PREVIEWS[0][0]], check=True, timeout=30)
    pdf_fixture(left / PREVIEWS[1][0])
    docx_fixture(left / PREVIEWS[2][0])
    odt_fixture(left / PREVIEWS[3][0])
    subprocess.run(common + ["testsrc2=size=1920x1080:rate=24", "-t", "2", "-c:v", "libx264",
                             "-threads", "1", "-pix_fmt", "yuv420p", "-flags:v", "+bitexact",
                             left / PREVIEWS[4][0]], check=True, timeout=30)
    return left, right


def processes():
    result = subprocess.check_output(["ps", "-axo", "pid=,ppid=,rss=,comm="], text=True)
    table = {}
    for line in result.splitlines():
        pid, parent, rss, *command = line.split(maxsplit=3)
        table[int(pid)] = (int(parent), int(rss), " ".join(command))
    return table


def descendants(table, parent_pid):
    family = {parent_pid}
    while (children := {pid for pid, (parent, _, _) in table.items() if parent in family} - family):
        family.update(children)
    return family - {parent_pid}


class TreeSamples:
    def __init__(self, pid):
        self.pid = pid
        self.trace = []
        self.helpers = {}
        self.started = time.perf_counter_ns()
        self.stop = threading.Event()
        self.error = None
        self.worker = threading.Thread(target=self.sample, daemon=True)

    def __enter__(self):
        self.worker.start()
        return self

    def __exit__(self, exception, *_):
        self.stop.set()
        self.worker.join()
        if exception is None and self.error is not None:
            raise self.error

    def sample(self):
        try:
            self.collect()
        except Exception as error:
            self.error = error

    def collect(self):
        while not self.stop.is_set():
            table = processes()
            if self.pid not in table:
                return
            host = table[self.pid][1]
            now = monotonic_ms(self.started)
            helpers = {pid: table[pid][1] for pid in descendants(table, self.pid)}
            for pid, rss in helpers.items():
                detail = self.helpers.setdefault(pid, {"command": table[pid][2], "first_seen_ms": now,
                                                       "peak_kib": 0})
                detail["last_seen_ms"] = now
                detail["peak_kib"] = max(detail["peak_kib"], rss)
            self.trace.append([now, host, sum(helpers.values())])
            self.stop.wait(SAMPLE_INTERVAL)

    def result(self):
        return {
            "host_peak_kib": max(host for _, host, _ in self.trace),
            "helpers_peak_kib": max(helpers for _, _, helpers in self.trace),
            "combined_peak_kib": max(host + helpers for _, host, helpers in self.trace),
            "samples": self.trace,
            "helpers": self.helpers,
        }


def terminal(program, profile, env, directories, colorer=None):
    left, right = directories
    argv = [program, left, right] if colorer is None else [
        program, "--tty", "--nodetect", "--mortal", "-m", "-u", profile / "far2l",
        f"-set:System.PersonalPluginsPath={colorer}", "-set:Language.Main=English",
        "-set:Screen.Clock=0", "-set:Confirm.Exit=0",
        "-set:Editor.SaveEditorPos=0", "-cd", left, "-cd", right,
    ]
    return Terminal(argv, env, left)


def colored(term):
    for index, line in enumerate(term.screen.display):
        start = line.find(FIRST_FUNCTION)
        if start != -1:
            cells = term.screen.buffer[index]
            return cells[start].fg != cells[start + len(FIRST_FUNCTION) - 1].fg
    return False


def editor_trial(program, profile, env, directories, key_count, colorer):
    with terminal(program, profile, env, directories, colorer) as term:
        term.wait("editor fixture panels", lambda: term.panels_ready(viewer=True))
        term.send(HOME + DOWN)
        term.read(0.05)
        with TreeSamples(term.child.pid) as memory:
            started = time.perf_counter_ns()
            term.send(F4)
            term.wait("syntax colors on the visible Rust keyword", lambda: colored(term))
            first_color = monotonic_ms(started)
            term.send(DOWN + END)
            term.wait("initial editor echo row", lambda: editor_echo(term, "x"))
            echoes = []
            for index in range(key_count):
                delete = index % 2 == 0
                started = time.perf_counter_ns()
                term.send(BACKSPACE if delete else b"x")
                term.wait("expected editor echo", lambda: editor_echo(term, "" if delete else "x"))
                echoes.append(monotonic_ms(started))
            settle = time.monotonic() + 0.20
            while (delay := settle - time.monotonic()) > 0:
                term.read(delay)
        term.send(F2)
        term.read(0.05)
        term.send(ESC)
        term.wait("panels after the editor closes", lambda: term.panels_ready(viewer=True))
    return {"first_color_ms": first_color, "key_echo_ms": echoes, **memory.result()}


def editor_echo(term, suffix):
    return any(row.removesuffix("│").rstrip().endswith(ECHO + suffix) for row in term.screen.display)


def preview_state(term, index):
    rows = [row[WIDTH // 2:] for row in term.screen.display]
    content = "\n".join(rows)
    name, marker = PREVIEWS[index]
    selected = name in rows[2] and " Quick view " in rows[1]
    ready = selected and all(part in content for part in marker)
    stale = selected and any(parts[0] in content for old, (_, parts) in enumerate(PREVIEWS)
                             if old != index)
    return selected, ready, stale


def preview_trial(program, profile, env, directories, repetition):
    with terminal(program, profile, env, directories) as term:
        term.wait("preview fixtures ready", lambda: term.panels_ready(viewer=True))
        result = {}
        for index in [(repetition + step) % len(PREVIEWS) for step in range(len(PREVIEWS))]:
            term.send(HOME + DOWN * (index + 1))
            term.read(0.05)
            with TreeSamples(term.child.pid) as memory:
                started = time.perf_counter_ns()
                term.send(CTRL_Q)
                term.wait(PREVIEWS[index][0], lambda: preview_state(term, index)[1])
                latency = monotonic_ms(started)
                term.read(0.04)
            term.send(CTRL_Q)
            term.wait("right panel restored", lambda: term.panels_ready(viewer=True))
            result[PREVIEWS[index][0]] = {"first_correct_ms": latency, **memory.result()}
    return result


def preview_stress(program, profile, env, directories, changes):
    with terminal(program, profile, env, directories) as term:
        term.wait("preview stress fixtures ready", lambda: term.panels_ready(viewer=True))
        index, direction = 0, 1
        stale, completed, change_latencies = [], 0, []
        term.send(HOME + DOWN + CTRL_Q)
        term.wait("initial preview", lambda: preview_state(term, index)[1])
        with TreeSamples(term.child.pid) as memory:
            for change in range(changes):
                index += direction
                started = time.perf_counter_ns()
                term.send(DOWN if direction == 1 else UP)
                if index in (0, len(PREVIEWS) - 1):
                    direction *= -1
                term.wait("new preview title", lambda: preview_state(term, index)[0])
                change_latencies.append(monotonic_ms(started))
                saw_stale = saw_ready = False
                until = started / 1e9 + 0.075
                while True:
                    _, ready, wrong = preview_state(term, index)
                    saw_stale |= wrong
                    saw_ready |= ready
                    delay = until - time.perf_counter()
                    if delay <= 0:
                        break
                    term.read(delay)
                if saw_stale:
                    stale.append(change + 1)
                completed += saw_ready
            term.wait("correct final preview", lambda: preview_state(term, index)[1])
            index += direction
            term.send(DOWN if direction == 1 else UP)
            term.wait("new title before close", lambda: preview_state(term, index)[0])
            for _ in range(4):
                term.read(0.02)
            started = time.perf_counter_ns()
            term.send(CTRL_Q)
            term.wait("preview closed", lambda: term.panels_ready(viewer=True))
            temp = Path(env["TMPDIR"])
            deadline = time.monotonic() + 3
            while True:
                table = processes()
                live = descendants(table, term.child.pid)
                live.update(pid for pid, helper in memory.helpers.copy().items()
                            if pid in table and table[pid][2] == helper["command"])
                remaining = sorted(path.name for path in temp.iterdir())
                if (not live and not remaining) or time.monotonic() >= deadline:
                    break
                term.read(0.02)
            cleanup = monotonic_ms(started) if not live and not remaining else None
        live_at_close = {pid: table[pid][2] for pid in sorted(live)}
    orphan_pids = sorted(memory.helpers.keys() & processes().keys())
    return {
        "selection_changes": changes, "selection_to_title_ms": change_latencies,
        "selection_interval_target_ms": 75, "stale_changes": stale,
        "correct_before_next_selection": completed, "orphan_pids": orphan_pids,
        "helpers_after_close": live_at_close, "scratch_after_close": remaining,
        "scratch_after_exit": sorted(path.name for path in temp.iterdir()),
        "close_to_cleanup_ms": cleanup, **memory.result(),
    }


def lsp_trial(program, profile, env, directories, source):
    with terminal(program, profile, env, directories) as term:
        fixture_visible = lambda: term.shows(source.name) and term.shows("right-000000")
        term.wait("LSP fixture panels", fixture_visible)
        term.send(HOME + DOWN)
        term.read(0.05)
        term.send(F4)
        term.wait("LSP input line", lambda: term.shows("item.unique_language_f"))
        pid = term.child.pid
        latency = None
        with TreeSamples(pid) as memory:
            term.send(DOWN + END)
            started = time.perf_counter_ns()
            for attempt in range(1, 4):
                term.send(CTRL_N)
                term.wait("LSP query answered", lambda: term.shows("LSP completion") or
                          (term.shows("LSP returned no suggestions") and term.shows("═ Completion ")),
                          timeout=20)
                if term.shows("LSP completion"):
                    term.wait("completed field", lambda: term.shows("unique_language_field"))
                    latency = monotonic_ms(started)
                    term.send(b"\r")
                    term.wait("completed field after acceptance",
                              lambda: term.shows("item.unique_language_field"))
                    break
                term.send(ESC)
                term.wait("fallback box dismissed", lambda: not term.shows("═ Completion "))
                term.read(0.25)
        term.send(ESC)
        if latency is not None:
            term.wait("discard prompt", lambda: term.shows("Unsaved changes"))
            term.send(b"n")
        term.wait("LSP fixture panels restored", fixture_visible)
    server_peak = max((helper["peak_kib"] for helper in memory.helpers.values()
                       if Path(helper["command"]).name == "rust-analyzer"), default=0)
    return {"first_completion_ms": latency, "completion_requests": attempt,
            "server_peak_kib": server_peak, **memory.result()}


def describe(samples):
    return {"median": statistics.median(samples), "p95": quantile(samples, .95),
            "p99": quantile(samples, .99), "maximum": max(samples)}


def metrics(trials, fields):
    return {field: describe([trial[field] for trial in trials]) for field in fields}


def fixture_details(files):
    return {file.name: {"bytes": file.stat().st_size, "sha256": sha256(file)} for file in files}


def tool_version(name, executable):
    output = subprocess.check_output(
        [executable, "-version" if name.startswith("ff") else "-v"],
        text=True, stderr=subprocess.STDOUT,
    )
    return output.splitlines()[:1]


def run(args, root):
    memory_fields = ("host_peak_kib", "helpers_peak_kib", "combined_peak_kib")
    if "editor" in args.workloads:
        profile = root / "editor-profile"
        env = isolated_profile(profile)
        directories, source = editor_fixture(root / "editor")
        original = source.read_bytes()
        keys = 2 * math.ceil(args.key_samples / (2 * args.trials))
        pairs = []
        for attempt in range(-2, args.trials):
            order = ["farma", "far2l"] if attempt % 2 == 0 else ["far2l", "farma"]
            if not args.colorer:
                order = ["farma"]
            pair = {"order": order}
            for app in order:
                pair[app] = editor_trial(getattr(args, app), profile, env, directories, keys,
                                         args.colorer if app == "far2l" else None)
                if source.read_bytes() != original:
                    raise RuntimeError("the editor trial changed fixture bytes")
            if attempt >= 0:
                pairs.append(pair)
                print(f"editor {len(pairs)}/{args.trials}", flush=True)
        summary = {}
        for app in pairs[0]["order"]:
            trials = [pair[app] for pair in pairs]
            summary[app] = metrics(trials, ("first_color_ms", *memory_fields))
            echo = [value for trial in trials for value in trial["key_echo_ms"]]
            summary[app]["key_echo_ms"] = {"count": len(echo), **describe(echo)}
        yield "editor", {
            "fixture": fixture_details([source]), "summary": summary, "trials": pairs,
            "comparison": {field: comparison(pairs, field)
                           for field in ("first_color_ms", "combined_peak_kib")} if args.colorer else None,
        }
    if "preview" in args.workloads:
        profile = root / "preview-profile"
        env = isolated_profile(profile)
        tools = {name: shutil.which(name) for name in TOOLS}
        if not all(tools.values()):
            raise RuntimeError(f"preview requires executables on PATH: {tools}")
        env.update({f"FARMA_{name.upper()}": executable for name, executable in tools.items()})
        directories = preview_fixtures(root / "preview", tools["ffmpeg"])
        trials = []
        for attempt in range(-2, args.trials):
            trial = preview_trial(args.farma, profile, env, directories, attempt)
            if attempt >= 0:
                trials.append(trial)
                print(f"preview {len(trials)}/{args.trials}", flush=True)
        yield "preview", {
            "fixture": fixture_details([directories[0] / name for name, _ in PREVIEWS]),
            "tool_versions": {name: tool_version(name, executable) for name, executable in tools.items()},
            "video_poster_seconds": 0.0,
            "summary": {name: metrics([trial[name] for trial in trials],
                                      ("first_correct_ms", *memory_fields)) for name, _ in PREVIEWS},
            "stress": preview_stress(args.farma, profile, env, directories, args.changes),
            "trials": trials,
        }
    if "lsp" in args.workloads:
        profile = root / "lsp-profile"
        env = isolated_profile(profile)
        if not args.rust_analyzer:
            raise RuntimeError("--rust-analyzer is required for the lsp workload")
        project = root / "lsp" / "left"
        directories = panels(root / "lsp")
        (project / "Cargo.toml").write_text(
            '[package]\nname = "farma-benchmark"\nversion = "0.1.0"\nedition = "2024"\n')
        (project / "src").mkdir()
        directories = (project / "src", directories[1])
        source = directories[0] / "main.rs"
        source.write_text(
            'struct Item { unique_language_field: i32 }\n'
            'fn example(item: Item) { let _ = "café"; item.unique_language_f\n}\nfn main() {}\n')
        runtime_path = os.environ.get("PATH", os.defpath)
        toolchain = args.rust_analyzer.parent
        if (toolchain / "cargo").is_file():
            runtime_path = f"{toolchain}{os.pathsep}{runtime_path}"
        env.update({
            "FARMA_LSP": str(args.rust_analyzer), "FARMA_LSP_ARGS": "[]", "PATH": runtime_path,
            "RUSTUP_HOME": os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup")),
            "CARGO_HOME": os.environ.get("CARGO_HOME", str(Path.home() / ".cargo")),
        })
        trials = [lsp_trial(args.farma, profile, env, directories, source) for _ in range(args.lsp_trials)]
        completed = [trial["first_completion_ms"] for trial in trials
                     if trial["first_completion_ms"] is not None]
        cargo = shutil.which("cargo", path=runtime_path)
        yield "lsp", {
            "fixture": fixture_details([source]),
            "server_version": command_output(args.rust_analyzer, "--version"),
            "cargo_version": command_output(cargo, "--version") if cargo else None,
            "summary": {"completions": len(completed), "trials": len(trials),
                        "first_completion_ms": describe(completed) if completed else None,
                        **metrics(trials, ("server_peak_kib", *memory_fields))},
            "trials": trials,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--farma", type=Path, required=True)
    parser.add_argument("--far2l", type=Path)
    parser.add_argument("--colorer", type=Path, help="directory containing the installed Colorer plugin")
    parser.add_argument("--rust-analyzer", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--environment", required=True)
    parser.add_argument("--trials", type=int, default=30)
    parser.add_argument("--key-samples", type=int, default=500)
    parser.add_argument("--lsp-trials", type=int, default=5)
    parser.add_argument("--changes", type=int, default=102)
    parser.add_argument("--workloads", nargs="+", choices=("editor", "preview", "lsp"),
                        default=["editor", "preview"])
    args = parser.parse_args()
    if min(args.trials, args.lsp_trials, args.changes, args.key_samples) < 1:
        parser.error("positive trial, key, and stress-selection counts are required")
    if bool(args.far2l) != bool(args.colorer):
        parser.error("--far2l and --colorer must be supplied together")
    for name in ("farma", "far2l", "colorer", "rust_analyzer"):
        if path := getattr(args, name):
            setattr(args, name, path.resolve(strict=True))
    result = {
        "environment": args.environment, "platform": platform.platform(),
        "pty": {"width": WIDTH, "height": HEIGHT, "term": "xterm-256color"},
        "cache_state": "warm filesystem and isolated profiles; two unrecorded warmups except LSP",
        "memory_sampling": "ps process-tree RSS (KiB), 20 ms plus collection overhead; short helpers and peaks may be missed",
        "programs": {name: {"sha256": sha256(getattr(args, name))}
                     for name in ("farma", "far2l", "rust_analyzer") if getattr(args, name)},
    }
    if args.colorer:
        result["colorer"] = fixture_details(sorted(args.colorer.rglob("*.far-plug-wide")))
    with tempfile.TemporaryDirectory(prefix="farma-feature-benchmark-") as path:
        for workload, measurements in run(args, Path(path)):
            result[workload] = measurements
            args.output.write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()

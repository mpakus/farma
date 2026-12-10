"""Compare Farma and far2l in a real Unix PTY with known observable endpoints."""

import argparse
import errno
import fcntl
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import random
import re
import select
import signal
import statistics
import struct
import subprocess
import tempfile
import termios
import threading
import time

import pyte


WIDTH, HEIGHT = 120, 40
MIB = 1024 * 1024
DOWN, HOME, END = b"\x1b[B", b"\x1b[H", b"\x1b[F"
F3, F4, F10 = b"\x1bOR", b"\x1bOS", b"\x1b[21~"
PAGE_DOWN = b"\x1b[6~"
SPARSE_SIZE = 4 * 1024 * MIB
SEED = 20261209
FAR2L_PIN = "v_2.9.1 (3591802e656cdc0c835882651a7460732dd471f4)"
WARMUP_PAIRS = 2


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def command_output(*args):
    try:
        return subprocess.check_output(args, text=True, stderr=subprocess.DEVNULL).strip()
    except (OSError, subprocess.CalledProcessError):
        return None


def monotonic_ms(start):
    return round((time.perf_counter_ns() - start) / 1_000_000, 3)


def prepare(root, workloads):
    fixtures = {}
    for kind, left_count, right_count in [("ordinary", 200, 200), ("large", 100_000, 200)]:
        if kind not in workloads:
            continue
        digest = hashlib.sha256()
        rng = random.Random(SEED)
        directories = [root / kind / side for side in ("left", "right")]
        for directory, count in zip(directories, (left_count, right_count)):
            directory.mkdir(parents=True)
            for index in range(count):
                suffix = "" if kind == "ordinary" else "".join(rng.choices("aAbBcCdD", k=6))
                name = filename(directory.name, index, suffix)
                (directory / name).touch()
                digest.update(f"{directory.name}/{name}\t0\n".encode())
        fixtures[kind] = (directories, {
            "left_files": left_count, "right_files": right_count,
            "manifest_sha256": digest.hexdigest(),
            "last_left_prefix": f"left-{left_count - 1:06d}",
        })
    if "viewer" in workloads:
        directories = [root / "viewer" / side for side in ("left", "right")]
        for directory in directories:
            directory.mkdir(parents=True)
        path = directories[0] / "left-000000.txt"
        line = b"0123456789 abcdef\n"
        first = (b"FARMA_BENCH_SPARSE_HEAD\n" + line * 54
                 + b"FARMA_BENCH_SPARSE_PAGED\n" + line * 186)
        last = b"\nFARMA_BENCH_SPARSE_END\n"
        last_offset = SPARSE_SIZE - len(last)
        with path.open("wb") as stream:
            stream.write(first)
            stream.seek(last_offset)
            stream.write(last)
        (directories[1] / "right-000000.txt").touch()
        fixtures["viewer"] = (directories, {
            "size_bytes": path.stat().st_size,
            "allocated_bytes": path.stat().st_blocks * 512,
            "head_sha256": hashlib.sha256(first).hexdigest(),
            "tail_sha256": hashlib.sha256(last).hexdigest(),
            "tail_offset": last_offset,
        })
    return fixtures


def filename(side, index, suffix):
    return f"{side}-{index:06d}{suffix}.txt"


class Terminal:
    def __init__(self, argv, env, cwd):
        self.screen = pyte.Screen(WIDTH, HEIGHT)
        self.stream = pyte.ByteStream(self.screen)
        self.master, slave = os.openpty()
        original = termios.tcgetattr(slave)
        self.original = original
        self.slave = slave
        try:
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", HEIGHT, WIDTH, 0, 0))
            self.started = time.perf_counter_ns()
            self.child = subprocess.Popen(
                argv, stdin=slave, stdout=slave, stderr=slave, env=env, cwd=cwd,
                start_new_session=True,
            )
        except BaseException:
            os.close(slave)
            os.close(self.master)
            raise

    def __enter__(self):
        return self

    def __exit__(self, exc_type, *_):
        try:
            if exc_type is None:
                self.exit()
        finally:
            if self.child.poll() is None:
                try:
                    os.killpg(self.child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                self.child.wait(timeout=5)
            termios.tcsetattr(self.slave, termios.TCSANOW, self.original)
            os.close(self.slave)
            os.close(self.master)

    def read(self, timeout):
        if select.select([self.master], [], [], timeout)[0]:
            try:
                chunk = os.read(self.master, 65536)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
            else:
                self.stream.feed(chunk)

    def send(self, data):
        os.write(self.master, data)

    def wait(self, what, predicate, timeout=15):
        deadline = time.monotonic() + timeout
        while not predicate():
            left = deadline - time.monotonic()
            if left <= 0 or self.child.poll() is not None:
                screen = "\n".join(self.screen.display).rstrip()
                raise RuntimeError(f"{what} not observed for {self.child.args[0]}\n{screen}")
            self.read(min(0.1, left))

    def exit(self):
        self.send(F10)
        deadline = time.monotonic() + 5
        while self.child.poll() is None and time.monotonic() < deadline:
            self.read(0.1)
            if any("Do you want to quit" in row for row in self.screen.display):
                self.send(b"\r")
        if self.child.poll() != 0:
            screen = "\n".join(self.screen.display).rstrip()
            raise RuntimeError(f"clean exit not observed for {self.child.args[0]}\n{screen}")

    def shows(self, item):
        return any(item in row for row in self.screen.display)

    def panels_ready(self, viewer=False):
        indices = (0,) if viewer else (0, 1)
        return all(
            self.shows(f"{side}-{index:06d}") for side in ("left", "right") for index in indices
        )

    def left_cursor_state(self):
        """Capture the marker and terminal styles of the first two file rows."""
        state = []
        for row, line in enumerate(self.screen.display):
            left = line[:WIDTH // 2]
            for file_index in (0, 1):
                start = left.find(f"left-{file_index:06d}")
                if start < 0:
                    continue
                cells = self.screen.buffer[row]
                state.append((row, left[:start], tuple(cells[col] for col in range(start, start + 11))))
        return state


def isolated_profile(base):
    base.mkdir()
    for directory in ("home", "config", "state", "data", "cache", "temp", "farma", "far2l"):
        (base / directory).mkdir()
    (base / "farma" / "config.toml").write_text("remember_panels = false\nquick_view = false\n")
    settings = base / "far2l" / ".config" / "settings"
    settings.mkdir(parents=True)
    (settings / "config.ini").touch()
    (settings / "panel.ini").write_text(
        "[Panel/Left]\nViewMode=2\nSortMode=1\nSortOrder=1\nCaseSensitiveSort=1\n"
        "[Panel/Right]\nViewMode=2\nSortMode=1\nSortOrder=1\nCaseSensitiveSort=1\n"
        "[Panel/ViewModes/Mode2]\nColumns=N\nColumnWidths=0\n"
        "StatusColumns=N\nStatusColumnWidths=0\nAlignExtensions=0\n"
    )
    return {
        "PATH": "/usr/bin:/bin", "HOME": str(base / "home"),
        "TERM": "xterm-256color", "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8",
        "XDG_CONFIG_HOME": str(base / "config"), "XDG_STATE_HOME": str(base / "state"),
        "XDG_DATA_HOME": str(base / "data"), "XDG_CACHE_HOME": str(base / "cache"),
        "FARMA_HOME": str(base / "farma"), "TMPDIR": str(base / "temp"),
    }


def rss_kib(pid):
    tree = subprocess.check_output(["ps", "-axo", "pid=,ppid=,rss="], text=True)
    processes = {child: (parent, rss) for child, parent, rss in
                 (map(int, line.split()) for line in tree.splitlines())}
    if pid not in processes:
        raise RuntimeError("benchmark process exited before RSS sampling")
    included = {pid}
    while True:
        children = {child for child, (parent, _) in processes.items() if parent in included}
        if children <= included:
            return sum(processes[child][1] for child in included)
        included.update(children)


def idle_trace(term, seconds):
    settle_until = time.monotonic() + 0.2
    while (delay := settle_until - time.monotonic()) > 0:
        term.read(delay)
    start = time.perf_counter_ns()
    samples = []
    for sample in range(int(seconds * 2) + 1):
        due = start + sample * 500_000_000
        while (delay := (due - time.perf_counter_ns()) / 1e9) > 0:
            term.read(delay)
        samples.append([monotonic_ms(start), rss_kib(term.child.pid)])
    return samples


class PeakTrace:
    """Observe the whole process tree on separately designated RSS trials."""

    def __init__(self, term):
        self.term = term
        self.samples = []
        self.error = None
        self.stop = threading.Event()
        self.thread = threading.Thread(target=self.sample)

    def sample(self):
        while not self.stop.is_set():
            try:
                self.samples.append([monotonic_ms(self.term.started), rss_kib(self.term.child.pid)])
            except (OSError, RuntimeError, subprocess.SubprocessError) as error:
                self.error = error
                return
            self.stop.wait(0.02)

    def finish(self):
        self.stop.set()
        self.thread.join()
        if self.error is not None:
            raise self.error
        self.samples.append([monotonic_ms(self.term.started), rss_kib(self.term.child.pid)])


def listing_rows(app):
    # Farma has an always-visible menu above its panels. Both builds show a status line.
    return range(3 if app == "farma" else 2, HEIGHT - 5)


def panel_names(term, app):
    result = []
    for row in listing_rows(app):
        cells = term.screen.buffer[row]
        text = "".join(cells[column].data for column in range(1, 32))
        if match := re.search(r"left-\d{6}[aAbBcCdD]{6}\.txt", text):
            result.append(match[0])
    return result


def verify_order(term, app, expected):
    """Page through the actual left viewport and check all names in order."""
    term.send(HOME)
    capacity = len(listing_rows(app))
    end = -1
    viewports = 0
    while end + 1 < len(expected):
        observed = []

        def complete_viewport():
            names = panel_names(term, app)
            if len(names) < (capacity - 1 if end == -1 else capacity):
                return False
            first = int(names[0][5:11])
            last = first + len(names) - 1
            if first > end + 1 or last <= end or names != expected[first : last + 1]:
                return False
            observed[:] = names
            return True

        term.wait(f"complete ordered viewport following fixture index {end}", complete_viewport)
        end = int(observed[-1][5:11])
        viewports += 1
        if end + 1 < len(expected):
            term.send(PAGE_DOWN)
    return {"verified_names": end + 1, "viewports": viewports}


def verify_sparse_offsets(term):
    def has_offset(offset):
        row_start = re.compile(rf"^[ ║│]*0*{offset:X}(?::|  )")
        return any(row_start.match(row) for row in term.screen.display)

    final_row = SPARSE_SIZE - 16
    term.send(F4 + HOME)
    term.wait("hex offset at file start", lambda: has_offset(0))
    term.send(END)
    term.wait("hex offset for final sixteen bytes", lambda: has_offset(final_row))
    return {"first_hex_row_offset": 0, "final_hex_row_offset": final_row,
            "file_size_bytes": SPARSE_SIZE}


def measure_terminal(term, kind, check_offsets=False):
    term.wait("both panel listings", lambda: term.panels_ready(viewer=kind == "viewer"))
    first_listing = monotonic_ms(term.started)
    if kind == "viewer":
        term.send(HOME + DOWN)
        term.read(0.05)
        initial = rss_kib(term.child.pid)
        started = time.perf_counter_ns()
        term.send(F3)
        term.wait("sparse file first page", lambda: term.shows("FARMA_BENCH_SPARSE_HEAD"))
        first_page = monotonic_ms(started)
        term.send(PAGE_DOWN)
        term.wait("sparse file second page", lambda: term.shows("FARMA_BENCH_SPARSE_PAGED"))
        paged = rss_kib(term.child.pid)
        term.send(END)
        term.wait("sparse file tail", lambda: term.shows("FARMA_BENCH_SPARSE_END"))
        final = rss_kib(term.child.pid)
        offsets = verify_sparse_offsets(term) if check_offsets else None
        term.send(b"\x1b")
        term.wait("panels after viewer", lambda: term.panels_ready(viewer=True))
        result = {"first_page_ms": first_page, "before_kib": initial,
                  "after_page_down_kib": paged, "after_eof_kib": final}
        if offsets is not None:
            result["offsets"] = offsets
        return result

    before = term.left_cursor_state()
    sent = time.perf_counter_ns()
    term.send(DOWN)
    term.wait("navigation changed the left-panel cursor",
              lambda: term.panels_ready() and term.left_cursor_state() != before)
    result = {
        "first_listing_ms": first_listing,
        "startup_ms": monotonic_ms(term.started),
        "navigation_ms": monotonic_ms(sent),
    }
    if kind == "large":
        term.send(END)
        term.wait("last sorted fixture entry", lambda: term.shows("left-099999"))
        result["last_entry_verified"] = True
        result["sorted_end_ms"] = monotonic_ms(term.started)
    return result


def trial(program, name, env, profile, directories, kind, trace_seconds, *,
          peak=False, order=None, check_offsets=False):
    left, right = directories
    argv = [program, left, right] if name == "farma" else [
        program, "--tty", "--nodetect", "--mortal", "-m", "-u", profile / "far2l",
        "-set:Language.Main=English", "-set:Screen.Clock=0",
        "-set:Confirm.Exit=0", "-set:Viewer.SaveViewerPos=0", "-cd", left, "-cd", right,
    ]
    with Terminal(argv, env, left) as term:
        sampler = PeakTrace(term) if peak else None
        if sampler is not None:
            sampler.thread.start()
        try:
            result = measure_terminal(term, kind, check_offsets)
        finally:
            if sampler is not None:
                sampler.finish()
        if sampler is not None:
            result["sampled_peak_kib"] = max(rss for _, rss in sampler.samples)
            result["rss_trace"] = sampler.samples
        if trace_seconds:
            result["idle_trace"] = idle_trace(term, trace_seconds)
            result["idle_rss_kib"] = statistics.median(rss for _, rss in result["idle_trace"])
        if order is not None:
            result["order"] = verify_order(term, name, order)
        return result


def quantile(samples, q):
    ordered = sorted(samples)
    return ordered[max(0, math.ceil(len(ordered) * q) - 1)]


def comparison(pairs, field):
    data = [(pair["farma"][field], pair["far2l"][field])
            for pair in pairs if field in pair["farma"] and field in pair["far2l"]]
    if not data:
        return None
    candidate, baseline = zip(*data)
    med_candidate = statistics.median(candidate)
    med_baseline = statistics.median(baseline)
    rng = random.Random(SEED)
    ratios = []
    for _ in range(5000):
        left, right = zip(*rng.choices(data, k=len(data)))
        ratios.append(statistics.median(left) / statistics.median(right))
    return {
        "pairs": len(data), "farma_median": med_candidate, "far2l_median": med_baseline,
        "farma_p95": quantile(candidate, .95), "far2l_p95": quantile(baseline, .95),
        "median_ratio": med_candidate / med_baseline,
        "paired_bootstrap_ratio_ci95": [quantile(ratios, .025), quantile(ratios, .975)],
    }


def measure(programs, work, args):
    with tempfile.TemporaryDirectory(prefix="farma-benchmark-") as fixture:
        root = Path(fixture)
        for name, (directories, manifest) in prepare(root, work).items():
            profile = root / f"{name}-profile"
            env = isolated_profile(profile)
            count = args.trials if name == "ordinary" else args.extra_trials
            pairs = []
            for pair_index in range(-WARMUP_PAIRS, count):
                order = ("farma", "far2l") if pair_index % 2 == 0 else ("far2l", "farma")
                traced = name == "ordinary" and 0 <= pair_index < args.idle_trials
                pair = {"order": list(order)}
                for app in order:
                    pair[app] = trial(programs[app], app, env, profile, directories, name,
                                      args.idle_seconds if traced else 0)
                if pair_index >= 0:
                    pairs.append(pair)
                    print(f"{name} {len(pairs)}/{count}", flush=True)
            metrics = ({field: comparison(pairs, field) for field in
                        ("first_listing_ms", "startup_ms", "navigation_ms", "idle_rss_kib", "sorted_end_ms")}
                       if name != "viewer" else
                       {"first_page_ms": comparison(pairs, "first_page_ms")})
            result = {"fixture": manifest, "summary": metrics, "trials": pairs}
            if name in ("large", "viewer") and args.peak_trials:
                peaks = []
                for i in range(args.peak_trials):
                    order = ("farma", "far2l") if i % 2 == 0 else ("far2l", "farma")
                    peaks.append({app: trial(programs[app], app, env, profile, directories, name, 0, peak=True)
                                  for app in order})
                result["peak_trials"] = peaks
                result["summary"]["sampled_peak_kib"] = comparison(peaks, "sampled_peak_kib")
            if name == "large" and args.verify_large_order:
                expected = sorted(path.name for path in directories[0].iterdir())
                result["order_verification"] = {
                    app: trial(programs[app], app, env, profile, directories, name, 0, order=expected)["order"]
                    for app in ("farma", "far2l")
                }
            if name == "viewer" and args.verify_viewer_offsets:
                result["offset_verification"] = {
                    app: trial(programs[app], app, env, profile, directories, name, 0,
                               check_offsets=True)["offsets"]
                    for app in ("farma", "far2l")
                }
            yield name, result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--farma", type=Path, required=True)
    parser.add_argument("--far2l", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--environment", required=True)
    parser.add_argument("--candidate-build", required=True)
    parser.add_argument("--baseline-build", required=True)
    parser.add_argument("--trials", type=int, default=30)
    parser.add_argument("--idle-trials", type=int, default=6)
    parser.add_argument("--idle-seconds", type=float, default=5.0)
    parser.add_argument("--extra-trials", type=int, default=8)
    parser.add_argument("--peak-trials", type=int, default=0)
    parser.add_argument("--verify-large-order", action="store_true")
    parser.add_argument("--verify-viewer-offsets", action="store_true")
    parser.add_argument("--workloads", nargs="+", default=["ordinary", "large", "viewer"],
                        choices=["ordinary", "large", "viewer"])
    args = parser.parse_args()
    if min(args.trials, args.extra_trials) < 1 or args.peak_trials < 0 or not 0 <= args.idle_trials <= args.trials:
        parser.error("positive trial counts and idle-trials <= trials are required")
    if not math.isfinite(args.idle_seconds) or args.idle_seconds < 0:
        parser.error("idle-seconds must be finite and nonnegative")
    programs = {"farma": args.farma.resolve(strict=True), "far2l": args.far2l.resolve(strict=True)}
    system = platform.system()
    processor = (command_output("sysctl", "-n", "machdep.cpu.brand_string") if system == "Darwin"
                 else command_output("lscpu"))
    data = {
        "environment": args.environment,
        "machine": platform.machine(),
        "os": (command_output("sw_vers") if system == "Darwin" else
               Path("/etc/os-release").read_text()),
        "kernel_release": platform.release(),
        "processor": processor,
        "cpu_count": os.cpu_count(),
        "memory_bytes": os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGESIZE"),
        "filesystem": command_output("df", "-T" if system == "Linux" else "-P", tempfile.gettempdir()),
        "python": platform.python_version(),
        "terminal": {"type": "xterm-256color", "rows": HEIGHT, "columns": WIDTH},
        "locale": "C.UTF-8", "warmup_pairs": WARMUP_PAIRS,
        "candidate": {"build": args.candidate_build, "sha256": sha256(programs["farma"])},
        "baseline": {"build": args.baseline_build, "release": FAR2L_PIN,
                     "version": command_output(programs["far2l"], "--version"),
                     "sha256": sha256(programs["far2l"])},
        "results": {},
    }
    args.output.parent.mkdir(exist_ok=True, parents=True)
    for name, result in measure(programs, args.workloads, args):
        data["results"][name] = result
        args.output.write_text(json.dumps(data, indent=2) + "\n")


if __name__ == "__main__":
    main()

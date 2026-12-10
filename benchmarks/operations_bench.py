"""Exercise copy throughput, navigation during copy, and cancellation in a Unix PTY."""

import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import resource
import shutil
import stat
import tempfile
import time

from pty_bench import (
    DOWN, FAR2L_PIN, HEIGHT, HOME, MIB, SEED, WIDTH, Terminal, command_output,
    comparison, isolated_profile, listing_rows, monotonic_ms, quantile, sha256,
)


F5, UP, ENTER, ESC = b"\x1b[15~", b"\x1b[A", b"\r", b"\x1b"
LARGE_NAME, TREE_NAME, NEXT_NAME = "left-000000.dat", "left-000000-tree", "left-000001.txt"
MTIME_NS = 1_760_000_000_000_000_000
WORKLOADS = ("one-gib", "small-files", "navigation", "cancellation")
COPY_TIMEOUT = 180
NAV_TIMEOUT_MS = 100


def make_write_counter():
    if platform.system() == "Darwin":
        # RUSAGE_INFO_V2 in the macOS SDK's sys/resource.h.
        class RusageInfoV2(ctypes.Structure):
            _fields_ = [("uuid", ctypes.c_uint8 * 16), ("prior_fields", ctypes.c_uint64 * 17),
                        ("diskio_byteswritten", ctypes.c_uint64)]

        proc_pid_rusage = ctypes.CDLL("/usr/lib/libproc.dylib").proc_pid_rusage
        proc_pid_rusage.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_void_p]
        proc_pid_rusage.restype = ctypes.c_int

        def disk_writes(pid):
            usage = RusageInfoV2()
            if proc_pid_rusage(pid, 2, ctypes.byref(usage)) == 0:
                return usage.diskio_byteswritten
            return None

        return disk_writes

    def disk_writes(pid):
        try:
            stats = dict(line.split(":", 1) for line in Path(f"/proc/{pid}/io").read_text().splitlines())
            return int(stats["write_bytes"])
        except (OSError, KeyError):
            return None

    return disk_writes


def make_fixture(root, name, large_mib, small_files):
    left, right = root / "left", root / "right"
    left.mkdir(parents=True)
    right.mkdir()
    for path in (left / NEXT_NAME, right / "right-000000.txt", right / "right-000001.txt"):
        path.touch()
    source = left / name
    rng = random.Random(SEED)
    if name == LARGE_NAME:
        with source.open("wb") as output:
            for _ in range(large_mib):
                output.write(rng.randbytes(MIB))
        if source.stat().st_blocks * 512 < large_mib * MIB:
            raise RuntimeError(f"large fixture is sparse: {source}")
    else:
        for bucket in range(0, small_files, 50):
            directory = source / f"group-{bucket // 500:02}" / f"batch-{bucket // 50:03}"
            directory.mkdir(parents=True)
            for index in range(bucket, min(bucket + 50, small_files)):
                (directory / f"file-{index:05}.dat").write_bytes(rng.randbytes(1024))
    for path in fixture_entries(source):
        path.chmod(0o750 if path.is_dir() else 0o640)
        os.utime(path, ns=(MTIME_NS, MTIME_NS))
    return left, right, source


def fixture_entries(root):
    return [root, *sorted(root.rglob("*"))] if root.is_dir() else [root]


def manifest(root):
    entries = {}
    for path in fixture_entries(root):
        metadata = path.stat()
        mode = stat.S_IMODE(metadata.st_mode)
        if stat.S_ISDIR(metadata.st_mode):
            entries[str(path.relative_to(root))] = ("directory", 0, None, mode, metadata.st_mtime_ns)
        else:
            entries[str(path.relative_to(root))] = (
                "file", metadata.st_size, sha256(path), mode, metadata.st_mtime_ns,
            )
    return entries


def verify(target, expected):
    actual = manifest(target)
    if actual.keys() != expected.keys() or any(actual[key][:3] != item[:3] for key, item in expected.items()):
        raise RuntimeError(f"copied bytes or entries differ from source: {target}")
    metadata = {}
    for index, name in [(3, "mode"), (4, "mtime_ns")]:
        for kind in ("file", "directory"):
            mismatches = [{"path": key, "source": expected[key][index], "target": item[index]}
                          for key, item in actual.items()
                          if item[0] == kind and item[index] != expected[key][index]]
            metadata[f"{kind}_{name}"] = {"mismatches": len(mismatches), "examples": mismatches[:3]}
    return metadata


def sync_destination(target, expected):
    # Children precede their parent directories so that their names and data are flushed first.
    children_first = [target / key for key in sorted(expected, reverse=True) if key != "."]
    for path in [*children_first, target, target.parent]:
        descriptor = os.open(path, os.O_RDONLY)
        try:
            os.fsync(descriptor)
        finally:
            os.close(descriptor)


def selected(term, app, name):
    if app == "farma":
        display = term.screen.display
        return any(display[y][1:WIDTH // 2].startswith(name)
                   and term.screen.buffer[y][1].bg == "008080" for y in listing_rows(app))
    return term.screen.display[HEIGHT - 4][1:WIDTH // 2].startswith(name)


def progress(term, app):
    return term.shows(" bytes written" if app == "farma" else "Copying the file")


def complete(term, app, name):
    display = term.screen.display
    listed = any(row[WIDTH // 2 + 1:].lstrip("> /").startswith(name) for row in display[2:10])
    if app == "farma":
        return listed and any("Copy finished" in row and " · 0 errors" in row for row in display[-3:])
    return listed and not progress(term, app)


def launch(program, app, profile, env, left, right):
    argv = [program, left, right] if app == "farma" else [
        program, "--tty", "--nodetect", "--mortal", "-m", "-u", profile / "far2l",
        "-set:Language.Main=English", "-set:Screen.Clock=0", "-set:Confirm.Exit=0",
        "-set:Confirm.Esc=0", "-set:System.UseCOW=0", "-set:System.SparseFiles=0",
        "-set:System.WriteThrough=0", "-cd", left, "-cd", right,
    ]
    return Terminal(argv, env, left)


def open_copy_dialog(term, app, name):
    term.wait("both fixture panels", term.panels_ready)
    term.send(HOME + DOWN)
    term.wait("source selected", lambda: selected(term, app, name))
    term.send(F5)
    term.wait("F5 copy dialog", lambda: term.shows("Copy selection" if app == "farma" else "{ Copy }"))


def begin_copy(term):
    started = time.perf_counter_ns()
    term.send(ENTER)
    return started


def cpu_seconds():
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return usage.ru_utime + usage.ru_stime


def copy_trial(program, app, profile, env, fixture, expected, disk_writes):
    left, right, source = fixture
    target = right / source.name
    before_cpu = cpu_seconds()
    with launch(program, app, profile, env, left, right) as term:
        open_copy_dialog(term, app, source.name)
        before_bytes = disk_writes(term.child.pid)
        started = begin_copy(term)
        term.wait("copy complete and destination listed", lambda: complete(term, app, source.name), COPY_TIMEOUT)
        visible = monotonic_ms(started)
        sync_destination(target, expected)
        synced = monotonic_ms(started)
        after_bytes = disk_writes(term.child.pid)
    result = {"visible_ms": visible, "synced_ms": synced, "process_cpu_ms": round((cpu_seconds() - before_cpu) * 1000, 3),
              "metadata": verify(target, expected)}
    payload = sum(item[1] for item in expected.values())
    result["app_write_bytes"] = after_bytes - before_bytes if None not in (before_bytes, after_bytes) else None
    result["synced_mib_per_second"] = round(payload / MIB * 1000 / synced, 3)
    remove_target(target)
    return result


def remove_target(target):
    if target.is_dir():
        shutil.rmtree(target)
    else:
        target.unlink(missing_ok=True)


def navigation_trial(program, app, profile, env, fixture, remaining):
    left, right, source = fixture
    latencies = []
    timed_out = 0
    interrupted = 0
    down = True
    with launch(program, app, profile, env, left, right) as term:
        open_copy_dialog(term, app, source.name)
        begin_copy(term)
        ended = lambda: complete(term, app, source.name)
        term.wait("copy progress or completed copy", lambda: progress(term, app) or ended(), COPY_TIMEOUT)
        no_visible_start = ended()
        while len(latencies) + timed_out + interrupted < remaining and progress(term, app) and not ended():
            current = source.name if down else NEXT_NAME
            wanted = NEXT_NAME if down else source.name
            term.wait("visible selection or completed copy", lambda: selected(term, app, current) or ended(),
                      COPY_TIMEOUT)
            if ended() or not progress(term, app):
                no_visible_start = not latencies
                break
            started = time.perf_counter_ns()
            term.send(DOWN if down else UP)
            while (progress(term, app) and not selected(term, app, wanted)
                   and monotonic_ms(started) < NAV_TIMEOUT_MS):
                term.read(.010)
            if not progress(term, app) or ended():
                interrupted += 1
            elif selected(term, app, wanted):
                latencies.append(monotonic_ms(started))
                down = not down
            else:
                timed_out += 1
                # The timed-out key may still be queued. Keep the next latency sample in a different session.
                break
        term.wait("copy complete after navigation", ended, COPY_TIMEOUT)
    remove_target(right / source.name)
    return {"latencies_ms": latencies, "timeout_100ms": timed_out, "copy_ended_first": interrupted,
            "no_visible_start": no_visible_start}


def navigation_summary(trials):
    samples = [sample for trial in trials for sample in trial["latencies_ms"]]
    timed_out = sum(trial["timeout_100ms"] for trial in trials)
    ended_first = sum(trial["copy_ended_first"] for trial in trials)
    lower_bounds = [*samples, *([NAV_TIMEOUT_MS] * timed_out)]
    percentiles = {}
    for name, fraction in [("p95", .95), ("p99", .99)]:
        value = quantile(lower_bounds, fraction) if lower_bounds else None
        percentiles[name] = {"ms": value, "lower_bound": bool(timed_out and value >= NAV_TIMEOUT_MS)}
    gate = "insufficient in-copy attempts"
    if len(lower_bounds) >= 500:
        gate = "pass" if percentiles["p95"]["ms"] <= 50 else "miss"
    return {"attempted": len(lower_bounds) + ended_first, "observed": len(samples),
            "timeout_100ms": timed_out, "copy_ended_first": ended_first, "copy_sessions": len(trials),
            "sessions_without_visible_start": sum(trial["no_visible_start"] for trial in trials),
            "gate": gate, **percentiles}


def cancellation_trial(program, app, profile, env, fixture, expected):
    left, right, source = fixture
    target = right / source.name
    size = expected["."][1]
    with launch(program, app, profile, env, left, right) as term:
        open_copy_dialog(term, app, source.name)
        begin_copy(term)
        observed_bytes = 0
        deadline = time.monotonic() + 30
        while not complete(term, app, source.name) and not observed_bytes:
            if time.monotonic() >= deadline:
                raise RuntimeError(f"{app} never wrote the copy fixture")
            candidates = right.glob(".farma-copy-*") if app == "farma" else [target]
            for path in candidates:
                try:
                    written = path.stat().st_size
                except FileNotFoundError:
                    continue
                if 0 < written < size:
                    observed_bytes = written
                    break
            term.read(.001)
        if not observed_bytes:
            remove_target(target)
            return {"status": "copy completed before partial write observed"}
        started = time.perf_counter_ns()
        saw_progress = progress(term, app)
        term.send(ESC)
        acknowledged = None
        if app == "farma":
            done = lambda: term.shows("Copy cancelled") or complete(term, app, source.name)
            term.wait("cancellation acknowledged", lambda: term.shows("Cancelling copy") or done(), 20)
            if term.shows("Cancelling copy"):
                acknowledged = monotonic_ms(started)
        elif saw_progress:
            done = lambda: term.panels_ready() and not progress(term, app)
        else:
            # When the modal screen was too brief to observe, use a later accepted key as an upper bound.
            done = lambda: selected(term, app, NEXT_NAME)
            while not done() and monotonic_ms(started) < 20000:
                turn = time.monotonic() + .05
                while time.monotonic() < turn and not done():
                    term.read(max(0, turn - time.monotonic()))
                if not done():
                    term.send(DOWN)
        term.wait("copy worker finished after cancellation", done, 20)
        stopped = monotonic_ms(started)
    remaining = target.stat().st_size if target.exists() else None
    staged = list(right.glob(".farma-copy-*"))
    if manifest(source) != expected:
        raise RuntimeError("source changed after cancellation")
    remove_target(target)
    return {"status": "cancelled" if remaining != size and not staged else "copy completed or stage remains",
            "bytes_seen_before_escape": observed_bytes, "acknowledged_ms": acknowledged,
            "stopped_ms": stopped, "stop_endpoint": "panel accepts key" if app == "far2l" and not saw_progress else "copy progress ended",
            "destination_bytes_remaining": remaining, "stages_remaining": len(staged)}


def run(args, data):
    disk_writes = make_write_counter()
    programs = {"farma": args.farma.resolve(strict=True), "far2l": args.far2l.resolve(strict=True)}
    data["binaries"] = {app: {"sha256": sha256(program), "path": str(program)} for app, program in programs.items()}
    data["baseline_release"] = FAR2L_PIN
    with tempfile.TemporaryDirectory(prefix="farma-copy-benchmark-") as scratch:
        root = Path(scratch)
        for name, workloads in [(LARGE_NAME, ("one-gib", "cancellation")),
                                (TREE_NAME, ("small-files", "navigation"))]:
            active = set(args.workloads).intersection(workloads)
            if not active:
                continue
            fixture_root = root / name
            fixture = make_fixture(fixture_root, name, args.large_mib, args.small_files)
            expected = manifest(fixture[2])
            profile = fixture_root / "profile"
            env = isolated_profile(profile)
            metadata = {"files": sum(entry[0] == "file" for entry in expected.values()),
                        "directories": sum(entry[0] == "directory" for entry in expected.values()),
                        "bytes": sum(entry[1] for entry in expected.values()),
                        "manifest_sha256": hashlib.sha256(json.dumps(expected, sort_keys=True).encode()).hexdigest()}
            for workload in workloads:
                if workload not in active:
                    continue
                phase_started = time.perf_counter_ns()
                result = data["results"][workload] = {"fixture": metadata, "trials": []}
                attempts = {app: 0 for app in programs}
                pairs = args.nav_copies if workload == "navigation" else (
                    args.cancel_trials if workload == "cancellation" else args.pairs + args.warmups)
                for index in range(pairs):
                    order = ("farma", "far2l") if index % 2 == 0 else ("far2l", "farma")
                    pair = {"order": order}
                    for app in order:
                        inputs = programs[app], app, profile, env, fixture
                        if workload == "navigation":
                            remaining = args.nav_keys - attempts[app]
                            if remaining > 0:
                                trial = pair[app] = navigation_trial(*inputs, remaining)
                                attempts[app] += len(trial["latencies_ms"]) + trial["timeout_100ms"]
                        elif workload == "cancellation":
                            pair[app] = cancellation_trial(*inputs, expected)
                        else:
                            pair[app] = copy_trial(*inputs, expected, disk_writes)
                    if workload in ("navigation", "cancellation") or index >= args.warmups:
                        if workload != "navigation" or len(pair) > 1:
                            result["trials"].append(pair)
                        result["elapsed_wall_ms"] = monotonic_ms(phase_started)
                        save(args.output, data)
                        done = len(result["trials"])
                        print(f"{workload} {done} measured at attempt {index + 1}/{pairs}", flush=True)
                    if workload == "navigation" and min(attempts.values()) >= args.nav_keys:
                        break
                if workload == "navigation":
                    result["summary"] = {
                        app: navigation_summary([pair[app] for pair in result["trials"] if app in pair])
                        for app in programs
                    }
                elif workload == "cancellation":
                    result["summary"] = {
                        app: {"cancelled": sum(pair[app]["status"] == "cancelled" for pair in result["trials"]),
                              "trials": len(result["trials"])}
                        for app in programs
                    }
                else:
                    result["summary"] = {metric: comparison(result["trials"], metric) for metric in
                                         ("visible_ms", "synced_ms", "process_cpu_ms", "synced_mib_per_second")}
                save(args.output, data)
            shutil.rmtree(fixture_root)


def save(path, data):
    pending = path.with_name(f"{path.name}.tmp")
    pending.write_text(json.dumps(data, indent=2) + "\n")
    pending.replace(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("farma", "far2l", "output"):
        parser.add_argument(f"--{option}", type=Path, required=True)
    parser.add_argument("--environment", required=True)
    parser.add_argument("--workloads", nargs="+", choices=WORKLOADS, default=WORKLOADS)
    parser.add_argument("--pairs", type=int, default=30)
    parser.add_argument("--warmups", type=int, default=2)
    parser.add_argument("--large-mib", type=int, default=1024)
    parser.add_argument("--small-files", type=int, default=10000)
    parser.add_argument("--nav-keys", type=int, default=500)
    parser.add_argument("--nav-copies", type=int, default=30)
    parser.add_argument("--cancel-trials", type=int, default=5)
    args = parser.parse_args()
    if min(args.pairs, args.large_mib, args.small_files, args.nav_keys, args.nav_copies, args.cancel_trials) < 1 or args.warmups < 0:
        parser.error("positive trial and fixture sizes and nonnegative warmups are required")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    data = {"environment": args.environment, "platform": platform.platform(), "machine": platform.machine(),
            "filesystem": command_output("df", "-T" if platform.system() == "Linux" else "-P", tempfile.gettempdir()),
            "python": platform.python_version(), "warmup_pairs": args.warmups,
            "terminal": {"type": "xterm-256color", "rows": HEIGHT, "columns": WIDTH, "locale": "C.UTF-8"},
            "search_during_navigation": "unsupported: Farma has no panel search action",
            "navigation_endpoint": "changed selection while copy progress is visible; 100 ms timeouts are lower bounds, copy-ended-first attempts excluded from latency percentiles",
            "sync_endpoint": "both apps followed by harness fsync of each destination file, directory, and parent",
            "process_cpu": "child user and system CPU for the full PTY session including launch and exit",
            "bytes_written": "verified logical payload and main-process kernel byte deltas from before Enter to after destination fsync (macOS proc_pid_rusage, Linux /proc/pid/io); device totals unmeasured",
            "native_copy_semantics": "Farma stages, syncs, and publishes each file; far2l writes directly without file fsync",
            "results": {}}
    run(args, data)


if __name__ == "__main__":
    main()

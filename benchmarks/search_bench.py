"""Measure key-to-visible panel navigation and cancellation during an Alt+F7 content search."""

import argparse
import hashlib
import json
from pathlib import Path
import platform
import tempfile
import time

from operations_bench import NEXT_NAME, TREE_NAME, make_fixture, manifest, selected
from pty_bench import (
    DOWN, END, HEIGHT, SEED, WIDTH, Terminal, command_output, isolated_profile,
    monotonic_ms, quantile, sha256,
)

ALT_F7, UP = b"\x1b[18;3~", b"\x1b[A"
SAMPLES = 500
TRIALS = 10
SMALL_FILES = 10_000


def source_fingerprint():
    root = Path(__file__).resolve().parents[1]
    files = [root / "Cargo.toml", root / "Cargo.lock", *(root / "src").rglob("*.rs")]
    hashes = {str(path.relative_to(root)): sha256(path) for path in files}
    return hashlib.sha256(json.dumps(hashes, sort_keys=True).encode()).hexdigest()


def trial(binary, root, left, right):
    with Terminal([binary, left, right], isolated_profile(root), left) as term:
        term.wait("panel navigation entries", lambda: term.shows(NEXT_NAME))
        term.send(ALT_F7)
        term.wait("search form", lambda: term.shows("File mask"))
        term.send(b"*.dat\ta\r")
        term.wait("live streamed result", lambda: term.shows("batch-") and term.shows("Searching"))
        term.send(b"\t")
        term.wait("background search", lambda: term.shows("8Delete") and not term.shows("Search results"))
        term.send(END)
        term.wait("cursor on last panel row", lambda: selected(term, "farma", NEXT_NAME))
        samples = []
        for i in range(SAMPLES // TRIALS):
            key, name = (UP, TREE_NAME) if i % 2 == 0 else (DOWN, NEXT_NAME)
            start = time.perf_counter_ns()
            term.send(key)
            term.wait(name, lambda: selected(term, "farma", name))
            samples.append(monotonic_ms(start))

        term.send(ALT_F7)
        term.wait("return to active search", lambda: term.shows("Search results") and term.shows("Esc Stop"))
        start = time.perf_counter_ns()
        term.send(b"\x1b")
        term.wait("cancellation acknowledged", lambda: term.shows("Stopping") or term.shows("Stopped"))
        acknowledged = monotonic_ms(start)
        term.wait("worker stopped", lambda: term.shows("Stopped"))
        stopped = monotonic_ms(start)
        term.send(b"\x1b")
        term.wait("panels", lambda: term.shows("8Delete") and not term.shows("Search results"))
    return {"key_to_visible_ms": samples, "cancel_ack_ms": acknowledged, "worker_stopped_ms": stopped}


def main(binary, output, environment):
    with tempfile.TemporaryDirectory(prefix="farma-search-bench-") as temp:
        root = Path(temp)
        left, right, tree = make_fixture(root, TREE_NAME, large_mib=0, small_files=SMALL_FILES)
        fixture_hash = hashlib.sha256(json.dumps(manifest(tree), sort_keys=True).encode()).hexdigest()
        trials = [trial(binary, root / f"profile-{i}", left, right) for i in range(TRIALS)]
    samples = [ms for result in trials for ms in result["key_to_visible_ms"]]
    summary = {"keypresses": len(samples), "p95_ms": quantile(samples, .95),
               "p99_ms": quantile(samples, .99), "max_ms": max(samples)}
    results = {
        "environment": environment, "platform": platform.platform(), "machine": platform.machine(),
        "rustc": command_output("rustc", "--version"), "binary_sha256": sha256(binary),
        "source_sha256": source_fingerprint(),
        "terminal": {"type": "xterm-256color", "rows": HEIGHT, "columns": WIDTH, "locale": "C.UTF-8"},
        "fixture": {"files": SMALL_FILES, "bytes_per_file": 1024, "seed": SEED,
                    "mask": "*.dat", "literal": "a", "manifest_sha256": fixture_hash},
        "endpoint": "Up or Down sent to PTY until newly selected panel row is rendered. Each search streamed results and was stopped by Escape after its last measured key.",
        "stop_endpoint": "Elapsed since pressing Escape until the first visible acknowledgement and until the final Stopped state.",
        "trials": trials, "summary": summary, "p95_gate_ms": 50,
    }
    if output:
        output.write_text(json.dumps(results, indent=2) + "\n")
    print(json.dumps(summary))
    if summary["p95_ms"] > 50:
        raise SystemExit("The 50 ms navigation-during-search gate was missed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--output", type=Path, help="save samples and cancellation timings to JSON")
    parser.add_argument("--environment", default=platform.platform(), help="describe the measured host or guest")
    args = parser.parse_args()
    main(args.binary.resolve(strict=True), args.output, args.environment)

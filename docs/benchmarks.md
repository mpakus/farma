# far2l qualification benchmark

The follow-up report records the startup optimization and the remaining workloads. [Follow-up benchmark results](benchmark-gates.md)

The comparison uses the optimized Farma 0.1.0 release candidate and a CMake Release build of far2l `v_2.9.1` at `3591802e656cdc0c835882651a7460732dd471f4`. Both far2l builds disable GUI, X11 TTY integration, external plugins and the optional encoding detector. The test launches far2l with `--tty --nodetect --mortal -m`. Full `--nodetect` avoids the terminal-status probe timeout that `--nodetect=x` still incurs in a synthetic PTY. Mortal mode prevents interrupted preflights from leaving a detached process. The exact source archive SHA-256 is `a28d647f12b17fce3a89e939ce036fe4ef0d4fb1a9fc7c44fe27d292021522e4`. [Pinned far2l source](https://github.com/elfmz/far2l/tree/v_2.9.1)

## What the harness measures

- **Ordinary directories.** A pair starts both programs with the same two directories, 200 empty files per panel, in ascending, case-sensitive name order. The harness seeds far2l's profile with name-only columns. The timer starts before spawning the process and ends when both panels show real filenames and a Down key changes the left-panel cursor. It records first visible listings and key-to-visible change separately.
- **Idle RSS.** Once listing and navigation settle, sample the sum of resident memory in the program's process tree every 500 ms for five seconds. Each reported point is the median of the 11 samples. RSS sums can count shared pages more than once and sampling can miss short-lived processes.
- **Large directories.** Open 100,000 generated names in the active panel plus 200 in the passive panel. Measure first visible rows and confirm that End reaches the last expected entry. This exercise does not enumerate every sorted entry through the terminal or sample peak memory.
- **Sparse viewer.** Open a 4 GiB sparse file with known head and tail markers via F3. Time the first head marker, send End, verify the tail marker and sample process-tree RSS before opening and after End. This is an endpoint measurement of memory growth.

Both programs use the same 120×40 PTY, UTF-8 locale and fixture filesystem on each run. Profiles are initialized once, warmed with two unrecorded pairs per workload and reused. The harness alternates pair order. Farma's saved panels and automatic previews are disabled in the profile. far2l's first-run help is bypassed with a seeded config, and viewer position retention is disabled. No language servers or media helpers participate.

## Measured on December 9, 2026

The macOS run used an Apple M4 Max with 16 cores and 64 GiB RAM on AC power, macOS 27.2.1 and local APFS. The Linux run used a Debian 12 arm64 guest in Docker Desktop on the same Apple Silicon host, with 8 vCPUs, 7.75 GiB available RAM and an overlay filesystem. The macOS and Linux measurements ran separately with release builds paused. [macOS raw samples](../benchmarks/results/2026-12-09-macos-arm64.json) · [Linux raw samples](../benchmarks/results/2026-12-09-linux-arm64.json)

Thirty paired runs were collected per OS for ordinary startup and three paired five-second traces for idle memory. Ratio intervals use 5,000 bootstrap resamples of the paired trials. The gate requires the upper bound to be at most 0.80.

| Environment and metric | Farma median | far2l median | Ratio and paired 95% interval | Gate |
| --- | ---: | ---: | --- | --- |
| macOS warm startup | 47.32 ms | 57.73 ms | 0.820× (0.690–0.974) | Miss |
| macOS idle tree RSS | 4.55 MiB | 7.39 MiB | 0.615× (0.613–0.619) | Pass in this sample |
| Linux warm startup | 27.31 ms | 42.77 ms | 0.639× (0.620–0.656) | Pass |
| Linux idle tree RSS | 4.80 MiB | 8.32 MiB | 0.576× (0.575–0.577) | Pass in this sample |

Farma paints the ordinary listings sooner on both systems. The first Down key at startup takes longer in Farma, with p95 of 42.86 ms versus far2l's 33.30 ms on macOS, and 13.68 ms versus 9.36 ms on Linux. The startup gate includes that keypress.

### Additional workloads

Each additional workload ran eight pairs per OS. These samples are smaller than the 30-run timing gate. First-listing time captures when the fixture entries first become visible. The F3 measurement checks the first page and samples memory after the tail is visible.

| Environment and metric | Farma | far2l |
| --- | ---: | ---: |
| macOS first listing, 100k active entries (median) | 55.84 ms | 475.47 ms |
| Linux first listing, 100k active entries (median) | 33.66 ms | 429.50 ms |
| macOS first page, 4 GiB sparse file (median) | 4.10 ms | 5.33 ms |
| Linux first page, 4 GiB sparse file (median) | 3.90 ms | 3.44 ms |
| macOS highest sampled RSS increase from panels to sparse EOF | 0.78 MiB | 0.30 MiB |
| Linux highest sampled RSS increase from panels to sparse EOF | 0.11 MiB | 0.22 MiB |

The raw files include the initial visible listing time and first Down-key response for the ordinary workloads. The navigation samples were taken at startup. Bulk-copy and search latency, copy throughput, full-sort completion, peak memory, and editor or preview performance with helpers remain open. [Planned gates](delivery.md#performance-experiment)

## Reproduce

Build a Farma release candidate and the pinned far2l baseline on the target system. Save the version and checksum of each executable. Run with an idle host and an isolated scratch filesystem with room for the fixture files.

```sh
rtk cargo build --locked --release
rtk proxy sh benchmarks/build-far2l.sh /tmp/far2l-v_2.9.1 /tmp/far2l-build /tmp/far2l-install
rtk proxy python3 -m venv /tmp/farma-bench-env
rtk proxy /tmp/farma-bench-env/bin/pip install -r benchmarks/requirements.txt
rtk proxy /tmp/farma-bench-env/bin/python benchmarks/pty_bench.py \
  --farma target/release/farma --far2l /tmp/far2l-install/bin/far2l \
  --output /tmp/farma-benchmark.json --environment "Describe the test host and filesystem" \
  --candidate-build "Record the Farma target and compiler" \
  --baseline-build "Record the far2l compiler and build flags" \
  --trials 30 --idle-trials 3 --idle-seconds 5 --extra-trials 8
```

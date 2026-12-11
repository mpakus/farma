# Startup and remaining far2l benchmark gates

The December 9, 2026 retest uses native Apple Silicon macOS on APFS and a Debian 12 arm64 Docker Desktop guest on the same host using overlayfs. The candidate is a Rust 1.97.1 release build. The reference is the same pinned terminal-only far2l `v_2.9.1` build as the first qualification run. The editor comparison enables the upstream Colorer plugin separately. All timings capture changes at a 120×40 synthetic PTY. The fixture and executable provenance are included with the raw results. [Initial qualification report](benchmarks.md)

## Startup and idle memory

Farma now colors the panel titles and uses the terminal's default foreground for the borders. This avoids switching foreground colors for each side of each panel row. A PTY trace of the ordinary first frame went from 6,092 bytes and 221 color commands to 3,892 bytes and 16 color commands. The startup clock still stops only after both panels list real entries and Down visibly changes the cursor.

The startup metric uses 30 warm pairs per OS. Idle memory uses three paired traces sampled every 500 ms for five seconds. The interval is a paired bootstrap over 5,000 resamples of the median ratio. The proposed gate requires the upper 95% bound to be at most 0.80×.

| Environment and metric | Farma median | far2l median | Ratio and 95% interval | Gate |
| --- | ---: | ---: | --- | --- |
| macOS warm startup | 28.08 ms | 56.62 ms | 0.496× (0.408–0.747) | Pass |
| macOS idle tree RSS | 4.44 MiB | 7.36 MiB | 0.603× (0.599–0.611) | Pass in this sample |
| Linux warm startup | 25.09 ms | 42.93 ms | 0.584× (0.554–0.612) | Pass |
| Linux idle tree RSS | 4.79 MiB | 8.32 MiB | 0.575× (0.574–0.576) | Pass in this sample |

The original macOS startup median was 47.32 ms, with a ratio of 0.820×. [Initial macOS samples](../benchmarks/results/2026-12-09-macos-arm64.json) · [Retest macOS samples](../benchmarks/results/2026-12-09-optimized-macos-arm64.json) · [Retest Linux samples](../benchmarks/results/2026-12-09-optimized-linux-arm64.json)

## Large panel and sparse viewer

Thirty warm pairs per OS measure first usable rows and time from process spawn to a visible last sorted entry after Down and End. The latter includes both keypresses. On each OS a separate correctness run verified every active-pane name in order, over 2,859 viewports in Farma and 3,125 in far2l. The active pane contains 100,000 files and the passive pane contains 200. All three large-directory budgets passed on both systems.

| Environment | First rows, Farma / far2l | Sorted End, Farma / far2l | Sampled peak RSS, Farma / far2l |
| --- | --- | --- | --- |
| macOS | 60.90 / 456.62 ms, 0.133× (0.121–0.138) | 85.05 / 477.23 ms, 0.178× (0.166–0.183) | 12.25 / 35.19 MiB, 0.348× (0.347–0.361) |
| Linux | 33.93 / 425.08 ms, 0.080× (0.078–0.081) | 45.73 / 435.20 ms, 0.105× (0.103–0.106) | 11.65 / 35.55 MiB, 0.328× (0.327–0.354) |

The F3 series uses a 4 GiB sparse fixture with known text at the head, on the next page after PageDown, and at the tail after End. Both viewers displayed all three markers. Both also displayed hex offsets `0x0` and `0xFFFFFFF0` on the first and final rows. Farma met the 250 ms first-page and 16 MiB memory-growth limits on both systems.

| Environment | First-page median, Farma / far2l | Farma first-page p95 | Largest sampled RSS growth, Farma / far2l |
| --- | --- | --- | --- |
| macOS | 2.56 / 5.41 ms | 3.03 ms | 0.67 / 0.38 MiB |
| Linux | 3.41 / 3.46 ms | 5.18 ms | 0.12 / 0.23 MiB |

Peak RSS summaries use five additional paired trials per OS with a process-table sample every 20 ms plus collector overhead. The viewer growth column is the largest observed increase from the ready panels, across regular endpoint samples and the additional peak trials. Sampling can miss short peaks and summed RSS can count shared pages more than once. [macOS raw samples](../benchmarks/results/2026-12-09-optimized-macos-arm64.json) · [Linux raw samples](../benchmarks/results/2026-12-09-optimized-linux-arm64.json)

## Copy throughput, in-copy navigation and cancellation

The copy fixtures use a non-sparse 1 GiB file and a nested tree of 10,000 1 KiB files. The harness verifies bytes, modes and timestamps. It records the time until the destination appears and the time through a common final barrier that calls `fsync` on destination files, directories and their parent. Farma syncs and stages files before publishing them. The far2l reference uses direct writes with COW, sparse handling and write-through disabled. The common barrier compares the elapsed time to the same filesystem flush endpoint while the publication protocols differ. Crash recovery and hardware-cache durability are outside this measurement.

| Environment and fixture | Visible median, Farma / far2l | Synced median, Farma / far2l | Synced ratio and 95% interval | 1.05× gate |
| --- | --- | --- | --- | --- |
| macOS, 1 GiB | 459.96 / 266.86 ms | 460.22 / 267.01 ms | 1.724× (1.618–1.834) | Miss |
| macOS, 10,000 files | 52.721 / 1.130 s | 52.975 / 1.332 s | 39.778× (38.988–40.228) | Miss |
| Linux, 1 GiB | 830.27 / 133.95 ms | 868.75 / 626.72 ms | 1.386× (1.172–1.522) | Miss |
| Linux, 10,000 files | 2.883 / 0.205 s | 3.106 / 2.524 s | 1.231× (0.932–2.708) | Miss |

Each copy fixture ran 30 pairs per OS after two warmups. Both apps preserved content, file and directory modes, and modification times in every measured pair. Both fixtures missed the gate on each OS, using the upper 95% bound of the paired ratio. The raw samples include logical payload bytes, OS-attributed writes, throughput and CPU time across the application session.

The original copy run predates Alt+F7. It counts a 100 ms timeout as a lower bound and records copy completion before visible key response separately because that input no longer measures a running copy. [Navigation during search](#navigation-during-search)

| Environment | Farma in-copy inputs | Farma p95 / p99 | far2l in-copy inputs and observation |
| --- | ---: | --- | --- |
| macOS | 500 visible | 6.14 / 6.22 ms | All 30 eligible inputs timed out at 100 ms |
| Linux | 500 visible, 2 ended with copy | 7.45 / 7.83 ms | All 30 eligible inputs timed out at 100 ms |

Farma met the 50 ms navigation budget on both systems. The far2l modal copy provided too few eligible inputs for a comparable latency distribution.

Farma cancelled all five in-progress 1 GiB copies per OS when sent Escape. On macOS the median was 5.43 ms to show cancellation and 41.61 ms for progress to end. On Linux those medians were 5.18 ms and 41.49 ms. No destination or staging file remained on either OS. The far2l runs completed all five copies per OS under the same input sequence, so there is no far2l cancellation latency for this test. [macOS copy samples](../benchmarks/results/2026-12-09-operations-macos-arm64.json) · [Linux copy samples](../benchmarks/results/2026-12-09-operations-linux-arm64.json)

## Navigation during search

The Alt+F7 source build searched the same nested tree of 10,000 1 KiB files on both platforms, using the mask `*.dat` and the literal `a`. After the first results appeared, Tab returned to the panels. The PTY driver timed each Up or Down keypress until the new selection appeared. It reopened the results after the last keypress and confirmed the search was still active before cancelling. Each platform ran ten sessions of 50 keypresses.

| Platform | Keypresses | Navigation p95 | Navigation p99 | Slowest visible cancellation acknowledgement | Slowest visible worker stop |
| --- | ---: | ---: | ---: | ---: | ---: |
| Native macOS, Apple silicon | 500 | 1.74 ms | 1.87 ms | 2.52 ms | 55.52 ms |
| Debian 12 ARM64, Docker Desktop on macOS | 500 | 1.74 ms | 1.91 ms | 2.23 ms | 66.60 ms |

Both release builds met the 50 ms p95 target. Cancellation times measure from Escape to the first on-screen acknowledgement and the final stopped status, which includes the UI polling interval. The raw samples include the fixture manifest hash and source and executable fingerprints. [macOS samples](../benchmarks/results/2026-12-09-search-macos-arm64.json) · [Linux samples](../benchmarks/results/2026-12-09-search-linux-arm64.json)

## Syntax highlighting and completion

Both editors open the same 2 MiB Unicode Rust fixture at the start. Farma uses its built-in Rust grammar and far2l loads the Rust syntax definition from upstream Colorer. The harness verifies a color change at a Rust keyword before editing. Core timing runs keep language completion disabled. Rust-analyzer runs are standalone measurements with a smaller fixture and report the helper cost separately.

| Environment | First color median, Farma / far2l | Peak tree RSS median, Farma / far2l | Farma input p95 / p99 | Gates |
| --- | --- | --- | --- | --- |
| macOS | 472.95 / 27.01 ms | 95.84 / 16.74 MiB, 5.724× (5.707–5.831) | 24.85 / 25.13 ms | Echo passed, memory missed |
| Linux | 726.91 / 25.61 ms | 100.14 / 17.80 MiB, 5.626× (5.609–5.650) | 25.60 / 27.20 ms | Echo passed, memory missed |

Each OS ran 30 pairs with 540 echo checks per app. The 50 ms echo budget passed and the 0.90× memory budget missed on both systems. Rust-analyzer 1.97.1 completed five of five first requests per OS after the harness put the matching Cargo toolchain on `PATH`. On macOS the median completion took 398.59 ms, with 136.97 MiB median peak in the server and 190.42 MiB in the whole tree. On Linux the corresponding figures were 184.08 ms, 156.49 MiB and 184.15 MiB. [macOS feature samples](../benchmarks/results/2026-12-09-features-macos-arm64.json) · [Linux feature samples](../benchmarks/results/2026-12-09-features-linux-arm64.json)

## Rich previews

Farma's standalone results use the first correct preview in the 120×40 PTY. The harness checks format, page, dimensions, known text and the rendered half-blocks where applicable. The pinned far2l Quick View opens its text and hex viewer. The optional ImageViewer needs console RGBA graphics and draws a multi-frame video contact sheet, so it provides a different workload in a graphics-capable terminal. [far2l Quick View](https://github.com/elfmz/far2l/blob/3591802e656cdc0c835882651a7460732dd471f4/far2l/src/panels/qview.cpp#L449-L460) · [far2l ImageViewer](https://github.com/elfmz/far2l/blob/3591802e656cdc0c835882651a7460732dd471f4/plugins/ImageViewer/src/ImageView.cpp#L186-L203) · [Video contact sheet](https://github.com/elfmz/far2l/blob/3591802e656cdc0c835882651a7460732dd471f4/plugins/ImageViewer/src/ImageView.cpp#L46-L75)

Each format ran 30 times per OS in a rotating order. The maxima are the largest sampled peaks over the trials. The combined column uses host and helper RSS from the same sample. Host RSS can include allocations retained from an earlier preview in the same session. The two FFmpeg versions produced different JPEG and video hashes from the same generation recipe. Preview timing is evaluated per OS.

| Environment | Fixture | First correct, median / p95 (ms) | Peak host / helper / combined (MiB) |
| --- | --- | ---: | ---: |
| macOS | 12 MP JPEG | 125.20 / 150.30 | 42.08 / 0.00 / 42.08 |
| macOS | 20-page PDF | 164.36 / 203.69 | 41.83 / 21.14 / 62.48 |
| macOS | DOCX | 134.10 / 149.50 | 41.84 / 0.00 / 41.84 |
| macOS | ODT | 106.51 / 149.78 | 41.83 / 0.00 / 41.83 |
| macOS | 1080p video | 158.57 / 203.03 | 41.91 / 42.78 / 84.45 |
| Linux | 12 MP JPEG | 143.75 / 148.31 | 39.89 / 0.00 / 39.89 |
| Linux | 20-page PDF | 144.54 / 150.94 | 5.68 / 9.37 / 14.91 |
| Linux | DOCX | 146.61 / 150.00 | 5.68 / 0.00 / 5.68 |
| Linux | ODT | 107.82 / 149.01 | 5.67 / 0.00 / 5.67 |
| Linux | 1080p video | 262.61 / 303.93 | 5.61 / 73.21 / 78.80 |

Both platforms displayed the correct final preview after 102 rapid selection changes. No stale preview was observed. No helper PID or scratch path remained after close. Measured close-to-cleanup was 36.78 ms on macOS and 8.72 ms on Linux. The 75 ms target between selections was shorter than the first-correct latency for most individual previews, so intermediate results were cancelled. [macOS feature samples](../benchmarks/results/2026-12-09-features-macos-arm64.json) · [Linux feature samples](../benchmarks/results/2026-12-09-features-linux-arm64.json)

## Functional verification

Native macOS passed 50 Rust tests, formatting, Clippy with warnings denied, and the PTY suites for panels, file operations, editor, settings, rich previews and ZIP writes. The Linux arm64 guest passed 51 Rust tests and the same PTY workflows, including a move across filesystems and real rust-analyzer completion on both platforms. Rich previews were tested with Poppler and FFmpeg installed.

## Reproduce

Build the two binaries and install the Python dependency first. Use an idle host with enough space for the 1 GiB source and a full copy. Run each timed suite on its own. The optional order and offset flags add independent correctness checks. [Build and Python setup](benchmarks.md#reproduce)

```sh
rtk proxy /tmp/farma-bench-env/bin/python benchmarks/pty_bench.py \
  --farma target/release/farma --far2l /tmp/far2l-install/bin/far2l \
  --output /tmp/farma-core.json --environment 'Describe the host and filesystem' \
  --candidate-build 'Record compiler and target' --baseline-build 'Record compiler and flags' \
  --trials 30 --idle-trials 3 --idle-seconds 5 --extra-trials 30 --peak-trials 5 \
  --verify-large-order --verify-viewer-offsets

rtk proxy /tmp/farma-bench-env/bin/python benchmarks/operations_bench.py \
  --farma target/release/farma --far2l /tmp/far2l-install/bin/far2l \
  --output /tmp/farma-operations.json --environment 'Describe the host and filesystem'

rtk proxy /tmp/farma-bench-env/bin/python benchmarks/search_bench.py target/release/farma \
  --output /tmp/farma-search.json --environment 'Describe the host and filesystem'

rtk proxy cmake -S /tmp/far2l-v_2.9.1 -B /tmp/far2l-build -DCOLORER=ON
rtk proxy cmake --build /tmp/far2l-build --target colorer
rtk proxy /tmp/farma-bench-env/bin/python benchmarks/features_bench.py \
  --farma target/release/farma --far2l /tmp/far2l-install/bin/far2l \
  --colorer /tmp/far2l-build/install/Plugins/colorer \
  --rust-analyzer "$(rtk proxy rustup which rust-analyzer)" --workloads editor preview lsp \
  --output /tmp/farma-features.json --environment 'Describe the host and filesystem'
```

The feature suite uses Poppler and FFmpeg from `PATH`. The core and feature suites need permission to read the process table with `ps`.

## Git preview backend

v0.13.0 invokes system Git on demand inside the existing bounded preview worker. A static libgit2 probe included repository open, branch iteration, revision walking, commit lookup and message filtering. Compared with an empty C executable built and stripped with the same flags, the probe added 334,392 bytes on Apple silicon (libgit2 1.8.4) and 999,520 bytes on Debian ARM64 (libgit2 1.5). These are incremental probe sizes with system dependencies linked dynamically. An integrated Rust backend would also need its bindings and UI. The system command keeps Git optional across all four release targets and uses the installed Git’s repository-format support.

| ARM64 release build | v0.12.0 stripped bytes | v0.13.0 stripped bytes | v0.12.0 first panels | v0.13.0 first panels |
| --- | ---: | ---: | ---: | ---: |
| macOS, Apple silicon | 6,371,800 | 6,338,904 | 11.94 ms | 13.01 ms |
| Debian 12, Docker Desktop Linux guest | 6,644,008 | 6,644,008 | 7.06 ms | 7.27 ms |

Times are warm medians from 21 alternating pairs after two warm-up pairs, measured from PTY launch until both panels showed their first filename. Each panel had 200 files and Quick View was off. These figures include test-harness setup and screen decoding. They measure ordinary panel startup independently of the time to load a repository.

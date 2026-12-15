# Runtime and filesystem design

Farma v0.44.0 ships one Rust terminal executable. The panel model, file jobs, viewer, editor and archive worker live in that binary. External panel and preview providers run as separate processes. The [plugin guide](plugins.md) documents their current contracts. The [compatibility audit](far-parity.md) links workflows to tests.

[History entries](../src/history.rs) retain their original JSON representation when unlocked. A locked row wraps the original value in a `locked` field. [Profile writes](../src/profile_data.rs) serialize cooperating writers using a separate lock file. [Interactive customization](../src/customize.rs) checks the loaded TOML against disk under that lock, replaces one section, validates the full configuration and atomically publishes the new file before changing live settings.

## Follow a keypress

```mermaid
flowchart LR
    K[Terminal input] --> A[UI event loop]
    A --> M[Panel or editor state]
    M --> R[Terminal renderer]
    A --> J[Operation dispatch]
    J --> L[Local workers]
    J --> P[Plugin process over stdio]
    L --> Q[Result messages]
    P --> Q
    Q --> A
```

The [UI loop](../src/main.rs) owns focus, modal dialogs, both panels and open documents. Follow `App::key` through the active context and [keymap](../src/settings.rs) to `dispatch` and `dispatch_panel`. A dialog, editor, viewer or temporary panel can consume the same key differently. [Panel macros](../src/macros.rs) record eligible actions by ID.

For ordinary local F5, the [panel](../src/panels.rs) supplies marked paths or the cursor path. The [copy dialog](../src/copy_dialog.rs) holds paths and an editable destination. These paths alone do not freeze file identities. The [worker](../src/copy.rs) stages each regular file beside its destination, syncs it and publishes it individually. Cancelling stops further work. Files already published remain. Compare the separate [delete confirmation checks](../src/file_ops.rs) and [cross-device tree move](../src/file_ops/directory_move.rs).

`App::job` tracks one active file operation. Other work such as search and preview has separate cancellation. [Local directory listing](../src/panels/listing.rs) reads and sorts synchronously. A large or slow directory can still delay input.

## Gallery rendering

[Thumbnails](../src/panels/gallery.rs) reuse the panel listing, cursor and inode-backed marks. [Review](../src/panels/gallery/review.rs) saves the original cursor for a comparison and keeps the pair fixed as marks change. A listing refresh drops the pair and its cached pixels. Single-image review follows the refreshed cursor.

Each panel queues up to two decoders. A cancelled request keeps its slot until the worker exits. A [shared renderer](../src/quick_view/images.rs) tracks one Kitty placement or cell image per rectangle and removes stale graphics when menus or dialogs cover them. See [media limits](plugins.md#gallery-media) and the [terminal tests](../tests/pty_gallery.py).

## Design goals

The component choices below include proposed refinements. Concurrent file jobs, asynchronous directory listing, a disk-backed index and a common writable provider interface remain design work.

| Component | First choice | Reason and limit |
| --- | --- | --- |
| Terminal | Ratatui with Crossterm event stream | Use a cell buffer, one input reader and one output owner. Keep Kitty image placement in the renderer so resize or a modal can remove it. [Ratatui](https://ratatui.rs/) · [Crossterm events](https://docs.rs/crossterm/latest/crossterm/event/index.html) |
| Async coordination | A current-thread Tokio runtime for input, pipes, process exit, timers and result delivery | Put a whole blocking directory batch or copy loop on a bounded worker. Tokio documents that ordinary filesystem operations use blocking workers and a started blocking task cannot be aborted by dropping its handle. [Tokio filesystem](https://docs.rs/tokio/latest/tokio/fs/index.html) · [Blocking tasks](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html) |
| Editable text | Ropey for decoded UTF-8 text, with a byte/line index exposed to plugins | Cheap edits and snapshots support undo and incremental analysis. Cap retained undo and plugin snapshots by bytes. Use positioned reads in the read-only viewer. [Ropey](https://docs.rs/ropey/latest/ropey/) |
| State | Small TOML settings/keymap file, private state directory and disposable cache | Store bookmarks, panel locations and bounded history independently of settings. Serialize state updates or merge distinct records across simultaneous sessions. Replace settings atomically. Respect XDG directories on Linux and use Application Support and Caches under the user Library on macOS. [XDG layout](https://specifications.freedesktop.org/basedir/latest/) |

## Scheduling and memory

- Admit a small number of jobs before spawning them. Start with one writer per destination directory, two local bulk jobs total and a separate interactive listing slot. Acquire overlapping tree reservations in a stable order. Other jobs wait visibly. Cancel queued work immediately. An in-flight blocking syscall can finish later, so check cancellation between chunks and discard superseded read results.
- Give each panel navigation and preview selection a generation, and each document edit a revision. Apply results only to a matching owner and generation. A directory change cancels its listing. A new highlight cancels the previous preview. Progress may be coalesced, while completion, errors and collision answers require reliable bounded delivery. Keep input independent of a full worker queue.
- Enumerate names and available entry types in batches. Fetch metadata only for the requested columns, sort keys and operation checks. Sort a compact index on a worker, then swap it into the matching view. Keep the cursor on the entry the user selected as ordering settles. Virtualize drawing to visible rows. For directories beyond the in-memory listing budget, show a visible partial-list status and offer filtering or a disk-backed sorted index before claiming complete results or enabling “select all.”
- Read large files in windows. Build a sparse line-offset index on demand. Limit long-line decoding, thumbnails and undo by **bytes**. Evict inactive preview data first. Check declared dimensions and decoded sizes before allocating. Measure helper and language-server memory alongside host memory.

## Local and virtual files

Today local operations use Unix paths, [archive operations](../src/archive.rs) validate indexed members, [external panels](../src/panel_provider.rs) use opaque IDs and [temporary panels](../src/temp_panel.rs) retain the provenance of each search hit. Only the host can route a temporary row back to its original file. The [SFTP browser](../src/provider_browser.rs) uses the [copy worker](../src/copy.rs) for F5 in both directions through a private SSH session. Tab focuses the opposite local files. [Uploads](../src/sftp/upload.rs) use exclusive remote staging, per-file conflict decisions and a recoverable backup during overwrite. External panel providers retain their read-only protocol. [Transfer safeguards](plugins.md#sftp-workspace-and-farma-safe)

### Proposed shared model

Each panel holds a location stack, cursor entry ID, marked IDs, sort mode, filter and viewport. A location is a provider instance plus its directory handle. A listing supplies an opaque entry ID, display name, type and optional metadata. Distinct hard links and duplicate archive member names need separate entry IDs. A local provider keeps the original `PathBuf`/`OsString` and a parent-directory context. Escape controls and undecodable bytes at display time. A label, normalized Unicode string or row number must never become the source of a mutation. [Rust Unix path bytes](https://doc.rust-lang.org/std/os/unix/ffi/trait.OsStrExt.html)

Start with list, stat, open-for-read and capabilities. Then add create-directory, staged writes, rename and delete to writable providers. Retain selection across refresh by matching directory entries, clearing ambiguous matches. Revalidate identities and collision decisions before a mutation, including aliases, case-only renames, overlapping source/destination trees and changes made by another program. Each local operation carries its own directory. Changing a panel never changes the host process’s working directory.

| Operation | Target commit rule | Desired failure handling |
| --- | --- | --- |
| Copy or overwrite | Stream regular files into a private temporary sibling. Preserve requested metadata, check write/flush/close errors, then publish using platform no-replace or atomic replacement according to the collision decision. Flush file and parent directory where durability is required and supported. | The old destination survives a pre-commit error. Report the exact entry and allow retry, skip or cancel. A directory copy reports entries already committed. |
| Move | Attempt a same-filesystem rename first. For a cross-device directory move, stage the tree on the destination volume and verify contents, links and metadata before publishing it. Recheck identities when removing the originals. | If source removal fails, show “copied, source retained.” Retrying begins with the recorded result and a fresh identity check. |
| Links and metadata | Copy the symlink itself by default, including broken links. Never descend through a directory link by default. Preserve mode and modification time where supported. Identify xattrs, ACLs, sparse data and hard-link topology as fidelity options and report unsupported preservation. | Refuse self-copy and descendant destinations. For an incomplete-fidelity move, retain the source until the user accepts the loss. Skip devices/FIFOs with an explanation. |
| Delete | Confirm with item count and location. Operate on directory entries without following links. F8 sends a local selection to platform Trash. Shift+F8 targets the cursor with the same configured Trash policy. Shift+Delete performs confirmed permanent deletion of the selection. ZIP member deletion remains a separate archive operation. | A cancellation stops before the next entry and shows what was already removed. Retrying targets only surviving selected entries. |

On macOS, Foundation selects the Trash for the source volume. On Linux, Farma writes the recovery metadata before renaming the entry into the files directory on the same mount. [Apple FileManager](https://developer.apple.com/documentation/foundation/filemanager/trashitem%28at%3Aresultingitemurl%3A%29) · [FreeDesktop Trash specification](https://specifications.freedesktop.org/trash/1.0/)

Use an OS-assisted copy path only after checking its semantics, correctness fixtures and performance on that filesystem. Preserve progress and cancellation between supported chunks. Test the fallback with two separate mounts.

## Viewer, editor and shell

[F3](../src/viewer.rs) reads text or hex in windows and navigates by byte offset. F3 and F4 support UTF-8, UTF-16 LE and BE, Windows-1251, Windows-1252 and CP866. F6 from a local viewer honors a manually selected encoding or uses editor detection. [Encoding tests](../tests/pty_encoding.py)

F4 opens local text files up to 8 MiB directly. Preserve BOM and per-line endings through an unmodified round trip. Honor Unicode BOMs first. For unsigned files the editor checks UTF-16 byte patterns and valid UTF-8, then uses a bounded [chardetng](https://docs.rs/chardetng/1.0.0/chardetng/struct.EncodingDetector.html) sample to choose CP866, Windows-1251 or a Windows-1252 fallback. Validate the full text before opening. Shift+F8 lets users override the guess inside the editor. Check representability before publishing a converted file. Keep a dirty flag, grouped undo/redo, search and replace, and a base file identity/version. Use F3 for files over the editor limit.

On [F2](../src/document.rs), detect external changes, offer reload/save-as/explicit overwrite, stage the replacement beside the target, and clear the dirty flag only after commit. Save through a symlink to its verified target. Atomic replacement breaks hard-link sharing, so ask before detaching an edited hard link and offer Save As. Preserve supported permissions and metadata on the staged file. Keep the buffer open on permission failure or a full disk. Byte offsets exchanged with plugins refer to a particular revision of decoded UTF-8 text. Graphemes, tab expansion and terminal cell width belong to the UI.

F12 preserves open documents and their unsaved state. Reopening a clean editor checks for an external change. A successful F2 save preserves marks and updates references to the saved file in temporary results. Check an external replacement separately. [Screens](../src/screens.rs) · [Document tests](../tests/pty_documents.py) · [Temporary panel tests](../tests/pty_temp_panel.py)

The [console](../src/console.rs) uses the last local directory when browsing an archive. Enter runs a command with captured output. Foreground commands and the interactive shell receive the terminal until exit. Ctrl+O switches between panels and output. [Terminal handoff tests](../tests/pty_foreground.py)

## Portability checks

Exercise both a case-sensitive Linux filesystem and default macOS APFS, plus a case-sensitive APFS volume for rename and collision tests. Include decomposed and composed names, invalid UTF-8 where the filesystem accepts it, wide and combining characters, leading dashes, control bytes, symlinks and permission errors. Treat terminal capabilities separately from OS names. Test local macOS Terminal, a graphics-capable terminal, a Linux xterm-compatible terminal, and a plain SSH/tmux session. Bind Ctrl+Q through a menu as well, since flow control can consume the key. The [delivery gates](delivery.md) define the observable results.

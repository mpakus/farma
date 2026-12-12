# Runtime and filesystem design

Ship a Rust terminal executable with a local file provider. Keep the panel model, job engine, editor and viewer as modules in that executable. Give external plugins a small, versioned wire protocol. Move Rust types into a shared SDK crate when the first out-of-process plugin consumes them. This keeps local directory navigation independent of the plugin runtime and gives third-party authors a stable entry point.

This document describes the design, including future work. For example, v0.10.0 reads panel listings synchronously, supports one file-operation job at a time, and supports UTF-8, UTF-16 LE/BE, Windows-1251 and CP866 in the viewer and editor. The [compatibility audit](far-parity.md) maps shipped behaviors to implementation and test evidence.

## Follow a keypress

```mermaid
flowchart LR
    K[Terminal input] --> A[UI event loop]
    A --> M[Panel or editor state]
    M --> R[Terminal renderer]
    A --> J[Job scheduler]
    J --> L[Bounded local workers]
    J --> P[Plugin process over stdio]
    L --> Q[Result messages]
    P --> Q
    Q --> A
```

The UI loop owns focus, modal dialogs, both panels, open documents, command history navigation and terminal output. Resolve raw keys into commands such as `CopySelection` or `SaveDocument` before dispatch. Callers from the function-key bar, menus, remapped keys and eventually macros all use the same command. Render once after a group of state changes. With no input, changes or pending timers, sleep until an event arrives.

F5 snapshots the source view, marked entry IDs and passive destination. The user can navigate away while the transfer runs. A background job retains that snapshot and posts progress, collision questions and per-entry results. The UI can dismiss a progress overlay without cancelling the job. On completion, invalidate affected directories by identity wherever they are currently displayed.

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

Each panel holds a location stack, cursor entry ID, marked IDs, sort mode, filter and viewport. A location is a provider instance plus its directory handle. A listing supplies an opaque entry ID, display name, type and optional metadata. Distinct hard links and duplicate archive member names need separate entry IDs. A local provider keeps the original `PathBuf`/`OsString` and a parent-directory context. Escape controls and undecodable bytes at display time. A label, normalized Unicode string or row number must never become the source of a mutation. [Rust Unix path bytes](https://doc.rust-lang.org/std/os/unix/ffi/trait.OsStrExt.html)

Start with list, stat, open-for-read and capabilities. Then add create-directory, staged writes, rename and delete to writable providers. Retain selection across refresh by matching directory entries, clearing ambiguous matches. Revalidate identities and collision decisions before a mutation, including aliases, case-only renames, overlapping source/destination trees and changes made by another program. Each local operation carries its own directory. Changing a panel never changes the host process’s working directory.

| Operation | Commit rule | Failure visible to the user |
| --- | --- | --- |
| Copy or overwrite | Stream regular files into a private temporary sibling. Preserve requested metadata, check write/flush/close errors, then publish using platform no-replace or atomic replacement according to the collision decision. Flush file and parent directory where durability is required and supported. | The old destination survives a pre-commit error. Report the exact entry and allow retry, skip or cancel. A directory copy reports entries already committed. |
| Move | Attempt a same-filesystem rename first. For a cross-device directory move, stage the tree on the destination volume and verify contents, links and metadata before publishing it. Recheck identities when removing the originals. | If source removal fails, show “copied, source retained.” Retrying begins with the recorded result and a fresh identity check. |
| Links and metadata | Copy the symlink itself by default, including broken links. Never descend through a directory link by default. Preserve mode and modification time where supported. Identify xattrs, ACLs, sparse data and hard-link topology as fidelity options and report unsupported preservation. | Refuse self-copy and descendant destinations. For an incomplete-fidelity move, retain the source until the user accepts the loss. Skip devices/FIFOs with an explanation. |
| Delete | Confirm with item count and location. Operate on directory entries without following links. F8 sends a local selection to platform Trash. Shift+F8 targets the cursor with the same configured Trash policy. Shift+Delete performs confirmed permanent deletion of the selection. ZIP member deletion remains a separate archive operation. | A cancellation stops before the next entry and shows what was already removed. Retrying targets only surviving selected entries. |

On macOS, Foundation selects the Trash for the source volume. On Linux, Farma writes the recovery metadata before renaming the entry into the files directory on the same mount. [Apple FileManager](https://developer.apple.com/documentation/foundation/filemanager/trashitem%28at%3Aresultingitemurl%3A%29) · [FreeDesktop Trash specification](https://specifications.freedesktop.org/trash/1.0/)

Use an OS-assisted copy path only after checking its semantics, correctness fixtures and performance on that filesystem. Preserve progress and cancellation between supported chunks. Test the fallback with two separate mounts.

## Viewer, editor and shell

F3 opens a read-only text/hex viewer with byte-offset navigation, wrap, search and a bounded window on either side of the viewport. Detect binary data from a prefix and allow the user to switch modes. If a source requires a seekable file, spool it privately with a size limit and clean up on close or error. Offer a bounded stream view for explicitly opened non-seekable data. A passive preview must never block on a FIFO.

F4 opens a regular text file into an editable document. Preserve BOM and per-line endings through an unmodified round trip. Honor Unicode BOMs first. For unsigned files the editor checks UTF-16 byte patterns and valid UTF-8, then uses a bounded [chardetng](https://docs.rs/chardetng/1.0.0/chardetng/struct.EncodingDetector.html) sample to choose CP866, Windows-1251 or a Windows-1252 fallback. Validate the full text before opening. Shift+F8 lets users override the guess inside the editor. Check representability before publishing a converted file. Keep a dirty flag, grouped undo/redo, search and replace, and a base file identity/version. When the edit budget is exceeded, offer the windowed viewer. A corrupt or oversized file must never silently become a truncated editable buffer.

On F2, detect external changes, offer reload/save-as/explicit overwrite, stage the replacement beside the target, and clear the dirty flag only after commit. Save through a symlink to its verified target. Atomic replacement breaks hard-link sharing, so ask before detaching an edited hard link and offer Save As. Preserve supported permissions and metadata on the staged file. Keep the buffer open on permission failure or a full disk. Byte offsets exchanged with plugins refer to a particular revision of decoded UTF-8 text. Graphemes, tab expansion and terminal cell width belong to the UI.

Execute an explicitly entered shell command in the active local directory. Hand an interactive child the foreground terminal, leave raw mode and the alternate screen, wait for it, and restore the UI and refresh the panels. Handle suspend/resume, resize, child signals and error exits through the same restoration path. Ctrl+O hides/shows panels. A minimal release may hand off an interactive subshell for shell access. Stateful embedded shell sessions can follow once job control is tested. In a virtual directory, require an explicit local working directory for shell commands. Launch viewers and conversion helpers with an argument vector, separate from user-entered shell syntax.

## Portability checks

Exercise both a case-sensitive Linux filesystem and default macOS APFS, plus a case-sensitive APFS volume for rename and collision tests. Include decomposed and composed names, invalid UTF-8 where the filesystem accepts it, wide and combining characters, leading dashes, control bytes, symlinks and permission errors. Treat terminal capabilities separately from OS names. Test local macOS Terminal, a graphics-capable terminal, a Linux xterm-compatible terminal, and a plain SSH/tmux session. Bind Ctrl+Q through a menu as well, since flow control can consume the key. The [delivery gates](delivery.md) define the observable results.

# Farma roadmap

**41 of 43 workflows shipped through [Farma v0.45.1][farma].** Two plugins remain planned. The IDs stay fixed across releases. Reviewed on 2027-01-01.

| Track | Shipped | Partial | Planned | Total |
| --- | ---: | ---: | ---: | ---: |
| [Core features](#core-roadmap) | 31 | 0 | 0 | 31 |
| [Plugins and host features](#plugin-roadmap) | 10 | 0 | 2 | 12 |
| **Total** | **41** | **0** | **2** | **43** |

**Fixed in v0.45.1** · [Quick View and gallery previews](#thumbnail-gallery) keep the current image visible during frame swaps and fit SVGs on Retina displays.

**Shipped in v0.45.0** · [Optional TGK previews](install.md#optional-tgk-previews) add animated images and silent video playback to Quick View and the [thumbnail gallery](#thumbnail-gallery). Press Alt+6 to play or stop the focused preview.

**Shipped in v0.44.0** · [Thumbnail gallery](#thumbnail-gallery) adds photo and video thumbnails to either local panel. Alt+4 fills the terminal with one image. Alt+5 compares two shots at the same zoom. [Screenshots and controls](../README.md#review-photos-in-a-thumbnail-grid)

**Shipped in v0.43.0** · [SFTP uploads](../README.md#sftp-and-farma-safe) extend P09. Tab focuses the opposite local panel. F5 sends marked regular files or the cursor file with per-file conflicts, cancellation and [overwrite recovery](plugins.md#upload-recovery). [Worker](../src/sftp/upload.rs) · [Tests](../tests/pty_sftp_upload.py)

**Shipped in v0.42.0** · [SFTP downloads](../README.md#sftp-and-farma-safe) extend P09. F5 uses the [copy worker](../src/copy.rs) to download the cursor file or marks with cancellation, collision choices and [source checks](../src/sftp/wire.rs). [Live terminal tests](../tests/pty_sftp.py) cover races and interrupted transfers.

**Shipped in v0.41.0** · [History locks and removal](../src/history.rs) extend 19 and 25. The [F2 and association editors](../src/customize.rs) extend 27 and coexist with P08 at the menu root. [Controls](../README.md#edit-menus-and-associations) · [Terminal tests](../tests/pty_customization.py)

**Shipped in v0.40.0** · [Direct viewer and editor launch](../README.md#run-farma), [F3 dump and regex search, F4 bookmarks](../README.md#advanced-viewing-and-editing) and [clipboard commands](../README.md#system-clipboard) extend 25 and 28. [Terminal tests](../tests/pty_document_controls.py) check byte positions, Unicode edits, undo, clipboard failure, remaps and ZIP members.

**Shipped in v0.39.0** · [Named filters](../README.md#named-filters), [mixed-encoding search](../README.md#find-files-with-altf7) and [comparison scope](../README.md#recursive-comparison) extend 23, 26 and P05. [Terminal tests](../tests/pty_filter_scope.py) verify persisted bounds, ZIP members, exact filenames and marks, and depth limits.

**Shipped in v0.38.0** · [Copy conflicts](../README.md#copy-conflicts) and [Apply command](../README.md#apply-a-command-to-each-entry) extend items 29 and 27. [Terminal checks](../tests/pty_copy_commands.py) cover two collisions, cancellation, job scope, literal command arguments, failures and archive extraction.

**Shipped in v0.37.0** · [Panel controls](../README.md#panel-controls) add divider and height adjustments, visibility, refresh, swap, Same Folder and range selection. This compatibility follow-up extends items 18, 23 and 24. The numbered totals stay unchanged. [Implementation](../src/panel_controls.rs) · [Terminal tests](../tests/pty_panel_controls.py)

## Remaining work

- **P11 · Interactive AI agent** is next in plugin order. Send approved input to a local agent and support cancellation. P03 currently reads local exports only.
- **P12 · Review and apply an agent patch** would apply selected hunks from P03 or P11 to an open buffer with one-step undo.

**Shipped** means the workflow in that row is available. **Partial** identifies a working subset. **Planned** identifies a workflow still to build. The [Far plugin inventory](#far-manager-plugin-inventory) and [compatibility audit](far-parity.md) track differences from Far Manager separately. For example, P04 shipped process inspection, while terminating a process remains outside its scope.

### Proposed Far compatibility follow-ups

These are recommendations in priority order. They have no assigned roadmap IDs. The [audit](far-parity.md) records the current behavior and upstream evidence.

| Gap | How to verify a future change |
| --- | --- |
| [Provider operations](#what-a-plugin-can-do-today), building on 16, 30, P09 and P10 | Next, import and export Far text lists in temporary panels. Check relative paths, Unicode, missing files and duplicates without executing commands. Archive write-back, recursive SFTP transfers and cross-provider moves remain separate follow-ups. |

### Performance still to qualify

The [December 9 comparison with far2l `v_2.9.1`](benchmark-gates.md) on Apple silicon macOS and Debian ARM64 in Docker passed warm startup and sampled idle memory on both platforms. It missed the 1 GiB and 10,000-file copy throughput targets and the highlighted editor’s peak memory target. Re-run the same fixtures on current builds before claiming an improvement. Preserve file contents, metadata, cancellation and recovery when optimizing. These measurements predate v0.36.0.

## Core roadmap

The release column records when the first complete workflow shipped. The descriptions reflect the current [default keys](../src/settings.rs), including later shortcut changes. See the [changelog](../CHANGELOG.md) for release history and the [compatibility audit](far-parity.md#scope-and-implementation-order) for implementation priorities.

| ID | Status | Release | Feature | Workflow and checks |
| --- | --- | --- | --- | --- |
| 1 | Shipped | v0.4.0 | Alt+F7 file and content search | Search local trees by mask, literal content or both. View, edit, reveal or copy marked results while the search runs. Esc cancels. [Test](../tests/pty_search.py) |
| 2 | Shipped | v0.36.0 | Preview diagnostics | `farma --doctor` checks FFmpeg and Poppler helpers using the same paths as Quick View. Reports each failed check with a repair hint. [Checks](../src/preview/tools.rs) · [CLI tests](../tests/doctor.py) · [Fallback tests](../tests/pty_rich.py) |
| 3 | Shipped | v0.4.0 | Panel sorting, filtering and selection | Sort by name, size or modification time, show hidden entries, filter the listing and mark by mask for F5. Sorting preserves cursor and marks. [Test](../tests/pty_panel_viewer.py) |
| 4 | Shipped | v0.4.0 | F3 viewer search | Search multi-gigabyte files in either direction and jump to a decimal or hexadecimal byte offset with bounded reads. [Test](../tests/pty_panel_viewer.py) |
| 5 | Shipped | v0.5.0 | Video previews and playback | Ctrl+Q previews the start, midpoint or end and steps by frame. Ctrl+P opens the selected player. Helpers read large local videos directly. [Test](../tests/pty_media.py) |
| 6 | Shipped | v0.5.0 | Image previews | Zoom and fit PNG, JPEG, WebP and GIF previews. Graphics-capable terminals display pixels. Other terminals can use character cells. GIF previews use the first frame. [Test](../tests/pty_media.py) |
| 7 | Shipped | v0.6.0 | Move to Trash | F8 defaults to system Trash for local selections. Farma reports unavailable Trash. Shift+Delete confirms permanent deletion. See item 21 for cursor targeting. [Test](../tests/pty_file_ops.py) |
| 8 | Shipped | v0.6.0 | Move folders across drives | F6 stages and verifies a directory tree before removing sources. Collision, cancellation and disk errors report what remains. [Test](../tests/pty_file_ops.py) |
| 9 | Shipped | v0.7.0 | Compare the two panels | Ctrl+Alt+D compares one level of local or archive listings by size and time or by contents. Review and copy marks with F5. Esc keeps the previous marks. P05 adds [recursive comparison](plugins.md#recursive-comparison). [Test](../tests/pty_compare_plugins.py) |
| 10 | Shipped | v0.7.0 | F11 plugin menu and discovery | Inspect installed preview providers, editor services, supported formats, paths and startup failures. F5 reloads the registry. Item 30 adds external panel navigation. [Test](../tests/pty_compare_plugins.py) |
| 11 | Shipped | v0.9.0 | Open a local file with Enter | Launches the default desktop application with a single absolute path and reports launcher failures. Directories and supported archives open in the panel. [Test](../tests/pty_panel_open.py) |
| 12 | Shipped | v0.9.0 | Confirm deletion with Delete | F8, Delete and Backspace share the confirmation for the marked local entries or ZIP members, falling back to the cursor. Since v0.26.1, Backspace and Delete erase to the left when editing a command. [Test](../tests/pty_panel_open.py) |
| 13 | Shipped | v0.10.0 | Select the F3 text encoding | Shift+F8 chooses UTF-8, UTF-16 LE/BE, Windows-1251, Windows-1252 or CP866. Searches use the selected encoding. Text and hex share original byte positions. [Test](../tests/pty_encoding.py) |
| 14 | Shipped | v0.10.0 | Convert and save from F4 | F4 [detects the encoding](../src/encoding.rs) on open. Shift+F8 reopens clean text. F2 preserves the encoding. Shift+F2 → F8 converts in place or to a copy and rejects lossy conversions. [Test](../tests/pty_encoding.py) |
| 15 | Shipped | v0.11.0 | Create ZIP, TGZ or RAR archives | Shift+F1 packs marked files and directory trees, or the cursor item, into the opposite local folder. F6 selects the writer. ZIP and TGZ are built in. RAR uses the installed `rar` command. Esc cancels the job and existing destinations are preserved. [Test](../tests/pty_pack.py) [Writers](plugins.md#archive-creation) |
| 16 | Shipped | v0.12.0 | Browse and extract popular archive formats | Enter opens 7z, single-volume RAR4/5, TAR.XZ and TAR.BZ2 in a read-only panel. F3 reads a member and F5 extracts selections with the existing collision prompts and cancellation. The worker reports encryption and unsupported variants. [Test](../tests/pty_archive_formats.py) [Formats](../README.md#create-an-archive) |
| 17 | Shipped | v0.13.0 | Preview Git repositories, browse branches and search commits | Ctrl+Q previews a selected repository. Ctrl+G focuses its read-only history. B selects a branch, / searches by commit message or hash, and Enter opens commit details. History pages stay on the selected tip while browsing. [Test](../tests/pty_git.py) [Backend](benchmark-gates.md#git-preview-backend) |
| 18 | Shipped | v0.14.0 | Fast find in the current panel | Ctrl+F or a free Alt+character starts incremental, case-insensitive filename lookup. Cycle through matching visible entries in either direction, including inside archives. Wildcards, directory-only lookup and bracketed paste work. Marks and panel order are preserved. [Test](../tests/pty_fast_find.py) |
| 19 | Shipped | v0.15.0 | Persistent folder history and folder shortcuts | Alt+F12 reopens recently visited local and archive folders in either panel. Insert locks a visit and Shift+Delete removes an unlocked visit. Ten persistent slots support direct save/recall and a keyboard-accessible management list. Concurrent sessions merge their updates. Recording can be turned off independently of startup directories. [Test](../tests/pty_folders.py) [Controls](../README.md#folder-history-and-shortcuts) · [Storage](../src/folders.rs) |
| 20 | Shipped | v0.16.0 | Optional automatic updates | Options offers a manual check and an opt-in daily background check. The prompt shows both versions, release notes and a link. Update now starts installation, Later postpones the offer, and Skip this version persists across restarts. Homebrew owns its upgrades. Standalone packages use a verified archive and an atomic switch. [Test](../tests/pty_updates.py) [Installation](install.md#updates-from-inside-farma) |
| 21 | Shipped | v0.17.0 | Far-compatible copy, delete and comparison | Mark A and B, leave the cursor on C. Shift+F5 copies C under a new name, [Shift+F6](../src/main.rs) renames C in place since v0.36.1, Shift+F8 deletes C according to the Trash setting, and Shift+Delete permanently deletes A and B after confirmation. Metadata comparison marks the newer side, both files on an equal-time size mismatch, and skips directories. [Test](../tests/pty_cursor_ops.py) [Comparison](../tests/pty_compare_plugins.py) |
| 22 | Shipped | v0.18.0 | Left and right location menus | Alt+F1 and Alt+F2 list mounted volumes for the left and right panel. Enter opens the selected root, preserving focus and the opposite panel. Esc cancels. [Terminal tests](../tests/pty_volumes.py) |
| 23 | Shipped | v0.19.0 | Selection, masks and sorting | Mark or unmark ranges with Shift and navigation keys, select by mask, invert or restore panel marks, and sort by extension. Panel filters, marking, local copy and Alt+F7 share include/exclude lists and [saved size and date filters](../src/filters.rs). F2 preserves [marks on saved files](../tests/pty_cursor_ops.py). [Terminal tests](../tests/pty_selection.py) |
| 24 | Shipped | v0.20.0 | Folder totals, Info and Tree panels | Ctrl+Q counts local and archive folders with cancellation. Ctrl+L shows filesystem space and Ctrl+T opens a lazy directory tree. [Terminal tests](../tests/pty_folder_panels.py) |
| 25 | Shipped | v0.21.0 | Open documents and histories | [Direct launch](../src/main.rs) opens a standalone viewer or editor. F12 switches live editors, viewers and panels. [F4](../src/screens.rs) rechecks a clean buffer against the file on disk. Alt+F8 recalls commands across restarts. Alt+F11 reopens local documents and archive members. Both lists support [locking and individual removal](../tests/pty_customization.py). Shift+F2 and Ctrl+Shift+S open Save As. [Terminal tests](../tests/pty_documents.py) |
| 26 | Shipped | v0.22.0 | Advanced Alt+F7 search | Search a folder tree, the current folder or selected folders. Include matching folders and archive members, search one, several or all six [text encodings](../src/search_matcher.rs), match whole words or search for hex bytes. [Terminal tests](../tests/pty_advanced_search.py) |
| 27 | Shipped | v0.23.0 | Command line, user menu and associations | Insert panel paths or marked names, complete a shell word, and run per-mask open/view/edit commands. F2 and associations share file substitutions and cancellable prompts. [Interactive editing](../src/customize.rs) adds nested menus, scoped keys and ordered mask rules. [Ctrl+G](../src/command_template.rs) runs a template once per marked local entry. [Terminal tests](../tests/pty_commands.py) |
| 28 | Shipped | v0.24.0 | Advanced viewing and editing | F3 reads mixed CR, LF and CRLF, wraps text, stores numbered bookmarks, supports continuous dumps and regex or hex searches, and hands a local file to the editor at the current position with [automatic or explicit decoding](../tests/pty_encoding.py). F4 adds bookmarks, clipboard cut/copy/paste, go-to-line, regex/replace-all, column blocks, Shift+F4 creation and selectable save line endings. [Terminal tests](../tests/pty_advanced_documents.py) |
| 29 | Shipped | v0.25.0 | File operations and metadata | Copy missing or newer files from a filtered selection to one or more local directories. [F5 conflicts](../src/copy.rs) support rename, append and job-scoped choices. Create symbolic or hard links and edit Unix mode, modification time and access time. [Copy](../tests/pty_advanced_copy.py) · [Links](../tests/pty_links.py) · [Attributes](../tests/pty_attributes.py) |
| 30 | Shipped | v0.26.0 | Plugin-provided panels | F6 in Find results opens a temporary panel with the current matches, marks and cursor. Results follow an editor save and reject external replacements. F11 opens independently installed providers that list folders, serve file bytes and may advertise optional writes. The external browser only lists and reads. [Panel](../src/temp_panel.rs) · [Protocol](plugins.md#install-a-panel-provider) · [Terminal tests](../tests/pty_temp_panel.py) |
| 31 | Shipped | v0.44.0 | [Thumbnail gallery](#thumbnail-gallery) | Browse local photos and video posters, compare two shots, then copy, move or delete the selection. [Panel](../src/panels/gallery.rs) · [Review](../src/panels/gallery/review.rs) · [Terminal tests](../tests/pty_gallery.py) |

### Thumbnail gallery

**v0.45.1** fixes Retina SVG framing and keeps the current image visible during frame uploads in the gallery and Quick View. [Ghostty checks](far-parity.md#verification-scope) · [Renderer](../src/quick_view/images.rs) · [Playback tests](../tests/pty_tgk.py)

**v0.45.0** extends item 31 with [optional TGK previews](install.md#optional-tgk-previews). Alt+6 starts or stops playback on the focused tile, enlarged image, full-screen image or comparison side. Quick View uses the same [worker](../src/preview/tgk.rs) and can start a video from a selected poster. [Frame and fallback tests](../tests/pty_tgk.py)

Choose **F9 → Left or Right → Thumbnails** for either panel independently. Keep the destination visible or display thumbnails on both sides. The grid uses the panel’s cursor, marks, sort order and filter. Folders and other file types stay reachable. [Controls](../README.md#review-photos-in-a-thumbnail-grid)

- **Local photo selection.** Navigate the grid with the arrows. Space toggles a mark. Insert marks or unmarks and advances. F3 enlarges the current image in its panel. Left and Right step through images. Esc returns to the grid on the same file. Preserve the destination and all marks while reviewing photos.
- **File operations.** F5 copies and F6 moves to the opposite panel. F8 follows the existing deletion setting. With A and B marked and C enlarged, these commands act on A and B. Shift+F8 targets C alone. Show the selection count, retain confirmation and cancellation, and keep the next photo ready after removing the current one.
- **Rendering.** Alt+=, Alt+- and Alt+0 adjust the grid or zoom the enlarged picture. [Background decoding](../src/preview.rs) respects camera orientation and keeps a bounded cache of visible thumbnails. [Rendering](../src/quick_view/images.rs) supports multiple native images and the cell fallback. The [gallery PTY](../tests/pty_gallery.py) covers scrolling through 10,000 entries, refresh, malformed photos and a narrow Japanese terminal. Throughput with 10,000 distinct photos remains unmeasured.
- **Full-screen review.** Alt+4 opens a local photo or video poster from a list, the grid or the F3 view. Keep marking and file actions available. Esc returns to the previous layout. Both review commands are also in F9 → Files. [Key bindings](../src/settings.rs) · [Dispatch](../src/main.rs)
- **Compare two shots.** Alt+5 shows two marked files in panel order, even when a third file has focus. With one mark, pair it with a different current file. Keep both visible as the user changes marks. Tab switches focus. Zoom applies to both. Stack the images in narrow terminals. Esc restores the original cursor and layout. [Comparison and navigation](../src/panels/gallery/review.rs)
- **Media.** [Scaled JPEG decoding and row sampling for PNG](../src/preview/photos.rs) cover large photos. Use libheif for HEIC, LibRaw for camera RAW and [FFmpeg](../src/preview/video.rs) for the first video frame. Reuse open files, cancel off-screen requests and keep missing tools local to the affected preview. [Limits](plugins.md#gallery-media) · [Real decoder tests](../tests/pty_gallery_media.py)

## Plugin roadmap

P01–P10 are built in and enabled by default. Docker and Kubernetes use the installed command-line clients. P11 and P12 describe proposed workflows and their acceptance checks. [Plugin registry](../src/plugins.rs) · [Plugin guide](plugins.md)

| ID | Status | Release | Feature | Workflow | Dependencies and checks |
| --- | --- | --- | --- | --- | --- |
| P01 | Shipped | v0.27.0 | Docker explorer | F11 → Docker lists contexts and containers. F3 shows image, state, ports and a bounded log snapshot. | The [worker](../src/docker.rs) passes the chosen context and full container ID. [Tests](../tests/pty_docker.py) cover duplicate names across contexts, daemon failure, cancellation and reading a stable log across chunks. [Contexts][docker] · [Logs][dockerlogs] |
| P02 | Shipped | v0.28.0 | Kubernetes explorer | Browse context → namespace → pod → container. F3 shows pod conditions and recent current or previous container logs. | The [worker](../src/kubernetes.rs) passes context and namespace to kubectl and respects RBAC. [Tests](../tests/pty_kubernetes.py) cover reused pod names, UID changes, restarts, denied logs and keeping the current context. [Contexts][kube] · [Logs][kubelogs] |
| P03 | Shipped | v0.29.0 | AI agent run inbox | F11 → AI agent runs opens exports in the active local folder. F3 reads tasks, transcripts, changed files and proposed diffs offline. | Each run has a [local manifest](plugins.md#ai-agent-runs). Duplicate titles retain distinct folder identities. Incomplete runs and missing files leave other artifacts accessible. Path checks confine reads to the run. [Sample](agent-runs/example/run.json) · [Provider](../src/agent_runs.rs) · [Tests](../tests/pty_agent_runs.py) |
| P04 | Shipped | v0.30.0 | Process inspector | F11 → Processes lists local processes. Filter by name or PID, press F3 to inspect ownership, elapsed time and resource use, or F5 to refresh. | [Native collectors](plugins.md#process-inspector) check PID and start time around each read. [Tests](../tests/pty_processes.py) exercise a live exit and simulated PID reuse. Container processes remain a future Docker view. Inspired by [ProcList][proclist]. |
| P05 | Shipped | v0.31.0 | Recursive comparison panel | F11 → Recursive comparison lists left-only, right-only and changed relative paths. Press F4 for depth and marked roots. Reveal either side with ← or →. | The [worker](../src/panels/compare/recursive.rs) pins both root identities and compares file bytes and symlink targets. [Terminal tests](../tests/pty_recursive.py) cover nested paths, repeated names, loops, stale entries and cancellation. |
| P06 | Shipped | v0.32.0 | Batch rename | F11 → Batch rename previews the marked entries or cursor item. F4 chooses a rule, F6 changes its scope and F2 applies it. | The [worker](../src/file_ops/batch.rs) checks collisions on the active volume and stages swaps and case-only renames. [Terminal tests](../tests/pty_batch.py) cover cancellation, an occupied target, duplicate outputs and a replaced source. Inspired by [FileCase][filecase]. |
| P07 | Shipped | v0.33.0 | Editor actions | F4 → F11 matches brackets, selects their contents, converts case or reflows text. A configured extension can propose a selection or replacement. | The [editor](../src/editor/actions.rs) checks the revision and UTF-8 range before applying a [proposal](../src/editor_plugins/actions.rs). [Terminal tests](../tests/pty_actions.py) cover Unicode, undo, stale and out-of-range replies and cancellation. |
| P08 | Shipped | v0.33.0 | Named commands and macros | Start recording from F2 or press Ctrl+. to record up to 64 panel actions per macro. Name it and replay from F2 or a [configured shortcut](../README.md#panel-macros). | [Playback](../src/macros.rs) checks the active panel and dispatches [action IDs](../src/settings.rs). [Terminal tests](../tests/pty_actions.py) replay three actions after restart and remapping, and check dialog and archive stops. |
| P09 | Shipped | v0.34.0 | SFTP workspace | F11 → SFTP lists named OpenSSH profiles. Enter browses folders, F3 views files and F5 downloads regular files to a local directory. Tab then F5 uploads from that directory. F4 and F8 manage an encrypted password on the profile. | [SFTP](../src/sftp.rs) reuses one connection and requires a known host key. [Farma Safe](../src/safe.rs) separates credentials by protocol and profile. [Tests](../tests/pty_sftp.py) cover key and password logins, changed host keys, drops, cancellation, source changes and local collisions. [Upload tests](../tests/pty_sftp_upload.py) cover failed writes, rollback and recovery. Recursive transfers remain open. |
| P10 | Shipped | v0.35.0 | Saved working sets | F2 or Alt+Shift+F2 saves the temporary panel. F11 → Working sets restores the rows, order, cursor and marks on either side. | [Storage and validation](../src/temp_panel/working_sets.rs) preserve raw paths and archive identities. [Terminal tests](../tests/pty_working_sets.py) cover restarts, changed archives, missing and replaced files, marked copies, cancellation and concurrent updates. |
| P11 | **Planned** | — | Interactive AI agent | In the panel or editor, ask a configured local agent to explain marked files or a selected block. Show the proposed input, accept streamed progress and cancel a run. Store an opted-in transcript for P03. | Add contextual commands, explicit input selection and cancellable long-lived sessions. An ACP adapter is one option. A fixture agent must receive only the approved text through the host, handle cancellation and leave the editor unchanged. Exclude Safe credentials and test that the default run saves no transcript. Keep filesystem and terminal tool grants explicit. [Agent Client Protocol][acp] |
| P12 | **Planned** | — | Review and apply an agent patch | Open a proposed diff from P03 or P11, inspect individual hunks and apply selected edits to an open buffer. | Reuse P07 revision checks and undo. Begin with a single open document. Test a rejected hunk, a buffer changed after generation and accepted Unicode edits that undo together. Start with a local P03 fixture. Cancel must leave the buffer unchanged and writing to disk requires a separate save. Multi-file publication needs its own transaction design. |

## What a plugin can do today

| Farma entry point | Shipped behavior and design consequence |
| --- | --- |
| F11 → provider → Enter → F3 | A discovered executable lists directories and serves file bytes using opaque IDs. A fresh process handles each list or read operation. IDs must survive a restart. The host pages up to 128 rows at a time, caps each directory at 10,000 rows and each file at 64 MiB, and reads in 64 KiB chunks. Requests normally have a two-second deadline. Kubernetes calls allow 12 seconds. The operation budget is 30 seconds. Use finite snapshots for logs. `panel.write` is an advertised capability only. [Protocol](plugins.md#panel-protocol-10) · [Host implementation](../src/panel_provider.rs) |
| F11 → SFTP | The [built-in browser](../src/provider_browser.rs) keeps a private OpenSSH subsystem alive until you return to the profiles or close the panel. F5 uses the copy worker in both directions. Only the [upload worker](../src/sftp/upload.rs) writes remote files. External providers have no access to the [Safe API](plugins.md#sftp-workspace-and-farma-safe). |
| F11 → Recursive comparison or Batch rename | Farma handles these [built-in commands](../src/provider_browser.rs) directly. P05 compares full or marked local trees to a chosen depth. P06 uses host file operations after preview and confirmation. They do not grant external providers write access. |
| Temporary panel → F2 and F11 → Working sets | The host stores the displayed order and original file identities. Reopening a set rechecks each result without calling the provider. [Saved working sets](plugins.md#saved-working-sets) |
| Alt+F7 results → F6 | A bundled provider orders a snapshot of search hits. Farma retains the source paths and archive identities, so F3, F4 and F5 can act on the originals. Those operations are specific to this integration. The general provider browser supports navigation and reading. [Temporary panel](../src/temp_panel.rs) · [Generic browser](../src/provider_browser.rs) · [Terminal test](../tests/pty_temp_panel.py) |
| Ctrl+Q, F3 and F4 | A discovered previewer receives a bounded file prefix and returns text. The bundled example handles CSV/TSV. F3/F4 share built-in syntax coloring. F4 also accepts an explicitly configured highlighter and Rust LSP completion. F4 → F11 runs built-in editor actions and lets a configured extension propose one change to selected text. [Preview and editor contracts](plugins.md) · [Packaged examples](../examples/plugins/) |
| F2 user menu and associations | F2 manages nested commands for selected local files and records named sequences of panel actions. Macros exclude shell commands and prompt responses. External executables run with the user’s OS permissions. [Command substitutions](../src/command_template.rs) · [Registry](../src/plugins.rs) |

Far exposes separate entry points for plugin metadata, panel listings, file transfers and editor input. For example, Find Files passes a list to a plugin, and TmpPanel stores the group for subsequent panel operations. [Far SDK][sdk] · [Find results handler][find] · [TmpPanel implementation][tmpcpp]

## Far Manager plugin inventory

Of the **16 plugins** in the pinned Far Group nightly build (`70bbc268`), Farma v0.45.1 covers the core SameFolder workflow and part of 12 others. AutoWrap remains open. DrawLine and HlfViewer are deferred. These are the first 16 rows below. Other rows cover separately packaged or source-only projects. The local `Far-Manager/` sample mixes several projects, including a far2l Hexitor adaptation. The inventory excludes the wider third-party catalog. [Source provenance](source-map.md) · [Nightly build][nightly] · [Main plugins][build] · [Older packaging][old] · [Upstream tree][tree]

**Available** covers the stated workflow through a Farma action. **Partial** means Farma covers part of the Far workflow. **Planned** points to a numbered proposal for the main workflow. **Open** means no numbered item covers it yet. **Deferred** identifies a possible later addition. These comparisons do not add tasks to the 43-item count.

| Far plugin | Coverage | Far workflow | Farma support and gaps |
| --- | --- | --- | --- |
| [Align][align] | Partial · P07 | Reflow or justify a selected editor block to a margin. | P07 reflows a paragraph or linear selection at 72 columns. Justification and configurable margins remain open. |
| [ArcLite][arclite] | Partial | Browse archives, extract files and configure archive creation or updates. | Farma already browses several formats, creates archives and updates ZIP. Extend the existing archive worker when a particular format or operation is needed. [Formats and limits](plugins.md#archive-semantics) |
| [AutoWrap][autowrap] | Open | Insert line breaks while typing past a margin, with per-file masks. | F3 wraps displayed text. Automatic hard breaks in F4 by file mask remain a separate follow-up to P07. |
| [Brackets][brackets] | Partial · P07 | Jump to a matching delimiter or select the enclosed text. | P07 matches five fixed pairs in F4. Configurable delimiters remain open. |
| [Compare][compare] | Partial | Compare panels with options such as recursion and maximum depth. | Ctrl+Alt+D compares one level. P05 compares local trees or marked roots with an optional depth limit. Ignoring whitespace remains open. [Comparison worker](../src/panels/compare.rs) |
| [DrawLine][drawline] | Deferred | Draw intersecting single or double box lines inside the editor. | Drawing would require interactive movement beyond the single selection in P07. |
| [EditCase][editcase] | Partial · P07 | Change case on the current word or selected text. | P07 handles upper and lower case, including Unicode expansion and undo. Title case remains open. P06 changes filenames. |
| [EMenu][emenu] | Partial | Invoke Explorer’s context menu for marked files or folders. | Enter already opens a local file externally and associations supply per-mask commands. Consider native macOS/Linux “Open with” choices if users need more than those hooks. |
| [FarCmds][farcmds] | Partial | Use prefixes for operations such as opening a viewer, editing, navigating or creating links. | Farma has a shell prompt, associations and F2 substitutions. P08 covers replaying actions. Far-style command prefixes remain open. |
| [FileCase][filecase] | Partial | Change filename and extension case independently for marked entries. | P06 previews a rule for the full name, stem or extension. Independent simultaneous rules, title case and recursive renaming remain open. [Rules and limits](plugins.md#batch-rename) |
| [HlfViewer][hlfviewer] | Deferred | Preview Far help files and topics while editing them. | F1 already shows Farma help. Defer an HLF-specific renderer until importing Far help becomes a goal. |
| [LuaMacro][luamacro] | Partial | Bind and run context-sensitive macros through Lua. | Farma supports key bindings and F2 commands. P08 records and replays named sequences on local panels. Running existing Lua macros would require a separate compatibility layer. |
| [Network][network] | Partial | Browse a Windows network and map or unmap shares. | Alt+F1/F2 already lists mounted volumes. P09 browses unmounted SFTP resources. Windows drive-letter mapping has no direct Unix equivalent. |
| [ProcList][proclist] | Partial | Browse running processes, inspect them in F3 and terminate selected processes. | P04 provides a read-only F11 process list and F3 details. A signal action needs a fresh identity check and a host confirmation. |
| [SameFolder][samefolder] | Available | Open the source directory on the other side and position the cursor on the same entry. | Ctrl+Alt+S or F9 → Commands → Same folder works in local and archive panels. The opposite listing must show the name for the cursor to match. [Host action](../src/panel_controls.rs) · [Tests](../tests/pty_panel_controls.py) |
| [TmpPanel][tmppanel] | Partial | Collect files from several directories and work on them as one group, including file lists. | Search-to-panel shipped in v0.26.0. P10 saves and restores named lists and their marks. Import and export of Far text lists remain open. |
| [FarColorer][colorer] | Partial | Use separately distributed highlighting schemes in the editor. The nightly fetches the plugin and schemes. | Farma’s built-in offline coloring and configurable editor highlighter cover the main use case. Track concrete grammar gaps before porting scheme compatibility. [Farma highlighting](../src/editor_plugins/syntax.rs) |
| [NetBox][netbox] | Partial · P09 | Browse remote files over SFTP, SCP, FTP, WebDAV or S3 through a separately distributed network client. The nightly fetches its release. | P09 supports SFTP browsing, viewing and transfers of regular files in both directions. Remote editing, folders and other protocols remain open. [NetBox project][netbox-project] |
| [FTP][ftp] | Deferred | Treat an FTP server as a file panel, including transfers and directory operations. | The older packaging script builds it separately. Farma Safe can store FTP and FTPS credentials. Network access over those protocols remains deferred. |
| [MultiArc][multiarc] | Partial | Browse archives through format definitions and external archivers. | Separately packaged by the older script. Farma already confines archive reads and staged extraction. Evaluate a new adapter per missing format. |
| [MacroView][macroview] | Deferred | Browse, edit, export and organize Far macros. | Its build invocation is commented out in the older packaging script. P08 lists saved macros in F2. Editing and exporting them remain open. |
| [NewArc][newarc] and [NewArc.Ex][newarcex] | Deferred | Explore alternative archive-module APIs and format backends. | Source projects outside the main nightly plugin list. Useful references if Farma later exposes a public archive-provider API. |
| [HelloWorld][hello] | Partial | Build a minimal Far plugin as a developer example. | Farma ships [two examples](../examples/plugins/) and an [independent test provider](../tests/pty_temp_panel.py). A standalone minimal panel tutorial remains open. |

## Verification

The [maintenance checks](far-parity.md#maintenance-checks) cover fixes already shipped for stale deletion confirmations, ZIP timestamps and FFmpeg last-frame previews. See the [v0.45.1 audit](far-parity.md#verification-scope) for checks repeated in this review. The platform results below come from their respective feature and release runs.

The comparison and plugin terminal tests copy marked differences in both directions, compare an archive with a folder, cancel a large comparison, and install a separate preview provider into a fresh profile. They exercise F11 reload, invalid manifests, failed launches and the built-in fallback. [Comparison and plugin tests](../tests/pty_compare_plugins.py)

Alt+F7 met the 50 ms navigation target during a 10,000-file search on macOS and Linux. The terminal tests exercise panel sorting and masking through F5, and viewer search and byte jumps on a multi-gigabyte sparse file. [Search measurements](benchmark-gates.md#navigation-during-search) · [Panel and viewer tests](../tests/pty_panel_viewer.py)

The media tests check WebP/GIF decoding, pixel uploads and cleanup, zoom, color changes while seeking, and the path passed to an external player. A 512 MiB test video verifies that the helpers read the original file. [Media terminal tests](../tests/pty_media.py)

File-operation tests exercise F8 recovery, confirmed permanent deletion, collisions and cancellation during a cross-drive folder move. Release checks also filled a disposable APFS volume on macOS and a size-limited tmpfs on Linux. Both retained the source file with its original SHA-256 and removed the staged copy. Cancelling an APFS move immediately after publication left all 1,280 destination files byte-identical and reported the originals that remained. [File-operation terminal tests](../tests/pty_file_ops.py)

The [encoding tests](../tests/pty_encoding.py) exercise viewing and conversion through the keyboard. The [archive writer tests](../tests/pty_pack.py) check member names and bytes with independent readers, cancellation, collisions, missing RAR helpers and the Japanese format selector. The [archive reader tests](../tests/pty_archive_formats.py) use real archives and check names, extracted bytes and cancellation. [Far shortcuts](https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4)

The [Git tests](../tests/pty_git.py) cover search by hash and message, detached and unborn HEAD, bare repositories, linked worktrees, missing Git and cancellation. The [updater tests](../tests/pty_updates.py) use disposable profiles, release feeds and installation prefixes to check consent, skip persistence, disabled checks, cancellation, integrity failures and Homebrew routing.

### Plugin delivery notes

- **Test Docker and Kubernetes resource identity separately.** Have a fixture CLI record its arguments and return two pages of resources, delayed replies and failures. Freeze resource membership for each listing and log bytes for each read so offsets stay meaningful. Exercise actual Docker on macOS and Linux and a disposable Kubernetes cluster when qualifying a release. Distinguish fixture coverage from live integrations. Project only the status fields the UI uses. Container environment values, kubeconfig credentials and Kubernetes Secrets stay outside the proposed views.
- **Keep daily file browsing independent of optional tools.** Discover manifests on demand. Start Docker or kubectl only when its provider is invoked. The inbox reads exports without launching an agent. Offer a usable diagnostic when a helper is missing. If realistic cold starts exceed the current deadline, measure them and extend the protocol explicitly. Snapshot viewing can ship ahead of live log streaming.
- **Treat generated changes like editor input.** A trusted local executable has the account’s permissions even when its manifest advertises reads only. Host-side input selection governs what Farma sends. Strong filesystem or network isolation would require a separately restricted process. Keep transcripts and logs as data and route proposed changes through the review UI.
- **Test the terminal entry point.** Extend the existing independent-provider PTY on macOS and Linux. Include repeated names, Esc during an operation and restoration of the original panel. New UI text ships in English, Russian, Ukrainian, Japanese, Spanish, German, Italian and Swedish, including narrow-terminal checks. [Provider PTY](../tests/pty_temp_panel.py) · [Project instructions](../AGENTS.md)

[nightly]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/misc/nightly/build.sh
[build]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/misc/nightly/plugins.sh
[old]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/misc/nightly/old_plugins.sh
[sdk]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/plugin.hpp#L3299
[find]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/findfile.cpp#L2854
[tmpcpp]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/tmppanel/TmpClass.cpp#L264
[align]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/align/AlignEng.lng
[arclite]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/arclite/arclite_eng.hlf
[autowrap]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/autowrap/AutoWrap.cpp
[brackets]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/brackets/BrackEng.hlf
[compare]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/compare/CmpEng.hlf
[drawline]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/drawline/DrawEng.hlf
[editcase]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/editcase/ECaseEng.hlf
[emenu]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/emenu/EMenuEng.hlf
[farcmds]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/farcmds/FARCmdsEng.hlf
[filecase]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/filecase/CaseEng.hlf
[hlfviewer]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/hlfviewer/HlfViewerEng.hlf
[luamacro]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/luamacro/keymacro.lua
[network]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/network/NetEng.hlf
[proclist]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/proclist/ProcEng.hlf
[samefolder]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/samefolder/SameFolderEng.hlf
[tmppanel]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/tmppanel/TmpEng.hlf
[colorer]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/misc/nightly/colorer.sh
[netbox]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/misc/nightly/netbox.sh
[ftp]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/ftp/FtpEng.hlf
[multiarc]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/multiarc/arceng.hlf
[macroview]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/macroview/MacroEng.hlf
[hello]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/helloworld/HelloWorld_eng.hlf
[tree]: https://github.com/FarGroup/FarManager/tree/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins
[newarc]: https://github.com/FarGroup/FarManager/tree/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/newarc
[newarcex]: https://github.com/FarGroup/FarManager/tree/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/newarc.ex
[farma]: https://github.com/mpakus/farma/tree/v0.45.1
[netbox-project]: https://github.com/michaellukashov/Far-NetBox
[docker]: https://docs.docker.com/reference/cli/docker/context/
[dockerlogs]: https://docs.docker.com/reference/cli/docker/container/logs/
[kube]: https://kubernetes.io/docs/concepts/configuration/organize-cluster-access-kubeconfig/
[kubelogs]: https://kubernetes.io/docs/reference/kubectl/generated/kubectl_logs/
[acp]: https://agentclientprotocol.com/protocol/v1/overview

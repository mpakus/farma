# Farma feature plan

At v0.26.1, items 1 and 3–30 have shipped. Item 2, preview diagnostics, is partial. Order numbers stay fixed across releases. The full Far comparison records additional gaps and their dependencies, including additional panel modes, command customization, macros and virtual panels. [Compatibility audit](far-parity.md)

| Order | Feature | First complete workflow | Effort | Status in v0.7.0 |
| --- | --- | --- | --- | --- |
| 1 | Alt+F7 file and content search | Search a local directory tree by filename mask, literal content, or both. Browse results while the search runs, open one with F3 or F4, reveal it in its folder, or mark several and copy them with F5. Cancel while the panels remain responsive. | Medium–large | Done |
| 2 | Preview diagnostics | Show which preview helper failed, its path and a repair hint. Run `farma --doctor` to check FFmpeg, ffprobe and Poppler before opening a file. | Small | Partial · missing-helper messages exist. The diagnostic command is planned. |
| 3 | Panel sorting, filtering and selection by mask | Sort by size or modification time, toggle hidden entries and mark every file matching a mask for F5. Preserve the cursor and marks across sorting. | Medium | Done |
| 4 | Search inside the F3 viewer | Find text in a multi-gigabyte log, step through matches in either direction and jump to a byte offset with bounded memory use. | Medium | Done |
| 5 | Video previews and playback | Inspect frames from the beginning, middle and end, step through a clip or open it in the preferred player. Preview large local videos without copying the entire file to scratch space. | Medium | Done · start, midpoint, end, frame stepping and external playback. |
| 6 | Sharper image previews | Add WebP and GIF, zoom and fit-to-panel. Display pixels in graphics-capable terminals and retain character-cell previews over SSH and in other terminals. | Medium | Done · WebP/GIF first frame, zoom, fit, native pixels and cell fallback. |
| 7 | Move to Trash | Recover deleted local files through macOS or Linux Trash. Offer permanent deletion explicitly and indicate when a filesystem cannot use Trash. | Medium | Done · F8 moves local selections to system Trash. Shift+Delete confirms permanent deletion in v0.17.0. |
| 8 | Move folders across drives | Use F6 to move a directory across filesystems. Verify copied entries before removing their sources and report what remains after cancellation or a full disk. | Large | Done · staged and verified folder moves, collision handling and source-retention reports. |
| 9 | Compare the two panels | Mark one-sided files and differences in size or modification time, optionally compare contents, then review and copy selected differences with F5. | Medium | Done · Ctrl+Alt+D compares visible entries in local and archive panels. Esc preserves the previous marks. P05 adds [recursive comparison](plugins.md#recursive-comparison) for two local folders in F11. |
| 10 | F11 plugin menu and discovery | List installed plugins, supported file types and startup errors. Exercise discovery with an independently installed preview plugin. | Large | Done · F11 discovers preview providers, lists configured editor services and shows errors. F5 reloads the registry. [Batch rename](plugins.md#batch-rename) is a built-in F11 command from v0.32.0 (P06). |

## Completed in v0.9.0

| Order | Feature | Shipped behavior |
| --- | --- | --- |
| 11 | Open a local file with Enter | Launches the default desktop application with a single absolute path and reports launcher failures. Directories and supported archives open in the panel. |
| 12 | Confirm deletion with Delete | Delete and F8 share the same configurable panel action. It confirms moving local entries to Trash or removing ZIP members. Marks take precedence over the cursor. In v0.26.1, Backspace shares this binding and both keys erase left when editing a command. [Terminal test](../tests/pty_panel_open.py) |

## Completed in v0.10.0

| Order | Feature | Shipped behavior |
| --- | --- | --- |
| 13 | Select the F3 text encoding | Shift+F8 chooses UTF-8, UTF-16 LE/BE, Windows-1251 or CP866. Searches use the selected encoding. Text and hex share original byte positions. |
| 14 | Convert and save from F4 | Shift+F2 opens Save As. F8 selects the output encoding. Convert the current file or write a new copy, preserving line endings and rejecting lossy conversions. |

The terminal regression covers viewing and converting encoded files through the keyboard. [Encoding tests](../tests/pty_encoding.py) · [Far Manager shortcuts](https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4)

## Completed in v0.11.0

| Order | Feature | Shipped behavior |
| --- | --- | --- |
| 15 | Create ZIP, TGZ or RAR archives | Shift+F1 (Shift+F5 before v0.17.0) packs marked files and directory trees, or the cursor item, into the opposite local folder. F6 selects the writer. ZIP and TGZ are built in. RAR uses the installed `rar` command. Esc cancels the job and existing destinations are preserved. |

The terminal suite checks member names and bytes with Python’s ZIP and TAR readers and, when given `--rar-dir`, libarchive’s `bsdtar`. It also checks cancellation, destination collisions, missing or failed RAR helpers and the format selector in Japanese. [Archive tests](../tests/pty_pack.py) · [Writer decision](plugins.md#archive-creation)

## Completed in v0.12.0

| Order | Feature | Shipped behavior |
| --- | --- | --- |
| 16 | Browse and extract popular archive formats | Enter opens 7z, single-volume RAR4/5, TAR.XZ and TAR.BZ2 in a read-only panel. F3 reads a member and F5 extracts selections with the existing collision prompts and cancellation. The worker reports encryption and unsupported variants. |

Terminal tests open real archives, check extracted bytes and filenames, and cancel an active extraction. Worker tests exercise path confinement, size limits, changed sources, encrypted headers and split RAR volumes. [Archive reader tests](../tests/pty_archive_formats.py) · [Format capabilities](../README.md#create-an-archive)

## Completed in v0.13.0

| Order | Feature | Shipped behavior |
| --- | --- | --- |
| 17 | Preview Git repositories, browse branches and search commits | Ctrl+Q previews a selected repository. Ctrl+G focuses its read-only history. B selects a branch, / searches by commit message or hash, and Enter opens commit details. History pages stay on the selected tip while browsing. |

The terminal suite covers local branches, paging, literal searches in commit bodies, hash reachability, detached HEAD, unborn branches, bare repositories, linked worktrees, missing Git and cancelling a slow helper. [Git preview tests](../tests/pty_git.py) · [Backend comparison](benchmark-gates.md#git-preview-backend)

## Completed in v0.14.0

| Order | Feature | Shipped behavior |
| --- | --- | --- |
| 18 | Fast find in the current panel | Ctrl+F or a free Alt+character starts incremental, case-insensitive filename lookup. Cycle through matching visible entries in either direction, including inside archives. Wildcards, directory-only lookup and bracketed paste work. Marks and panel order are preserved. |

The parity audit prioritizes daily navigation. Fast find uses the existing listing in both local and archive panels. Item 19 adds persistent navigation state. Multi-document screens and virtual panels need broader changes to the document and provider models. [Upstream help and remaining gaps](far-parity.md#scope-and-implementation-order) · [Terminal regression](../tests/pty_fast_find.py)

## Completed in v0.15.0

| Order | Feature | Shipped behavior |
| --- | --- | --- |
| 19 | Persistent folder history and folder shortcuts | Alt+F12 reopens recently visited local and archive folders in either panel. Ten persistent slots support direct save/recall and a keyboard-accessible management list. Concurrent sessions merge their updates. Recording can be turned off independently of startup directories. |

[Controls](../README.md#folder-history-and-shortcuts) · [Profile storage](../src/folders.rs) · [Restart and concurrency tests](../tests/pty_folders.py)

## Completed in v0.16.0

| Order | Feature | Shipped behavior |
| --- | --- | --- |
| 20 | Optional automatic updates | Options offers a manual check and an opt-in daily background check. The prompt shows both versions, release notes and a link. Update now starts installation, Later postpones the offer, and Skip this version persists across restarts. Homebrew owns its upgrades. Standalone packages use a verified archive and an atomic switch. |

The terminal suite uses a disposable profile, release feed and installation prefixes. It checks all three decisions, a new release after a skip, disabled checks, cancellation, download and integrity failures, and package-manager routing on macOS and Linux. [Terminal tests](../tests/pty_updates.py) · [Installation guide](install.md#updates-from-inside-farma)

## Far Manager compatibility milestones

| Order | Feature | First complete workflow | Status |
| --- | --- | --- | --- |
| 21 | Far-compatible copy, delete and comparison | Mark A and B, leave the cursor on C. Shift+F5 copies C under a new name, Shift+F8 deletes C according to the Trash setting, and Shift+Delete permanently deletes A and B after confirmation. Metadata comparison marks the newer side, both files on an equal-time size mismatch, and skips directories. | Done in v0.17.0 |
| 22 | Left and right location menus | Alt+F1 and Alt+F2 list mounted volumes for the left and right panel. Enter opens the selected root, preserving focus and the opposite panel. Esc cancels. [Terminal tests](../tests/pty_volumes.py) | Done in v0.18.0 |
| 23 | Selection, masks and sorting | Mark or unmark by mask, invert or restore panel marks, and sort by extension. Panel filters and Alt+F7 share include/exclude lists. [Terminal tests](../tests/pty_selection.py) | Done in v0.19.0 |
| 24 | Folder totals, Info and Tree panels | Ctrl+Q counts local and archive folders with cancellation. Ctrl+L shows filesystem space and Ctrl+T opens a lazy directory tree. [Terminal tests](../tests/pty_folder_panels.py) | Done in v0.20.0 |
| 25 | Open documents and histories | F12 switches live editors, viewers and panels. Alt+F8 recalls commands across restarts. Alt+F11 reopens local documents and archive members. Shift+F2 and Ctrl+Shift+S open Save As. [Terminal tests](../tests/pty_documents.py) | Done in v0.21.0 |
| 26 | Advanced Alt+F7 search | Search a folder tree, the current folder or selected folders. Include matching folders and archive members, choose a text encoding, match whole words or search for hex bytes. [Terminal tests](../tests/pty_advanced_search.py) | Done in v0.22.0 |
| 27 | Command line, user menu and associations | Insert panel paths or marked names, complete a shell word, and run per-mask open/view/edit commands. F2 and associations share file substitutions and cancellable prompts. [Terminal tests](../tests/pty_commands.py) | Done in v0.23.0 |
| 28 | Advanced viewing and editing | F3 wraps text, stores numbered bookmarks, searches hex bytes and hands a local file to the editor at the current position. F4 adds go-to-line, regex/replace-all, column blocks, Shift+F4 creation and selectable save line endings. [Terminal tests](../tests/pty_advanced_documents.py) | Done in v0.24.0 |
| 29 | File operations and metadata | Copy missing or newer files from a filtered selection to one or more local directories. Create symbolic or hard links and edit Unix mode, modification time and access time. [Copy](../tests/pty_advanced_copy.py) · [Links](../tests/pty_links.py) · [Attributes](../tests/pty_attributes.py) | Done in v0.25.0 |
| 30 | Plugin-provided panels | F6 in Find results opens a temporary panel with the current matches, marks and cursor. F11 opens independently installed providers that list folders, serve file bytes and advertise optional writes. [Panel](../src/temp_panel.rs) · [Protocol](plugins.md#install-a-panel-provider) · [Terminal tests](../tests/pty_temp_panel.py) | Done in v0.26.0 |

[Item 21 keyboard and archive tests](../tests/pty_cursor_ops.py) · [Trash recovery](../tests/pty_file_ops.py) · [Comparison and cancellation](../tests/pty_compare_plugins.py)

## Verification

The post-v0.10.0 maintenance audit records fixes and tests for stale deletion confirmations, ZIP timestamps and FFmpeg last-frame previews. [Maintenance checks](far-parity.md#maintenance-checks-after-v0100)

The comparison and plugin terminal tests copy marked differences in both directions, compare an archive with a folder, cancel a large comparison, and install a separate preview provider into a fresh profile. They exercise F11 reload, invalid manifests, failed launches and the built-in fallback. [Comparison and plugin tests](../tests/pty_compare_plugins.py)

Alt+F7 met the 50 ms navigation target during a 10,000-file search on macOS and Linux. The terminal tests exercise panel sorting and masking through F5, and viewer search and byte jumps on a multi-gigabyte sparse file. [Search measurements](benchmark-gates.md#navigation-during-search) · [Panel and viewer tests](../tests/pty_panel_viewer.py)

The media tests check WebP/GIF decoding, pixel uploads and cleanup, zoom, color changes while seeking, and the path passed to an external player. A 512 MiB test video verifies that the helpers read the original file. [Media terminal tests](../tests/pty_media.py)

File-operation tests exercise F8 recovery, confirmed permanent deletion, collisions and cancellation during a cross-drive folder move. Release checks also filled a disposable APFS volume on macOS and a size-limited tmpfs on Linux. Both retained the source file with its original SHA-256 and removed the staged copy. Cancelling an APFS move immediately after publication left all 1,280 destination files byte-identical and reported the originals that remained. [File-operation terminal tests](../tests/pty_file_ops.py)

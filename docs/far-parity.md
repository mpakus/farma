# Far Manager compatibility in Farma

Farma covers the everyday two-panel workflow from selecting files through copying, moving, searching, viewing and editing them. The largest remaining differences are how users navigate many directories and documents, how they customize commands, and which operations a plugin can contribute. Matching a function key or a screen does not establish that it acts on the same files.

This is a source audit of [Farma 0.10.0][farma] against the [pinned Far Group Windows source][far]. The archive, Git preview and navigation rows include changes through v0.15.0. The comparison follows the official English help, core command handlers and selected bundled plugins. The local `Far-Manager/` checkout at `65c7f4a` contains 52 tracked files from several projects. Its panel, editor and command-line excerpts provide examples. Far Group supplies the reference for Far 3 behavior. far2l supplies the same-OS performance baseline. [Source inventory](source-map.md) · [Benchmark results](benchmark-gates.md)

The tables compare user workflows. **Available** means the stated workflow has a reachable Farma implementation. **Partial** identifies a specific remaining difference. **Missing** means no corresponding user command or provider was found in the audited version. The linked Rust files and terminal tests show where to check each claim. This audit did not include a live Windows Far session.

## Differences that affect the result of a command

| Action | Far Manager 3 | Farma behavior |
| --- | --- | --- |
| Compare two panels before copying | For like-named files with different write times, Far marks the newer side. Equal times with different sizes leave both marked. Directories are excluded. [Far comparison][compare] | Farma marks both sides of a differing pair, includes one-sided directories and offers a byte-content mode. Check the active side and its marks before F5. [Comparison worker](../src/panels/compare.rs) |
| Delete when the cursor and marks disagree | F8 uses the selection. Shift+F8 targets the cursor regardless of marks. Shift+Del bypasses the Recycle Bin. [Far deletion keys][delete] | Delete and F8 confirm Trash for local selections. **Shift+F8 confirms permanent deletion of the selection**. Inside a writable ZIP the confirmation removes members. [Dispatch](../src/main.rs) · [Trash fixtures](../tests/pty_file_ops.py) |
| Copy or archive the cursor item | Shift+F5 copies the cursor item regardless of marks. Shift+F1 invokes archive creation through a plugin. [Far service keys][service] | In v0.11.0 Shift+F5 creates ZIP, TGZ or RAR from the selection or current item. F5 copies to the other panel. [Panel bindings](../src/settings.rs) · [Archive tests](../tests/pty_pack.py) |
| Save As or switch documents | Shift+F2 opens editor Save As with encoding and line-ending choices. F12 lists open screens. [Far editor][editor] · [Screen switching][screens] | Shift+F2, F12 or Ctrl+Shift+S opens Save As. F8 chooses the output encoding. Existing line endings are preserved. The application holds one active viewer or editor. [Editor dispatch](../src/editor.rs) · [Document encoding](../src/document.rs) |

## Panels and file management

| Workflow | Status | Farma behavior and remaining Far workflow |
| --- | --- | --- |
| Local navigation and selection | Available | Two local panels, parent navigation with cursor restoration, panel swap, persistent startup directories, marks, editable destinations and default desktop opening. Files, directories and archive entries have separate Enter behavior. [Panel model](../src/panels.rs) · [Desktop launch and Delete tests](../tests/pty_panel_open.py) |
| Views, layout and mouse | Partial | Full and names-only views, Quick View, clickable menus, rows, dialogs and key bar. Far also offers configurable column sets and widths, independent panel sizing and visibility, wheel navigation and drag-to-copy/move. [Farma menu](../src/classic.rs) · [Mouse dispatch](../src/main.rs) · [Far panel layouts][layouts] |
| Fast find in the current panel | Available | Ctrl+F or a free Alt+character moves the cursor to matching visible names, including inside archives. The search wraps in either direction and leaves marks intact. Farma also accepts the arrow keys on terminals that cannot distinguish modified Enter. Transliteration is outside this workflow. [Far fast find][fast] · [Far matching loop][fast-cpp] · [Panel matching](../src/panels.rs) · [Terminal test](../tests/pty_fast_find.py) |
| Tree, Info and folder navigation | Missing | Far provides tree and Info panels, a folder finder, and drive/location menus. Farma can traverse mounted directories by path. [Far panel switching][panel-switch] · [Farma listing](../src/panels/listing.rs) |
| Sort, filter, mark and highlight | Partial | Sort by name, mtime or size and reverse the order. Toggle hidden entries, filter or mark with a case-sensitive `*` / `?` mask. Far adds extension and other sort keys, multiple sort criteria, sort groups, named masks, metadata filters, group deselection, inversion, restore-selection and user-defined highlighting rules. [Listing](../src/panels/listing.rs) · [Mask matcher](../src/search_worker.rs) · [Far sorting][sort] · [Far masks][masks] |
| Copy, move, rename, mkdir and delete | Available | F5–F8 implement the basic workflows with cancellable file jobs, collision handling, same-filesystem rename, verified cross-filesystem folder moves, Trash and explicit permanent deletion. Ordinary file copying preserves modification time and permission bits. Cross-device moves retain sources for unsupported layouts. [Copy implementation](../src/copy.rs) · [Directory moves](../src/file_ops/directory_move.rs) · [Operation tests](../tests/pty_file_ops.py) |
| Advanced operations and file metadata | Partial | Far’s copy dialog offers append, conditional overwrite, filters and multiple destinations. Far also exposes file attributes and time editing, interactive link creation, file descriptions and applying a command to each selected file. Farma copies symlinks and can invoke a shell. The dedicated metadata, link, description and batch-command dialogs are missing. Wipe semantics would need a separate filesystem-specific decision. [Far copy options][copy] · [File attributes][attr] · [Farma dialogs](../src/dialog_ui.rs) |
| Recursive search and result handling | Partial | Alt+F7 searches local regular files by name and literal content. Results can be marked, copied, opened or revealed while the worker runs. The result limit is 10,000. Far also searches within archives, searches for folders, offers scope and code-page choices, hex patterns and whole-word filtering, and can send results to a temporary panel. [Search worker](../src/search_worker.rs) · [Search PTY](../tests/pty_search.py) · [Far search][find] |
| Folder comparison | Partial | Local and archive panels support a cancellable, one-level comparison. Matched directories are skipped. Far’s directional marking rule is described above. Automatic recursive synchronization is a separate feature from either core comparison. [Comparison PTY](../tests/pty_compare_plugins.py) · [Far comparison][compare] |

## Viewing, editing and previews

| Workflow | Status | Farma behavior and remaining Far workflow |
| --- | --- | --- |
| F3 text and hex | Partial | Local files and archive members support bounded reads, horizontal scrolling, forward/backward literal search, byte jumps and syntax coloring. Shift+F8 selects the text encoding. Far also offers dump mode, selectable wrapping, text/hex-pattern and regular-expression search options, bookmarks and switching to the editor at the current position. [Viewer](../src/viewer.rs) · [Find controls](../src/viewer/find.rs) · [Encoding PTY](../tests/pty_encoding.py) · [Far viewer][viewer] · [Code-page dispatch][view-cp] |
| F4 editor and F2 save | Partial | Edit a local text file up to 8 MiB, use linear selection, undo/redo, literal find and single replacement, staged Save/Save As and conflict handling. F2 preserves the source encoding. Save As can convert among UTF-8, UTF-16 LE/BE, Windows-1251 and CP866. Remaining work includes selectable line endings on save, Shift+F4 create-by-name, rectangular blocks, regex/replace-all, bookmarks, go-to-line and reopening documents in a screen list. [Document](../src/document.rs) · [Editor](../src/editor.rs) · [Editor PTY](../tests/pty_editor.py) · [Conversion PTY](../tests/pty_encoding.py) · [Far editor][editor] · [Save As handler][edit-save] |
| Syntax and completion | Available | F3/F4 share 199 bundled syntax definitions. F4 supports buffer-word completion, an external highlighter and optional Rust LSP completion. These are portable services with their own interfaces. Reusing a Far editor plugin would require porting its integration. [Syntax detection](../src/syntax.rs) · [Editor services](../src/editor_plugins.rs) · [Syntax PTY](../tests/pty_syntax.py) |
| Ctrl+Q Quick View | Partial | Farma v0.13.0 also previews local Git history and branches through system Git. [Git controls](../README.md#preview-a-git-repository) File and archive-member previews include text, images with zoom, PDF pages, office text, video frames and external playback. Far’s folder Quick View also totals files, subfolders and sizes. Farma has no directory statistics view. Media decoding and terminal pixel rendering are Farma capabilities with separate helper requirements. The v0.10.0 binary still uses an option removed in FFmpeg 9. The working-tree fix uses per-stream frame timing. [Maintenance checks](#maintenance-checks-after-v0100) [Quick View](../src/quick_view.rs) · [Video helper](../src/preview/video.rs) · [Far Quick View][qview] |

## Shell, customization and extensions

| Workflow | Status | Farma behavior and remaining Far workflow |
| --- | --- | --- |
| Command line and F2 user menu | Partial | Captured shell commands run in the active local directory, foreground commands receive the terminal, and Ctrl+O shows output. F2 runs configured shell commands. Far adds command-line completion, inserting panel paths or marked names, menu subtrees and local menus, parameter prompts and per-file substitutions. [Console](../src/console.rs) · [Foreground PTY](../tests/pty_foreground.py) · [Far command line][cmd] · [Far user menu][user-menu] |
| History, bookmarks and screens | Partial | Alt+F12 recalls local and archive folders across sessions, and ten numbered shortcuts support direct jumps, reassignment and removal. Ctrl+digit is the terminal equivalent of Far’s RightCtrl+digit. Far additionally supports locking history entries, persistent command and document histories, and switching between open screens. [Upstream folder history](https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L2102) · [Far shortcut handler](https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/panel.cpp#L987) · [Folder controls](../src/folders/ui.rs) · [Terminal tests](../tests/pty_folders.py) |
| File associations | Partial | Enter uses the system opener for ordinary local files and handles supported archives internally. Far can assign per-mask commands for execution, view and edit, choose among matches and expand selection parameters. [Desktop launcher](../src/desktop.rs) · [Far associations][assoc] |
| Menus, options, help and launch modes | Partial | F9 menus, contextual F1 binding lists, TOML keymaps, eight interface languages, two startup paths, help/version and packaged installs are available. Far has a topic-based help browser, config dialogs for panels/editor/viewer/colors, `far:config`, and direct editor/viewer CLI launch modes. [Help](../src/help.rs) · [Settings](../src/settings.rs) · [CLI](../src/main.rs) · [Far help and switches][help] |
| Macros, clipboard and screen capture | Partial | Farma accepts bracketed paste and editor selection. Far also provides area-specific keyboard macro recording, assignment and replay, LuaMacro scripting, copying panel names/paths to the clipboard and a console screen grabber. A configurable shortcut dispatches one command in Farma. [Keymap](../src/settings.rs) · [Far macro engine][macro] · [Grabber][grabber] |
| Archives | Partial | Enter browses ZIP, TAR and TGZ with built-in readers. In v0.12.0 the worker also reads 7z, single-volume RAR4/5, TAR.XZ and TAR.BZ2 with system libarchive. F3, Quick View and F5 work on members. Shift+F5 creates ZIP, TGZ and RAR. ZIP also supports updates and deletion. Far’s ArcLite lists and extracts through `GetFindDataW` and `GetFilesW`. Remaining gaps include encrypted and multi-volume archives, nested archives, F4 write-back and transfers between archive providers. [Reader](../src/archive/native.rs) · [Extraction tests](../tests/pty_archive_formats.py) · [Writer](../src/zip_write/pack.rs) · [ArcLite][arclite] |
| F11, virtual panels and plugin commands | Partial | F11 discovers preview manifests, shows configured editor services, reports failures and reloads providers. A packaged CSV/TSV plugin demonstrates external preview. Far also lets plugins open panels, implement transfers, contribute commands in multiple contexts, handle input/events and show configuration dialogs. Missing examples include temporary file lists, FTP panels and process panels. A general file-provider API would unblock several of these. [Registry](../src/plugins.rs) · [Plugin contract](plugins.md) · [Far SDK][sdk] · [Bundled plugins][plugins] |

## Maintenance checks after v0.10.0

These fixes apply to builds from the updated source. The v0.10.0 release above remains the baseline.

| Workflow | Failure in v0.10.0 | Fix and regression check |
| --- | --- | --- |
| Local F8, Delete and Shift+F8 | A second program could replace a selected file while the confirmation was open. Answering Yes then acted on the replacement. | Capture the selected top-level entry before prompting and check its identity and metadata again in the worker. A changed item is reported as an error. The terminal test replaces a file before answering Yes for both Trash and permanent deletion. [File operations](../src/file_ops.rs) · [Terminal test](../tests/pty_file_ops.py) |
| Ctrl+Q, Alt+3 on video | The end position appeared on screen, but FFmpeg 9 rejected the decoding option and no last frame appeared. | Use per-stream passthrough timing when decoding the final frames. The terminal test checks the actual frame color at the start, middle and end. [Video helper](../src/preview/video.rs) · [Terminal test](../tests/pty_media.py) |
| ZIP create and update | Newly written entries received the ZIP default date of 1 January 1980. This could mark an archived file as different from its source during a panel comparison. | Write the source modification time for new and replaced entries using the same local-time conversion as panel comparison. DOS timestamps cover 1980–2107 at two-second precision. Unrepresentable dates use the ZIP default. Python independently reads the resulting member timestamps. [ZIP writer](../src/zip_write.rs) · [Terminal test](../tests/pty_rich.py) |

Verification used macOS on Apple silicon and Debian Linux ARM64 in Docker. The video PTY passed with FFmpeg 7.1 and 9.1 on macOS and 5.1.9 on Linux. The macOS 9.1 check generated its WebP fixture with a separate encoder and decoded previews with 9.1.

The deletion check covers the selected entries. Recursive deletion still enumerates a selected folder’s contents when the operation runs. Other outstanding product gaps include preview-helper diagnostics, additional archive formats and nested archives. [Numbered plan](PLAN.md)

## Scope and implementation order

1. **Track the existing roadmap.** Items 15–17 have shipped. The preview-helper diagnostic command in item 2 remains open. [Numbered plan](PLAN.md)
2. **Close daily navigation gaps.** Item 18 delivers in-panel fast find. Item 19 adds persistent folder history and shortcuts. A mount picker, directory totals and Info/Tree panels remain. Distinguish moving the cursor, changing directory and starting a recursive search in acceptance tests.
3. **Broaden selection and actions.** Centralize include/exclude masks before adding advanced search or per-mask associations. Test a marked file, a different cursor file and cancellation for each operation. Document existing shortcut conflicts before offering Far-compatible alternatives.
4. **Extend documents and plugins in dependency order.** A screen stack can preserve file position, selection and dirty buffers across F3/F4. A virtual-panel interface needs list, navigate, read and optional write operations before remote or nested panels. Use an independently installed test provider. Macro recording needs stable command identities and focus across those surfaces.

Far’s Windows drive letters, UNC paths, NTFS streams, reparse points, Windows console APIs, elevation and DLL ABI need individual portability decisions. Mounted volumes, Unix permissions and symlinks, desktop openers, platform Trash and subprocess plugins are the relevant macOS/Linux interfaces. Treat remote access, registry browsing or process management supplied by a particular plugin as a separately scoped provider. Performance comparisons use far2l on the same OS. The published copy-throughput and highlighted-editor memory gates still record misses for their measured builds. [Far plugin API][sdk] · [Measured gates](benchmark-gates.md)

[farma]: https://github.com/mpakus/farma/tree/v0.10.0
[far]: https://github.com/FarGroup/FarManager/tree/70bbc2685998ad13a4f2c60dd5743e10e3e970e1
[compare]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/filelist.cpp#L4403
[panel-switch]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/filepanels.cpp#L474
[arclite]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/arclite/plugin.cpp#L1550
[sdk]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/plugin.hpp#L3299
[plugins]: https://github.com/FarGroup/FarManager/tree/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins
[macro]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/macro.cpp
[grabber]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/grabber.cpp
[delete]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L771
[service]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L630
[editor]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L3151
[screens]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L4940
[layouts]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L4263
[fast-cpp]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/filelist.cpp#L3709
[fast]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L541
[sort]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L477
[masks]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L4564
[copy]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L4679
[attr]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L4077
[find]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L1709
[viewer]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L2855
[qview]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L1338
[cmd]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L566
[user-menu]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L2185
[history]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L2025
[assoc]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L2246
[help]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L191
[view-cp]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/viewer.cpp#L1783
[edit-save]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/fileedit.cpp#L1979

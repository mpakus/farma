# Changelog

## v0.45.1 · 2026-12-31

- Quick View and the gallery now show the whole SVG on Retina displays with TGK enabled. No shell-wide scale override is needed.
- Native image previews keep the previous frame visible while the next one uploads, preventing blank flashes during animations and video playback.

## v0.45.0 · 2026-12-31

- Set `FARMA_GRAPHICS=tgk` to use [Terminal Graphics Kit](docs/install.md#optional-tgk-previews) for local images in Quick View and the gallery. Preview AVIF, JPEG XL and simple SVG drawings. The focused GIF, animated WebP or APNG plays automatically.
- Press **Alt+6** to start or stop a silent video preview or toggle an animation. Quick View starts video at the selected frame. The gallery uses the focused tile or review side, independent of marks. **Ctrl+P** still opens the external player from Quick View.
- The original renderer remains the default and supplies fallback images and video posters. `farma --doctor` reports the optional `tg` path. All eight languages include the playback commands.

## v0.44.0 · 2026-12-15

- Choose F9 → Left or Right → Thumbnails to browse a local folder as a grid. Keep the destination in the opposite panel and use F5 or F6 to copy or move the files you mark.
- Press F3 to enlarge a photo inside its panel or Alt+4 to fill the terminal. Use the arrows to browse, Space to mark and Insert to mark and advance. F8 targets the selection. Shift+F8 targets only the current file.
- Press Alt+5 to compare two marked shots or one marked shot and the current file. Zoom both together, change marks and press Esc to return to the original cursor.
- Preview large JPEG and PNG files with built-in decoders. Optional libheif, LibRaw and FFmpeg tools add HEIC, camera RAW and video posters. Run `farma --doctor` to check helper paths. The new controls are available in all eight interface languages.

## v0.43.0 · 2026-12-14

- In F11 → SFTP, open the destination, press Tab to focus local files, mark files with Insert or Space and press F5. Confirm the remote profile and folder.
- Skip, rename or overwrite each existing file. Esc or Ctrl+C cancels the batch. Earlier completed files stay in place.
- Uploads check local and remote metadata and stage each regular file privately. Overwrites request owner-only permissions and briefly move the old file aside. If publication fails, Farma attempts to restore it. Check reported recovery paths after a disconnect or blocked rollback.
- All upload controls are translated into the eight interface languages. Recursive transfers and remote editing remain open.

## v0.42.0 · 2026-12-14

- Open F11 → SFTP and press F5 to download the cursor file or marked regular files. Choose an existing local folder and use Esc or Ctrl+C to cancel.
- Handle existing files with overwrite, skip, rename or append. Completed files survive cancellation. Partial downloads are discarded.
- Farma checks the remote path, open handle and byte count against the listing, and rechecks the destination before publishing. Changes that preserve all SFTP v3 metadata can go undetected.
- Downloads stream past the 64 MiB viewer limit. New controls are available in all eight interface languages.

## v0.41.0 · 2026-12-14

- In Alt+F8, Alt+F11 and Alt+F12, use Insert to lock or unlock an entry and Shift+Delete to remove an unlocked entry. Locked rows survive restarts and normal history rotation.
- Build nested F2 menus with local shortcuts. Press Insert, then F2 to create a submenu. Existing flat menus still load.
- Edit per-mask Open, View and Edit commands under F9 → Commands → File associations. Both lists support F4 editing, confirmed deletion and Ctrl+Up/Down ordering.
- Changes take effect immediately. Farma checks for competing edits before replacing the settings file. The new controls are translated into all eight interface languages.

## v0.40.0 · 2026-12-14

- Launch a document directly with `farma -v FILE`, `farma -e FILE` or `farma -e70:2 FILE`. Closing it returns to the terminal.
- F3 adds Shift+F4 dump view and F7 → F6 regular expressions. Search, bookmarks and F6 editing keep the source byte position.
- F4 supports ten bookmarks per open editor. Use Alt+B or Alt+J followed by a digit and Enter.
- Copy names, paths, viewer matches and editor text with the system clipboard. Rectangular blocks stay inside Farma. Failed cuts leave the source text intact.
- The new controls are available in all eight interface languages.

## v0.39.0 · 2026-12-13

- Ctrl+Alt+F → F4 saves a named mask with size and modification date limits. F5 recalls it for panels, marking, search and local copies.
- Alt+F7 searches all six text encodings or a subset selected with Insert. Results include archive members and list each match once.
- F11 → Recursive comparison → F4 sets the maximum depth. F6 restricts the comparison to names marked on either panel. Enter from the plugin list still compares full trees.
- All new controls are translated into eight languages.

## v0.38.0 · 2026-12-13

- F5 now offers Rename and Append on regular-file conflicts, including extraction. M remembers the choice for one copy job. Remembered Rename generates numbered copies.
- Ctrl+G or Files → Apply command runs a shell template separately for each marked local entry. Prompts are answered once. The console reports failures and supports cancellation. Ctrl+G still opens a ready Git preview.
- All new controls are translated into eight languages.

## v0.37.0 · 2026-12-13

- Resize the divider and panel heights, toggle either panel or the key bar, and expose command output without losing your place.
- Ctrl+U swaps sides. Ctrl+R rereads the active folder or archive. Ctrl+Alt+S opens the same folder on the other side and matches the cursor by name.
- Hold Shift with Up, Down, Home, End, Page Up or Page Down to mark or unmark ranges in local, archive and temporary panels.
- Ctrl+P toggles the opposite panel or plays a ready video preview. Ctrl+Alt+H always toggles the opposite panel. Use F9 → Commands or remap the controls if your terminal intercepts a shortcut.

## v0.36.1 · 2026-12-13

- Shift+F6 and Files → Rename in place target the local file or folder under the cursor. Other marked entries stay selected.
- The rename dialog shows the source name. Farma checks that the entry still matches before renaming and refuses a replacement at the same path.
- F6 → R still renames a single selected source. F11 → Batch rename still works on the marked group.

## v0.36.0 · 2026-12-12

- Keep panel marks after F2 saves. Temporary search results follow the editor’s own save and reject external replacements, even after a manual reload.
- Reopen changed files with F4 while protecting unsaved edits. F6 in the viewer detects legacy encodings and respects the code page chosen with Shift+F8.
- Read CR-only and mixed line endings in F3, preview UTF-16 and legacy text with Ctrl+Q and search Windows-1252 files with Alt+F7.
- Run `farma --doctor` to check FFmpeg and Poppler. Each failed check includes a repair hint in the selected interface language.

## v0.35.1 · 2026-12-12

- **F4** opens text directly and shows the detected encoding in the title bar. This fixes a loop that could leave the encoding menu on screen.
- **Shift+F8** changes the source encoding inside the editor before you edit. If decoding fails, the editor keeps your text visible and explains the error.
- **F2** preserves the current encoding and line endings. **Shift+F2 → F8** chooses the output encoding. Windows-1252 is now available in both F3 and F4.

## v0.35.0 · 2026-12-12

- Save temporary search panels with **F2** or **Alt+Shift+F2** and reopen them with **F11 → Working sets**. The display order, cursor and marks survive restarts.
- Missing files, replacements and changed archives are flagged individually. Other results remain available. Replacing or forgetting a saved set requires confirmation and checks for changes in other sessions.

## v0.34.0 · 2026-12-12

- **F11 → SFTP** browses named OpenSSH profiles and opens remote files with F3. One read-only connection stays open across folder changes. Unknown or changed host keys are refused.
- **Farma Safe** encrypts passwords by protocol and profile. Use F4 to save or F8 to forget an SFTP password. The terminal command also supports separate SSH, FTP and FTPS entries. Only SFTP browsing is available in this release.

## v0.33.0 · 2026-12-12

- **F4 → F11** matches or selects paired brackets, changes Unicode case and reflows paragraphs. Each change undoes in one step. An optional editor extension can propose an edit to selected text.
- **F2 → Record macro** saves up to 64 panel actions. Replay from F2 or bind a shortcut in `[macro_keys]`. Playback respects key remapping and stops at a dialog or unavailable action.

## v0.32.0 · 2026-12-11

- F11 → Batch rename previews changes to marked local files and folders or the cursor item. Use F4 for lowercase, uppercase, literal replacement or a two-name swap. F6 selects the full name, stem or extension. Press F2 to check for conflicts and apply, or Esc to cancel the preview.

## v0.31.0 · 2026-12-11

- F11 → Recursive comparison compares two local folder trees by contents. Browse left-only, right-only and changed paths, then use the left or right arrow to reveal a result in that panel. Esc cancels the scan or closes the list. The comparison preserves existing marks and checks the source identities before revealing a result.

## v0.30.0 · 2026-12-11

- F11 → Processes opens the built-in read-only process inspector on macOS and Linux. Type a PID or name to filter, press F3 to inspect the executable, owner, elapsed time, CPU time, resident memory and threads, or press F5 to refresh. Farma checks each process’s start time before showing details.

## v0.29.0 · 2026-12-11

- F11 now includes AI agent runs. Open a local folder of exported runs to read tasks, transcripts, changed-file lists and proposed diffs in F3. The read-only inbox works offline. The package includes a sample export under `docs/agent-runs`.

## v0.28.0 · 2026-12-11

- F11 includes a read-only Kubernetes explorer by default. Select a context, namespace and pod to inspect conditions or view current and previous container logs. Reads use the selected namespace and pod UID and respect kubeconfig permissions.

## v0.27.0 · 2026-12-11

- F11 includes a read-only Docker explorer by default. Choose a context and container to view its status, published ports and a bounded snapshot of recent logs. The Docker CLI runs on demand.

## v0.26.1 · 2026-12-11

- Backspace (the Mac Delete key) and forward Delete erase one character to the left when editing a console command. In a file panel with an empty command line, both keys open the F8 confirmation for the marked entries or the item under the cursor. Cancel is selected by default.
- Ctrl+PageUp opens the parent directory in file panels, archives and plugin browsers. In file panels you can also open `..` with Enter.

## v0.26.0 · 2026-12-11

- Added a temporary panel for Alt+F7 search results. Press F6 to keep the current matches, cursor and marks. View and reveal the original entries, edit local files or copy a selection from different directories and archives.
- F11 can open independently installed panel providers, browse virtual directories and read files. Packages include the search-results provider. The new controls ship in all eight interface languages.

## v0.25.0 · 2026-12-11

- F5 can copy only missing or strictly newer local files, filter names within selected folders, and copy to several destination directories in one job.
- Alt+F6 creates symbolic or hard links from the selection. Ctrl+A edits Unix permissions and modification or access times on local files and directories.
- All new dialogs are available in the eight interface languages.

## v0.24.0 · 2026-12-11

- Wrap long lines, set numbered viewer bookmarks and find exact hex bytes. Press F6 to edit a local file at the current position.
- Jump to a line and column, search with regular expressions, replace all matches or edit a rectangular block. Shift+F4 opens or creates a named file.
- Save As can preserve mixed line endings or convert them to LF, CRLF or CR.

## v0.23.0 · 2026-12-11

- Insert a cursor name, full path, panel folder or marked filenames into the command line. Complete local paths and executable names with Tab.
- Configure Enter, F3 and F4 commands with ordered filename masks. Choose between matching actions and run interactive programs in the terminal.
- F2 commands and file associations can use panel names, marked files and prompted values. Cancel any prompt to return without running the command.

## v0.22.0 · 2026-12-11

- Alt+F7 can search the current folder, a folder tree or selected folders. Include folder names and archive members, then view, copy or reveal a match directly from the results.
- Search text in five encodings, restrict matches to whole words or enter a sequence of hexadecimal bytes. The new controls are available in all eight interface languages.

## v0.21.0 · 2026-12-11

- F12 switches between panels, live editors and viewers, preserving unsaved text, selection, undo and viewer position. Shift+F2 and Ctrl+Shift+S open Save As.
- Alt+F8 recalls commands across sessions. Alt+F11 reopens recent documents, including archive members, in their original mode. Recording can be disabled independently for either history.

## v0.20.0 · 2026-12-11

- Ctrl+Q counts files, subfolders and logical bytes for local and archive folders. Esc cancels the count. Git browsing stays available while repository totals are calculated.
- Ctrl+L shows filesystem capacity, free space, space available to the current user and block size. Ctrl+T opens a directory tree with on-demand expansion and Enter navigation. Both commands are available through F9 and in all eight interface languages.

## v0.19.0 · 2026-12-11

- Mark or unmark visible files with include/exclude lists. Filter and Alt+F7 search use the same rules, including quoted separators.
- Invert the active panel’s selection with `*` and restore its previous group with Ctrl+Alt+R. Ctrl+F4 sorts local and archive panels by extension. All four commands are remappable and translated into all eight interface languages.

## v0.18.0 · 2026-12-11

- Alt+F1 and Alt+F2 open mounted-volume menus for the left and right panels on macOS and Linux. The menu selects the mount containing the panel’s folder and rechecks the chosen mount before opening it.
- Both actions are remappable and available under F9 → Left or Right → Mounted volumes. The picker supports keyboard and mouse selection in all eight interface languages.

## v0.17.0 · 2026-12-11

- Shift+F5 copies the cursor item. Local copies accept a new filename or a destination directory, and archive transfers use just the cursor entry.
- Shift+F8 deletes the cursor item. F8 and Delete act on the selection. Trash defaults on for local files and follows `use_trash`. Shift+Delete permanently deletes the selection after confirmation. Archive creation moves to Shift+F1.
- Size-and-time comparison marks the newer side, both files when equal timestamps have different sizes, and single-sided files. Directory entries are excluded. Contents retains symmetric byte comparison.
- Restore the video file descriptor passed to FFmpeg and ffprobe for Quick View.

## v0.16.0 · 2026-12-11

- Added manual and optional daily stable-release checks in Options. Choose Update now, Later or Skip this version. Homebrew upgrades use the tap. Standalone upgrades verify and atomically publish the complete package, retaining the previous copy.

## v0.15.0 · 2026-12-10

- Alt+F12 recalls recently visited local and archive folders across sessions. Ten numbered shortcuts save frequently used folders. The Commands menu provides alternatives for terminals that intercept modified keys. A separate setting controls history recording.

## v0.14.0 · 2026-12-10

- Added fast find in local and archive panels. Press Ctrl+F and type a name, use the arrow keys to cycle through matches, then press Esc to keep the cursor there. Wildcards, Unicode names, bracketed paste and directory-only matches are supported in all eight interface languages.

## v0.13.0 · 2026-12-10

- Ctrl+Q previews a selected Git repository. Ctrl+G focuses paged history, branch selection, commit details and literal message or hash search. Works with local Git, including linked worktrees, bare repositories, detached HEAD and empty branches.
- Repository reads run on demand with cancellation, a deadline and bounded output. All new controls are translated into the eight interface languages.
- The downloadable packages also include the archive creation and extraction changes from v0.11.0 and v0.12.0.

## v0.12.0 · 2026-12-10

- Enter opens read-only panels for 7z, RAR4/5, TAR.XZ and TAR.BZ2 using system libarchive. F3 views a member and F5 extracts marked files and folders.
- Encrypted archives, including ZIP, now report an error on opening. Split RAR and numbered 7z volumes also report their limitation. Diagnostics are translated into all eight interface languages.

## v0.11.0 · 2026-12-10

- Shift+F5 packs marked files and folders, or the cursor item, into ZIP, TGZ or RAR. F6 selects the format. ZIP and TGZ use built-in writers. RAR uses the installed `rar` command.
- Archive creation preserves existing destinations and removes staged output on cancellation. The format selector and diagnostics are available in all eight interface languages.

## v0.10.0 · 2026-12-10

- F3 opens the encoding selector with Shift+F8. Read and search UTF-8, UTF-16LE/BE, Windows-1251 and CP866 while retaining byte offsets for hex view and jumps.
- F4 can open legacy text and convert it in Save As. Press Shift+F2 or F12, then F8 to select an encoding. Save a copy or convert in place. Existing line endings survive conversion, and an unrepresentable character stops the save before the file changes.

## v0.9.0 · 2026-12-10

- Enter opens an ordinary local file in its default desktop application on macOS and Linux. Directories and supported archives open in the panel.
- Delete and F8 share the panel confirmation for moving local selections to Trash or removing selected ZIP members. Delete edits text in the editor and command line.

## v0.8.0 · 2026-12-10

- Options → Language switches the interface immediately and remembers the selection in the profile. English, Russian, Ukrainian, Japanese, Spanish, German, Italian and Swedish are available.

## v0.7.0 · 2026-12-09

- Ctrl+Alt+D compares local or archive panels by size and modification time, or by file contents. Both panels mark differences for review and F5 copying. Esc cancels the comparison and keeps the previous marks.
- F11 discovers installed preview plugins and shows their supported formats, source and status. F5 reloads plugins. The binary archives and Homebrew install include a standalone Python 3 previewer for CSV and TSV files.

## v0.6.0 · 2026-12-09

- F8 moves local files and folders to macOS or Linux Trash. Shift+F8 asks for confirmation before permanently deleting them. ZIP member deletion still edits the archive.
- F6 moves folders across filesystems. Farma stages and verifies the tree before publishing it, and reports any source entries that still need attention. Ctrl+O shows the detailed errors.

## v0.5.0 · 2026-12-09

- Quick View seeks to the beginning, middle or end of a clip and steps by frame. Large local videos are read directly. Ctrl+P opens the chosen video in the system player or in `FARMA_PLAYER`.
- PNG, JPEG, GIF and WebP previews support centered zoom and fit. Compatible terminals display native pixels for stills and video frames. Character-cell previews work over SSH.

## v0.4.0 · 2026-12-09

- Alt+F7 finds local files recursively by name and content. Results arrive during the search and support viewing, editing, copying marked files and jumping to their directory.
- Each panel can sort by name, size or modification time, toggle hidden entries, filter filenames and mark matching files for F5. The cursor and marks follow their entries across a sort.
- F3 searches for literal text in either direction and jumps to decimal or hexadecimal byte offsets. Searches use bounded reads and can be cancelled while the file stays open.

## v0.3.0 · 2026-12-09

- F3 and F4 share 199 bundled syntax definitions for source code, scripts, markup and configuration files. Both recognize compound extensions, common build filenames and scripts with a shebang.
- F3 highlights files inside archives and keeps its windowed reader for large files. F4 updates colors in the background as you edit or undo. Both display individual lines over 8 KiB in plain text.

## v0.2.1 · 2026-12-09

- Install or upgrade on macOS and Linux with the Homebrew tap or the per-user shell installer. Both select the appropriate release archive and verify its checksum.
- macOS distribution builds use Developer ID signing. The packaging script can submit the signed executable for Apple notarization with a saved Keychain profile.

## v0.2.0 · 2026-12-09

- Classic Far panels, menu bar, clock, dialogs and numbered function keys. File panels show local size and modification time.
- Working command prompt, command history, Ctrl+O user screen and foreground terminal for interactive programs. F2 opens a configurable user menu.
- Letter keys now start commands at the panel prompt. Use Shift+F6 to rename, Shift+F5 to create a ZIP, Ctrl+Q for Quick View and F10 to quit.

## v0.1.0 · 2026-12-09

- Initial release for macOS and Linux on ARM64 and x86-64.
- Two keyboard-driven panels with selection, cancellable copy, move and rename, directory creation, delete, and text and hex viewing.
- ZIP, TAR and TAR.GZ browsing and extraction, plus ZIP creation, updates and member deletion.
- Quick View for images, PDF pages, DOCX and ODT text, and video posters. PDF and video previews use optional Poppler and FFmpeg tools.
- Text editing with undo and redo, search and replace, Rust syntax highlighting, and buffer or language-server completion.
- Configurable keys, contextual help, and saved panel locations.

[Release qualification and performance results](docs/benchmark-gates.md)

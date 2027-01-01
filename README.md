# Farma

Farma is a Rust port of Far Manager’s two-panel terminal workflow for macOS and Linux. Use one panel to select files and the other as the destination. Compare folders, browse archives, edit source code, and preview images, video and documents without leaving the terminal. The keyboard controls work locally and over SSH.

**New in v0.45.1** · [TGK previews](docs/install.md#optional-tgk-previews) now show the full SVG on Retina displays and keep the current frame visible until the next one is ready. Use **Alt+6** to play or stop the focused preview.

## Install

Install with Homebrew on macOS or Linux.

```sh
brew install mpakus/tap/farma
```

For a per-user installation, run this command in a POSIX shell.

```sh
curl -fsSL https://github.com/mpakus/farma/releases/latest/download/install.sh | sh
```

Run `farma` to open the panels. The script installs in `~/.local/bin` and prints the PATH command if needed. To upgrade, run `brew upgrade farma` or rerun the installer you used. [Requirements, manual downloads and uninstall instructions](docs/install.md)

![Farma’s two file panels with two marked files](docs/screenshots/panels.png)

### Optional update checks

Automatic checks start **off**. For background checks, choose **F9 → Options → Enable automatic checks**. Farma checks GitHub up to once a day while it is running. Choose **Disable automatic checks** in the same menu to turn them off. **Check for updates** works at any time.

| When a newer release is available | What happens |
| --- | --- |
| **Update now** | Downloads and installs the release for your OS and CPU. Restart Farma to use it. Homebrew installations update through Homebrew. |
| **Later** or **Esc** | Keeps the current installation. Automatic checks can offer the release again after a day. **Later** is selected by default. |
| **Skip this version** | Remembers your choice across restarts. A later stable version can prompt again. You can still request the skipped version with a manual check. |

The standalone updater verifies the archive’s SHA-256 against GitHub’s release metadata and stages the complete package before switching versions. Press **Esc** from the panels to cancel a standalone download. [Installation channels and backups](docs/install.md#updates-from-inside-farma)

## Download prebuilt binaries · v0.45.1

| Platform | Archive | SHA-256 |
| --- | --- | --- |
| macOS · Apple silicon | [Download](https://github.com/mpakus/farma/releases/download/v0.45.1/farma-0.45.1-aarch64-apple-darwin.tar.gz) | [Checksum](https://github.com/mpakus/farma/releases/download/v0.45.1/farma-0.45.1-aarch64-apple-darwin.tar.gz.sha256) |
| macOS · Intel x86-64 | [Download](https://github.com/mpakus/farma/releases/download/v0.45.1/farma-0.45.1-x86_64-apple-darwin.tar.gz) | [Checksum](https://github.com/mpakus/farma/releases/download/v0.45.1/farma-0.45.1-x86_64-apple-darwin.tar.gz.sha256) |
| Linux · ARM64 | [Download](https://github.com/mpakus/farma/releases/download/v0.45.1/farma-0.45.1-aarch64-unknown-linux-gnu.tar.gz) | [Checksum](https://github.com/mpakus/farma/releases/download/v0.45.1/farma-0.45.1-aarch64-unknown-linux-gnu.tar.gz.sha256) |
| Linux · x86-64 | [Download](https://github.com/mpakus/farma/releases/download/v0.45.1/farma-0.45.1-x86_64-unknown-linux-gnu.tar.gz) | [Checksum](https://github.com/mpakus/farma/releases/download/v0.45.1/farma-0.45.1-x86_64-unknown-linux-gnu.tar.gz.sha256) |

Verify the SHA-256 checksum, extract the archive and run `bin/farma` from the extracted directory. The macOS binaries are signed with Developer ID and notarized by Apple. [Installation guide](docs/install.md) · [v0.45.1 release and installer](https://github.com/mpakus/farma/releases/tag/v0.45.1) · [Changelog](CHANGELOG.md)

## Feature guide

| What you want to do | Where to start |
| --- | --- |
| Find files across folders and archives | Search by name, text or hex bytes. Keep the matches in a panel, or jump to the original folder. [Find files](#find-files-with-altf7) |
| Copy a selection or its differences | Compare folders, mark by mask, copy newer files to several destinations, create links or edit Unix permissions and timestamps. [Compare panels](#compare-two-folders) · [File operations](#file-operations-and-attributes) |
| Inspect or edit a document | View text or hex, change encodings, edit rectangular selections and replace a regex across a file. Switch open documents with F12. [Viewer and editor](#advanced-viewing-and-editing) · [Document switching](#switch-documents-and-recall-history) |
| Inspect a file before opening it | Use Quick View for images, PDFs, office documents, video frames and tables. Select a Git repository to browse branches, commits and messages. [Previews](#preview-files-and-update-zip-archives) · [Git history](#preview-a-git-repository) |
| Customize your workspace | Assign keys, define commands by filename mask, or install a preview or panel provider. [Settings](#settings-and-keymaps) · [Command customization](#command-customization) · [Plugins](#discover-plugins-with-f11) |

## Run Farma

Run the downloaded binary as `./bin/farma /path/to/left /path/to/right` from the extracted directory. To build and run from a source checkout, use stable Rust.

```sh
cargo run --locked -- /path/to/left /path/to/right
```

Open a local file directly from a terminal with any of these commands.

```sh
farma -v server.log
farma -e notes.txt
farma -e70:2 src/main.rs
```

**-v** opens the viewer. **-e** edits a file or starts a draft if it does not exist. The optional line and column start at 1. Press **F2** to save. **Esc** closes the document and returns to your shell after any unsaved changes are resolved. If you used **F6** from a standalone viewer, closing the editor returns to that viewer first. Standalone sessions leave saved panel paths alone. Use **F12** in a normal panel session to switch documents.

Explicit paths take precedence over the last saved directories. A missing or unavailable saved path falls back to the current directory. Tab switches panels. Use the arrows, Home, End, and Page Up/Down to move and press **Enter** on `..` to go to the parent directory. **Enter** opens directories and supported archives in the panel. On a local file it launches the default desktop application using `open` on macOS or `xdg-open` on Linux. Space toggles a mark, and Insert toggles and advances. F5 copies the marked items or the current entry to the other panel. Press Enter to confirm. If the destination exists, [choose how to handle the conflict](#copy-conflicts).

| Key | Action |
| --- | --- |
| F1 or Alt+H | Open help for the panels, editor or viewer. Select a command and press Enter to run it. In the panels, ? also opens help. |
| Alt+F1 / Alt+F2 | Choose a mounted volume for the left / right panel. |
| F2 | Open the [user menu](#edit-menus-and-associations) to manage commands and submenus or record and replay a macro. Commands can prompt for input and use the cursor file or marked names. |
| F9 | Open the top menu. Left and Right switch menus, Up and Down select an item, Enter runs it, and Esc closes the menu. |
| Ctrl+O | Switch between your current panel layout and command output. [More panel shortcuts](#panel-controls) |
| F3 | View the current file. Shift+F8 chooses the text encoding. F4 or X toggles hex. Shift+F4 toggles dump view. Arrow keys, Page Up/Down, Home and End navigate the view. Esc or F3 returns to the panels. |
| F4 | Edit the current local text file. Shift+F8 changes the source encoding. F2 saves. Shift+F2 or Ctrl+Shift+S opens Save As with a choice of encoding. Esc returns to the panels. |
| Ctrl+G | [Apply a command](#apply-a-command-to-each-entry) to each marked local entry or the current entry. In a ready Git preview it opens history. |
| F5 | Copy the marks or the cursor item. In the local copy dialog, F6 toggles newer-only copying, F7 edits the mask and F8 enables multiple destinations. |
| Alt+F6 / Ctrl+A | Create hard or symbolic links / edit Unix permissions and timestamps for local entries. |
| F6 | Move the marked entries or current item to the other panel. For one source, press R in the Move dialog to rename it in place. |
| Shift+F6 | Rename the current local file or folder in place. Other marks stay selected. F9 → Files → Rename in place does the same. Use F11 → Batch rename for a group. |
| F7 | Create a directory in the active panel. |
| Ctrl+F3 / Ctrl+F4 / Ctrl+F5 / Ctrl+F6 | Sort the active panel by name / extension / modification time / size. Repeat to reverse. |
| Ctrl+H | Toggle hidden entries in the active panel. |
| Ctrl+Alt+F / Ctrl+Alt+M | Filter the panel / mark files by mask or [saved filter](#named-filters). |
| `+` / `-` / `*` | Mark by mask / unmark by mask / invert the visible selection. Ctrl+Alt+M, Ctrl+Alt+U and Ctrl+Alt+I also work. |
| Ctrl+Alt+R | Restore the previous group selection in this panel. Press again to switch back. |
| Alt+F7 | Find files, folders and archive members, or return to a background search. Also available under F9 → Commands → Find files. |
| Ctrl+Alt+D | Compare the visible entries in both panels. Also available under F9 → Commands → Compare folders. |
| F11 | List plugins, supported formats, installation paths and errors. Enter runs a built-in command or opens a panel provider. F5 reloads the list. |
| F8 / Delete / Backspace | With the panels active and the command line empty, confirm moving marked entries (or the cursor item) to Trash, or removing them from a writable ZIP. |
| Shift+F5 | Copy only the cursor item. Between local panels, edit the proposed filename to make a sibling copy, or enter a destination path. Ctrl+U clears the field. With an archive panel, copy the cursor item through the usual add/extract dialog. |
| Shift+F8 | Delete only the cursor item, using the same Trash setting as F8. |
| Shift+Delete | Permanently delete the marked entries, or the cursor item when nothing is marked. Press Y to confirm. |
| Enter on ZIP, 7z, RAR, TAR or compressed TAR | Browse an archive. Use F3 to view a member and F5 to extract selected entries to the other panel. Enter on `..` at the archive root restores the original panel. |
| Ctrl+Q | Show or hide Quick View in the passive panel. Use `[` and `]` for PDF pages or video frames. |
| Shift+F1 | Create an archive in the other local panel. F6 cycles through ZIP, TGZ and RAR. |
| Esc | Back out of a dialog or cancel the active file operation. |
| F10 | Exit from the panels. |

File jobs run one at a time in the background. A staged overwrite keeps the original file in place until the replacement is complete. Cancellation preserves entries already copied, moved or deleted. Directory listings are synchronous.

### Panel controls

Use **F9 → Commands** or remap the keys in [config.toml](config/farma.toml) if your desktop intercepts an arrow shortcut. Layout changes last for the current session.

| Shortcut | What happens |
| --- | --- |
| Ctrl+← / → | Move the divider one column when the command line is empty. Ctrl+Alt+← centers it. |
| Ctrl+↑ / ↓ | Shorten or grow both panels by one row. Add Shift to change only the active panel. Ctrl+Alt+↑ restores both heights. |
| Ctrl+F1 / Ctrl+F2 | Hide or show the left or right panel. The other visible panel takes focus. |
| Ctrl+P / Ctrl+Alt+H | Toggle the opposite panel. When a video preview is ready, Ctrl+P plays it and Ctrl+Alt+H still toggles the panel. |
| Ctrl+B | Hide or show the bottom function-key bar. |
| Ctrl+U | Swap the two panels. Focus follows the same folder, cursor and marks. |
| Ctrl+R | Reread the active local folder or archive. A changed archive clears old member marks. |
| Ctrl+Alt+S | Open the active folder on the opposite side and match the current name when visible. Works inside archives too. |
| Shift+↑ / ↓ | Mark each entry you leave. Starting on a marked entry clears marks instead. |
| Shift+Home / End | Extend through the first or last entry, skipping `..`. |
| Shift+Page Up / Page Down | Extend by a page with one row of overlap. |

For example, place the cursor on A and press **Shift+↓** twice. A and B are marked, and the cursor is on C. **F5** copies A and B. **Shift+F5** copies C. Use **Ctrl+Alt+R** to restore the previous selection in local and archive panels. Range selection also works in temporary search panels. Terminals that send no Shift release treat consecutive range keys as one gesture. Use an ordinary navigation key to start a new gesture.

### Switch documents and recall history

| Key | Action |
| --- | --- |
| **F12** | From the panels, viewer or editor, choose **Panels** or an open document. Select with the arrows and Enter. An asterisk marks an unsaved editor. Esc cancels the switch. |
| **Alt+F8** | From the panels, recall a submitted command into the prompt. Edit it or press Enter again to run it in the active panel’s local directory. |
| **Alt+F11** | From the panels, reopen a recent document in its original mode. Archive entries open in the viewer. A document already open resumes where you left it. |

F12 keeps editor selection, cursor, undo history and viewer position in memory for the current process. To open another file, switch to **Panels**, then use **F3** or **F4**. Quitting with a parked, unsaved editor brings it forward for the usual save, discard or cancel decision. **Shift+F2** and **Ctrl+Shift+S** open Save As. If your profile explicitly binds `save_as` to F12, remove that binding to get the new default.

In **Alt+F8**, **Alt+F11** and **Alt+F12** (folders), press **Insert** to lock the highlighted entry. A `[+]` marks a locked entry. Press **Insert** again to unlock it. **Shift+Delete** removes one unlocked entry from the list. Your files and folder shortcuts stay intact. Each list keeps up to 64 entries, dropping the oldest unlocked one first. If all 64 are locked, unlock a row to make room for new entries.

Command and document histories share the private profile file `histories.json`. Document history stores paths and open modes. Command history stores the submitted command text. Use `remember_commands = false` for session-only command recall, or `remember_documents = false` to stop recording document visits. The Commands menu under **F9** also exposes all three lists.

### Inspect and navigate folders

| Key | What it opens in the opposite panel |
| --- | --- |
| **Ctrl+Q** on a folder | Recursive file count, subfolder count and logical bytes. Highlight `..` to count the current folder. **Esc** cancels a count. Moving the cursor starts a fresh preview. |
| **Ctrl+L** | The active folder’s filesystem capacity, free space, space available to the current user and block size. Inside an archive, these figures describe the filesystem holding the archive. |
| **Ctrl+T** | A tree rooted at the current folder. **↑/↓** select a row, **→** expands it, and **←** collapses it or moves to its parent. At a collapsed root, **←** moves the root up one level. **Enter** opens the selected folder in the file panel. **Tab** switches keyboard focus between the tree and file list. |

Press the same shortcut again to return to the two file lists. Closing the tree before opening a folder preserves the file panel’s cursor and marks. The Left and Right menus under **F9** let you choose which side displays each view.

Counts include hidden files and count each regular file entry at its logical length. Local scans skip symbolic links and special files, and report unreadable entries. Inside archives, both counts and tree browsing use the archive index. Only expanded branches are loaded into the tree.

### Choose a mounted volume

Press **Alt+F1** for the left panel or **Alt+F2** for the right. If your desktop intercepts these keys, open **F9 → Left → Mounted volumes** or **F9 → Right → Mounted volumes**. The menu highlights the mount containing that panel’s current folder. Inside an archive, it uses the location of the archive file.

Choose a mount path with **↑ / ↓**, **Home** or **End**, then press **Enter** or click its row. The chosen panel opens the volume root. The other panel keeps its folder, cursor and marks, and keyboard focus stays on the previously active side. **Esc** cancels. Reopen the menu to see newly mounted volumes. If a volume is unmounted while the menu is open, Farma reports it and keeps the current folder.

### Batch rename

Mark files or folders with **Insert**, then choose **F11 → Batch rename**. The preview shows each old name beside its proposed name. With no marks, Farma uses the cursor item.

| Key | In the preview |
| --- | --- |
| **F4** | Cycle through lowercase, uppercase, literal replacement and, for two entries, swap names. |
| **F6** | Choose the full name, the part before the last extension, or the extension alone. |
| **Tab** | Switch between the find and replacement fields. Leave the replacement empty to remove matching text. |
| **↑/↓**, **PageUp/PageDown** | Browse the preview. |
| **F2** | Check the entire batch and apply the changes. |
| **Esc** | Close the preview without changing anything. |

For example, to change `Trip.JPG` to `Trip.jpg`, leave **F4** on lowercase and press **F6** twice. Review the preview, then press **F2**. A conflict stops the batch before any selected entry moves.

The command works on UTF-8 names in one local folder. It renames folders and links themselves and leaves their contents and targets alone. [Checks and recovery](docs/plugins.md#batch-rename)

### Recursive comparison

Open one local folder in each panel. Press **F11** and highlight **Recursive comparison**. Press **Enter** for both full trees or **F4** to set the scope.

- **F6** switches between **Both trees** and **Marked entries**. Mark a file or folder on either side to include that name and its counterpart. Farma uses the union of the marked names and requires at least one mark in this mode.
- Leave depth blank for unlimited recursion. **0** checks only entries directly in the two panel folders. **1** also checks the contents of their immediate subfolders. Press **Enter** to start.
- For example, mark `src` on the left and `tests` on the right. Choose **F4 → F6**, enter `1` and press **Enter**. The comparison includes `src/main.rs` and `tests/smoke.rs` on both sides and skips `src/ui/menu.rs`.

Within the chosen scope the plugin includes hidden files and ignores display filters. It compares exact relative names and file contents. Symlinks are compared by target without following them.

The temporary list shows **Left only**, **Right only** and **Changed** entries. Use **↑/↓**, **PageUp/PageDown** or **Home/End** to navigate. Press **←** or **→** to open the containing folder and select the entry on that side. **Enter** uses the active panel when possible and otherwise goes to the side containing the entry.

**Esc** cancels the scan or dismisses the list with both panels and their marks intact. To mark differences for copying or compare archive contents, use **Ctrl+Alt+D**. [Comparison rules and limits](docs/plugins.md#recursive-comparison)

### Compare two folders

Open one folder in each panel, press **Ctrl+Alt+D**, and choose a mode. Both modes compare the visible listings one level at a time and work with archive panels.

| Mode | What gets marked |
| --- | --- |
| **Size and time** (default) | Files present on only one side, the newer copy when timestamps differ, or both copies when times match but sizes differ. Equal size and time clears both marks. Directories are excluded, even when present on only one side. Exact filenames are paired first, then unambiguous case-insensitive matches. |
| **Contents** | Entries present on one side and both copies of entries with different contents or types. Matches use exact names. Files are compared byte by byte, symlinks by their targets, and matching directories are skipped. |

Press **Tab** to choose the source panel and **F5** to copy its marked entries. With zero marks, F5 acts on the cursor. Copying retains source spellings on case-sensitive filesystems. **Esc** cancels a running comparison and keeps the previous marks.

![Two folders after comparison, with two differences marked in each panel](docs/screenshots/compare-panels.png)

### Move to Trash or delete permanently

**Backspace** (the Mac **Delete** key) and forward **Delete** both erase one character to the left of the command-line cursor. With the panels active and the command line empty, either key opens the **F8** confirmation for the marked entries or the file or folder under the cursor. Press **Ctrl+PageUp** to go up a folder.

Select a local file or folder, or mark several with **Insert**, then press **F8**. The confirmation starts on **Cancel**. Press **Y** or choose **Trash** to proceed. To recover an item on macOS, open Trash in Finder and drag it back. On Linux, open Trash in your desktop file manager and choose **Restore**. If the filesystem has no usable Trash, Farma reports the error and leaves the item in place.

**Shift+F8** applies the same policy to the cursor item alone. **Shift+Delete** always opens the permanent-delete confirmation for the selection. To use permanent deletion for the ordinary delete shortcuts as well, set `use_trash = false` at the top of your `config.toml`. All actions are available under **F9 → Files**. Inside a ZIP, deleting a member changes the archive and bypasses the desktop Trash.

![Farma asking whether to move two marked files to the macOS Trash](docs/screenshots/move-to-trash.png)

### Move a folder across drives

Open the destination drive in the opposite panel, select the folder and press **F6**, then **Enter**. On one filesystem Farma uses rename. Across filesystems, it stages the folder on the destination, checks file contents and the directory tree, then publishes the copy before removing the verified originals. Symlinks stay links. A move can replace an empty destination folder after confirmation. If the destination folder already contains files, choose a different location or name.

Press **Esc** to cancel. Before publication, a cancellation or a full destination leaves the original folder intact. If cleanup is interrupted after publication, the complete destination and any remaining source entries are reported. Press **Ctrl+O** to read the full error paths. Farma retains sources when it cannot preserve their metadata or layout, including sparse files, multiply linked files and nested mounts.

![Farma after moving the Autumn survey folder onto a separate mounted volume](docs/screenshots/cross-drive-move.png)

### Review photos in a thumbnail grid

Open your camera folder on the left and a destination on the right. Choose **F9 → Left → Thumbnails**. Use the arrows to browse and **Space** to mark a shot. **Insert** toggles the mark and advances. The two yellow `[+]` marks below are the files that **F5** will copy to `Selects`.

![Two marked images in the Camera grid, with the Selects folder open in the right panel](docs/screenshots/gallery.png)

Each side has its own layout. Choose **F9 → Right → Thumbnails** to see both folders as grids. **Full** and **Names only** restore a list with the same cursor and marks. Archives use the list layout.

| In the grid or single-image view | Action |
| --- | --- |
| F3 or click a picture | Enlarge it inside the panel. Left and Right step through media. Esc returns to the grid. Custom F3 associations take precedence. |
| Click a caption or its `[ ]` box | Focus the file or toggle its mark. |
| Alt+= / Alt+- / Alt+0 | Enlarge, shrink or reset the tiles. When an image is open, zoom or fit it. With the grid and Quick View open, these keys control Quick View. |
| F5 / F6 | Copy or move the marked files to the opposite folder. With no marks, use the current file. |
| F8 / Shift+F8 | Confirm [deletion](#move-to-trash-or-delete-permanently) of the selection or just the current file. |

**Compare two shots with Alt+5.** Mark one file and move the cursor to another, or mark exactly two files. Two marks take priority over the cursor. Use **Tab** or click a shot to focus it. **Alt+=** zooms both images together. Below 60 columns the images stack vertically.

![Alt+5 compares the marked Dusk JPEG and Dawn HEIC at the same zoom](docs/screenshots/gallery-compare.png)

Press **Space** to unmark the shot you want to leave behind. The pair stays on screen. Press **Esc** to return to the original cursor, then **F5** to copy the remaining marked file. Check the selection count before confirming.

**Review one shot with Alt+4.** The picture fills the terminal. Use the arrows to browse, **Space** to mark and **Esc** to return to the previous layout. To keep the destination visible, use [F3 inside the panel](docs/classic-ui.md#review-photos-in-one-panel).

![Full-screen preview of Fjord.png with two other files marked](docs/screenshots/gallery-fullscreen.png)

In this example, **Shift+F8** targets only `04 Fjord.png`. **F8** targets the two marked files. Both commands ask for confirmation.

Alt+4 and Alt+5 also work from a local list. If your terminal intercepts them, choose **F9 → Files → Full-screen preview** or **Compare two shots**. The settings keys are `gallery_fullscreen` and `gallery_compare` in `[panels]`.

**Supported media.** JPEG, PNG, WebP and GIF work out of the box. JPEG and non-interlaced PNG previews support up to 80 megapixels with [format-specific limits](docs/plugins.md#gallery-media). HEIC, camera RAW and video use [optional helpers](docs/install.md#optional-camera-previews). A **▶** marks the first frame of an MP4, M4V, MOV, WebM or MKV. Use [Quick View](#preview-files-and-update-zip-archives) to seek through a video.

**Motion in the gallery.** With [TGK enabled](docs/install.md#optional-tgk-previews), focus a video and press **Alt+6** in the grid, **F3** enlargement, **Alt+4** full-screen review or **Alt+5** comparison. In comparison, **Tab** switches the live side. Only the focused preview plays. Quick View takes priority when it is visible beside the grid. Your marks still determine which files F5, F6 and F8 act on.

### Sort, filter and mark files in a panel

Open **F9 → Left** or **F9 → Right** to change that panel. Sort by size to bring the largest files to the top, or by time to see the newest first. Sorting again reverses the order. Directories stay above files, and the cursor and marks follow their entries.

**Ctrl+F4** sorts by the final extension, then by filename. For example, `backup.tar.gz` sorts under `gz`. Files without an extension, including `.env`, come first in ascending order.

Press **+** and enter `*.rs,*.toml | test*;build.rs` to mark Rust and TOML files except names starting with `test` and the file `build.rs`. Press **-** and enter `*.toml` to remove TOML files from the selection. Press **Ctrl+Alt+R** to get those marks back, then **F5** to copy the selected files. `*` inverts the visible file and symlink selection and clears manually marked folders. Terminals that distinguish Ctrl+M from Enter can also use Far’s Ctrl+M shortcut to restore. These controls also work inside archive panels. The F9 Left and Right menus provide keyboard alternatives.

Filter, Mark by mask, Unmark by mask and Alt+F7 share case-sensitive filename masks. Separate patterns with commas or semicolons. Put exclusions after one `|`, or use `|*.bak` to include everything except backups. Quote literal separators, as in `"draft,final.txt"`. In **Filter**, directories remain visible for navigation. Clear the field with **Ctrl+U**, then press **Enter** to show all files again. Entries that leave the listing also leave its current and saved selections.

### Named filters

1. Press **Ctrl+Alt+F** or choose **F9 → Left / Right → Filter**. Press **F4** to create a filter. A mask already in the field becomes its starting mask.
2. Enter a name such as `reports`. Use **F6** to move through the mask, minimum and maximum sizes, and first and last modification dates. **Ctrl+U** clears the current field. Leave any limit blank to omit it.
3. For example, enter `*.csv|draft*`, minimum `1K`, maximum `2M`, and dates `2026-01-01` and `2026-01-31`. Press **Enter** to save and apply. **Esc** discards edits.

Both endpoints are included. Sizes use bytes or binary K, M, G, T and P units. Dates use local calendar days in `YYYY-MM-DD` format. ZIP timestamps use the recorded calendar date. Entries without a known modification date fail a date limit. Folders remain navigable and size or date limits apply to files.

Press **F5** in a mask field to cycle through saved filters, or type `<reports>`. This works in panel filters, **+** and **-**, the **Alt+F7** file mask and **F5 → F7** for local copy. Copying a folder applies the rule to files inside it. To match a literal name such as `<reports>`, quote it as `"<reports>"`.

To edit a filter, recall it with **F5** in a panel mask dialog and press **F4**. A new name saves a separate filter. Press **F8** twice in the editor to delete the saved definition. Filters persist in `filters.json` in the Farma profile. Clear the panel filter with **Ctrl+U → Enter**.

### Find files with Alt+F7

In the directory you want to search, press **Alt+F7** or choose **F9 → Commands → Find files**. For example, enter `*.toml`, press **Tab**, enter `edition`, then press **Enter**. Matches appear as Farma finds them.

Leave **Containing text** empty for a name-only search. The mask matches the entire name and accepts the same include/exclude patterns as the panels. With the default settings, Farma recursively searches regular files in the active folder, including hidden files. It skips symbolic links.

Use **Tab** or **Shift+Tab** to move between controls, **Space** or the **arrow keys** to change an option, and **Enter** to start.

| To find | Search settings |
| --- | --- |
| Files in one folder | Choose **Current folder only**. Choose **Selected folders** to search marked folders recursively. With no marks, Farma uses the folder under the cursor. |
| Folders by name | Enable **Find folders** and leave the content field empty. |
| Files inside an archive | Enable **Search archives** while browsing a local folder, or open an archive panel and press **Alt+F7** there. |
| A word in an older text file | Enter the word, enable **Whole words** and choose the encoding. Text search is case-sensitive and supports UTF-8, UTF-16LE, UTF-16BE, Windows-1251, Windows-1252 and CP866. |
| Mixed encodings | On **Encoding**, press **←** from UTF-8 for **All encodings**. For a subset, move to each encoding with the arrows and press **Insert** to toggle it. The count shows how many are checked. Moving to **All encodings** clears the subset. |
| A sequence of bytes | Enable **Hex search** and enter byte pairs such as `50 4B 03 04`. Hex search ignores the text encoding and whole-word setting. |

A mixed search reads each stream once and lists a matching file or archive member once. Encodings that cannot represent the query are skipped. If none can represent it, the form reports an error. Unicode byte-order marks guide mixed searches. Whole-word matching also checks for a UTF-16 byte pattern to avoid treating every second byte as a word separator. Unmarked text can be ambiguous. Choose one encoding to restrict the search.

Archive search examines one archive level and uses the same format readers as archive panels. Results arrive during the search. The status reports unreadable entries and whether the 10,000-result limit was reached.

| In search results | Action |
| --- | --- |
| F3 / F4 | View a local file or archive member / edit a local file. Extract an archive member with F5 before editing it. |
| Space / Insert | Mark or unmark a result. Insert also advances the cursor. |
| F5 | Copy marked results or the current match to the opposite panel. A local destination can receive files from different folders and archives in one copy. Copy entries with the same destination name separately. |
| Enter | Reveal the match in its containing local or archive folder. |
| F6 | Put the results collected so far in a temporary panel. The cursor and marks carry over. |
| Tab / Alt+F7 | Return to the panels while the search continues / reopen the results. |
| Esc | Stop a running search and keep its matches. Press Esc again to close the results. |
| Ctrl+N | Edit the criteria and start a new search. |

**Working in the temporary panel.** Use **Tab** to switch to the opposite panel and choose a destination. Back in the results, **F3** views the cursor file, **F4** edits a local file and **F5** copies the marks or the cursor item. **Enter** reveals the selected entry in its original folder or archive. **Esc** closes the temporary panel and restores the original listing. The list is a snapshot taken when you press **F6**. [Terminal tests](tests/pty_temp_panel.py)

![Temporary panel with stations/north.csv and a CSV inside winter.zip marked for copying to the Delivery panel](docs/screenshots/search-results-panel.png)

### Saved working sets

1. Search with **Alt+F7**, then press **F6** in the results to open a temporary panel.
2. Mark entries with **Insert** or **Space**. Press **F2** or **Alt+Shift+F2**, type a name and press **Enter**. Farma saves every row, including the unmarked ones.
3. After a restart, choose **F11 → Working sets**, highlight the name and press **Enter**. The set opens on the active side. **Esc** restores the panel underneath.

Farma flags missing files, replacements and changed archives when the set opens. If an unavailable entry is marked, unmark it before copying the group with **F5**. **Shift+F5** copies just the cursor item. Other entries remain usable.

Press **F2** again to update the saved marks or cursor. Confirm replacement, or use **Ctrl+U** to clear the name and save another set. **Delete** in the working sets list asks before forgetting a set. All source files stay in place. [Storage and limits](docs/plugins.md#saved-working-sets)

### Panel macros

1. In a local folder choose **F2 → Record macro**. **Ctrl+.** also works on terminals that send it.
2. Press **Home**, **Down**, then **Insert** to mark the first entry below the parent row and advance. Actions take effect while you record.
3. Press **F2** or **Ctrl+.**, type `Pick` and press **Enter**. **Esc** discards the recording and leaves the panel as it is.
4. Choose **F2 → Macro · Pick** to repeat the actions in the active local panel. Insert toggles a mark, so repeating the example on a marked entry clears that mark.

For a shortcut, add this table to `config.toml` and restart Farma.

```toml
[macro_keys]
Pick = "Ctrl+Alt+K"
```

Choose a unique name of up to 80 UTF-8 bytes using letters, digits, spaces, dashes, underscores or periods. Use a free Ctrl combination or function key. Farma saves up to 64 steps per macro in `macros.json` beside the settings. It remembers actions by name, so changing a key binding leaves the sequence intact. You can move, switch panels, mark entries, sort, toggle hidden files and open a filter or mask prompt. Replay stops at a prompt, an archive context or an unavailable action. It never supplies dialog answers, runs shell commands or performs destructive file operations.

### Menus and command line

Type a command at the path prompt and press Enter. Farma runs it with `/bin/sh` in the active local directory. A successful `cd` updates the active local panel. Ctrl+E and Ctrl+X recall earlier and later commands. Alt+F8 or the ↑ at the right of the prompt opens command history. Select an entry to edit it before execution. Ctrl+C interrupts a running command. For programs that read from the terminal, type the command and choose **Commands → Run line in terminal**, or use Shift+Enter if your terminal sends it. **Commands → Terminal shell** starts an interactive shell. Exit the shell to return to Farma.

![Files menu open over the panels](docs/screenshots/files-menu.png)

In an F5 or F6 dialog, Shift+Tab from the default button to edit the destination directory. Tab moves between the field and the buttons. Esc cancels. Clicking a button also activates it.

![Command output in the active panel’s directory](docs/screenshots/console.png)

![Command history open over the panels](docs/screenshots/command-history.png)

[Interface reference and port coverage](docs/classic-ui.md)

### File operations and attributes

| Task | How to do it |
| --- | --- |
| Copy newer files | Mark entries and press **F5** between local panels. **F6** in the copy dialog enables *only newer*. Missing files are copied. An existing file is replaced only when the source modification time is strictly later. Equal or older files are skipped. |
| Filter what gets copied | **F7** in the copy dialog switches between the destination and the filename mask. The mask starts with the active panel filter. For example, `*.rs;*.toml\|generated*` includes Rust and TOML files and excludes names beginning with `generated`. The mask also applies to files inside selected directories. |
| Copy to several directories | Press **F8** in the copy dialog, then **Ctrl+U** to clear the field. Enter existing destinations separated by commas or semicolons, for example `../backup;"/Volumes/Work, East"`. Double a literal quote inside a quoted path. Relative paths start at the active panel. **Esc** cancels the dialog or stops a running job. Completed copies remain on disk. |
| Create links | **Alt+F6** defaults to hard links for regular files and symbolic links when the selection includes a directory or symlink. **F6** switches the link type. Leave the destination blank to use the opposite local panel. For one entry you can supply a new link name relative to that folder. Multiple entries need an existing directory. Existing names are preserved. Hard links require the same filesystem. |
| Edit attributes | **Ctrl+A** in the panels opens Unix attributes for the marks or the cursor entry. **F6** cycles through octal permissions, modification time and access time. Three octal digits preserve special mode bits. Four set the full mode. Enter times in UTC as `YYYY-MM-DD HH:MM:SS`. Blank fields retain their values. **Enter** applies the changes and **Esc** cancels. |

![F5 set to copy only newer CSV files to the Delivery and Backup directories](docs/screenshots/copy-dialog.png)

![Ctrl+A editing survey.toml permissions and its UTC modification time](docs/screenshots/unix-attributes.png)

The link and attribute actions are also in **F9 → Files**. Permissions and times apply directly to the selected files and directories. Directory contents and symlink targets are left untouched. Archive F5 operations continue to use the archive extraction or ZIP update dialog. [Copy tests](tests/pty_advanced_copy.py) · [Link tests](tests/pty_links.py) · [Attribute tests](tests/pty_attributes.py)

#### Copy conflicts

When **F5** or **Shift+F5** copies a regular file to another regular file of the same name, **Enter** defaults to **Skip**. The same controls work when extracting to a local folder.

| Key | Result |
| --- | --- |
| **O** | Overwrite the destination with the incoming file. |
| **S** | Skip this file. |
| **R** | Keep both files. Enter an unused name in the destination folder. Paths and occupied names are rejected. |
| **A** | Append the incoming bytes to the existing bytes without adding a separator. |
| **M** | Toggle **Remember** before choosing an action. The choice applies to remaining regular-file conflicts across this job’s destinations. With **M** enabled, **R** picks the first free numbered name, such as `report (2).txt`. |
| **Esc** | Stop the job, keeping completed copies. |

Append stages a new file beside the destination, so allow space for both files’ contents. It keeps the destination’s permission bits and replaces that directory entry. Other hard links still refer to the original. Folder merges, symlinks and moves have separate prompts. The *only newer* mode uses modification times automatically. ZIP updates have their own confirmation.

### Apply a command to each entry

Mark local entries and press **Ctrl+G** or choose **F9 → Files → Apply command**. With no marks, the command runs once on the cursor entry. For example, enter `wc -c < !.!` to count bytes separately for each file. In a ready Git preview, **Ctrl+G** opens history. Use the Files menu there. The panel keymap action is `apply_command`.

Farma asks for any `!?Title?default!` values once, then starts a separate noninteractive `/bin/sh` in the active directory for each entry in panel order. The [template symbols](#command-customization) for the active name, extension and full path follow the current iteration. `!&` still expands the whole selection. File names and answers are passed as literal arguments. Use `--` with tools that accept it before names starting with a dash.

The console shows each path, output, failed exit statuses and totals. A nonzero exit lets the next entry run. **Esc** in the console or **Ctrl+C** stops the current process group and cancels the queue. Earlier changes remain. **Ctrl+O** returns to the panels. Extract archive members first. Temporary panels are excluded.

### Edit menus and associations

Press **F2** in the panels to organize commands, or choose **F9 → Commands → File associations** to configure what **Enter**, **F3** and **F4** do for matching files. **End** jumps to File associations in the Commands menu.

| In either list | Action |
| --- | --- |
| **Insert** | Add an entry before the current row. In a new F2 entry, press **F2** again to switch between command and submenu. |
| **F4** or **Shift+F4** | Edit the highlighted entry. Editing a submenu preserves its children. |
| **Tab** or **F6** / **Shift+Tab** | Go to the next / previous field. **Ctrl+U** clears the current field. |
| **Enter** / **Esc** in the form | Save / discard changes. Saving a command never runs it. |
| **Ctrl+↑** / **Ctrl+↓** | Move the entry and save the new order. |
| **Delete** | Ask to remove the entry and its children. Press **Delete** again to confirm. **Enter** defaults to Cancel. |

For example, press **F2 → Insert → F2**, type `Tools`, press **Tab**, type `t` and press **Enter**. Open Tools with **t**, press **Insert**, then enter `List files`, `l` and `ls -la` in the three fields. Save with **Enter**. From the panels, **F2 → t → l** now runs the command. **Esc** or **←** returns to the parent menu.

Menus can be eight levels deep. An optional single letter or digit must be unique within its level, ignoring case. The same key can have a different meaning in a child menu. Macro controls stay at the root. These menu keys are active only in the open list.

Changes apply immediately and save to the profile’s `config.toml`. The first edit converts the original flat `[user_menu]` table to ordered `[[user_menu]]` entries with nested `[[user_menu.items]]` tables. Farma rewrites the edited section and keeps unrelated settings and comments. If another session changes the file, restart Farma before editing again. Only configure commands you trust. They run with your account’s permissions.

### Command customization

**Insert names and paths.** While building a command, use **Ctrl+Enter** for the active cursor name or **Ctrl+Shift+Enter** for the passive cursor name. **Ctrl+Alt+J** inserts all marked names, falling back to the cursor if nothing is marked. **Ctrl+Alt+P** inserts the active file’s full path. The insertion actions are also in **F9 → Commands**, including each panel’s folder. This menu works on terminals that intercept modified keys. **Ctrl+F** still opens panel fast find.

**Complete a word.** Type part of a command or filename, then press **Tab** on the nonempty command line. A single match fills the word. When several match, use the arrows and **Enter** to choose, or **Esc** to keep what you typed. Directories end in `/` so you can continue into them. Press **Enter** on the command line to run the finished command. With an empty line, **Tab** switches panels.

**Configure Enter, F3 and F4.** In your profile’s `config.toml`, add one `[[associations]]` table per rule. Each rule accepts `open`, `view` and `edit`, corresponding to those three keys. Masks use the same case-sensitive include/exclude syntax as the panels. When several rules match the requested action, Farma offers them in configuration order. When none match, the usual opener, viewer or editor takes over. Associated programs get the terminal for interactive use. F3 and F4 also honor associations on local Alt+F7 results, with the result’s containing directory as the working directory.

```toml
[[associations]]
mask = "*.log;*.out|private*"
description = "Read with less"
view = 'less -- !.!'

[user_menu]
"Find text in marked files" = 'grep -nF -- !?Find text?! !&'
```

In this example, **F3** opens a matching file in `less`. The **F2** command asks what to find, then runs `grep` against the marked names. Put these tables at the top level of your configuration. Use either the flat menu shown here or the [ordered menu](#edit-menus-and-associations) created by F2.

| Command template | Value |
| --- | --- |
| `!.!` | Name of the file under the cursor, including its extension |
| `!&` | Marked names as separate arguments, or the cursor name when there are no marks |
| `!\` and `!\!.!` | Panel directory with a trailing slash, and full cursor path |
| `!#` / `!^` / `![` / `!]` | Use the passive, active, left or right panel for subsequent file substitutions |
| <code>&#33;&#96;</code> / `!!` | Cursor file extension without its dot / literal exclamation mark |
| `!?Title?default!` | Ask for a value. Leave the default empty to start with a blank field. **Enter** accepts each answer. **Esc** cancels the entire command. |

In search results, `!&` uses the marked results. Entries outside the cursor file’s directory are passed by full path. Write substitutions as unquoted arguments, including when a filename or answer contains spaces. Use a TOML literal string (single quotes) for commands containing backslashes. Archive-panel members use Farma’s built-in viewer and extraction workflow. Extract a member before passing it to a local program. [Sample configuration](config/farma.toml) · [Terminal tests](tests/pty_commands.py)

### Folder history and shortcuts

**Alt+F12** opens the 64 most recently visited folders from both panels, newest first. Press **Enter** to return to a folder, **Ctrl+Shift+Enter** to open it in the opposite panel, or **Ctrl+Enter** to insert a local path into the command line. **Insert** locks or unlocks a row. **Shift+Delete** removes an unlocked history entry. **Esc** closes the list. Both local directories and directories inside supported archives can be revisited after restarting Farma.

| Folder shortcut action | Keys |
| --- | --- |
| Save or replace slot 0–9 with the active panel’s current folder | **Ctrl+Shift+digit** |
| Open a saved slot in the active panel | **Ctrl+digit** |
| View or manage all ten slots | **Commands → Folder shortcuts** or **Ctrl+Alt+B** |
| In the shortcuts list | Select a slot with a digit or the arrows. **F2** or **Insert** assigns the current folder, **F4** edits an absolute local path, **Delete** clears the slot and **Enter** opens it. |

Terminals often intercept modified digits or Alt+F12. Both lists are available from the **F9 → Commands** menu. With text already in the command line, Ctrl+digit inserts the saved local path for editing. A missing folder or archive member leaves the current panel in place.

History and shortcuts are saved in the profile’s `folders.json`. Set `remember_folders = false` to stop recording visits. Existing history remains available, and you can still set shortcuts. The separate `remember_panels` option controls startup directories. [Terminal regression](tests/pty_folders.py)

### Fast find in the current panel

Press **Ctrl+F** or choose **Commands → Fast find**. You can also start with **Alt+letter** when the shortcut is free. On macOS, Ctrl+F works when Option types accented characters. Type the beginning of a name in any case. The cursor moves immediately among the entries shown in the active panel, using its current sort and filter. Marks stay in place.

| While finding a name | Action |
| --- | --- |
| **↓ / ↑** or **Ctrl+Enter / Ctrl+Shift+Enter** | Cycle forward or backward through matches, wrapping at either end. |
| **Backspace** | Shorten the prefix. Bracketed paste accepts characters up to the first mismatch. |
| `?`, `*`, trailing `/` | Match one character, any number of characters, or directories only. For example, `*.rs` finds Rust filenames and `src/` finds a directory beginning with `src`. |
| **Esc** | Return to the panel with the cursor on the match. |
| **Enter**, **F3** | Open the selected entry or view the selected file. |

Alt menu shortcuts and configured bindings retain their usual actions. For a recursive filename or content search, use **Alt+F7**. [Fast find terminal tests](tests/pty_fast_find.py)

## Interface language in v0.8.0

Open **F9 → Options → Language**, select the language by its native name and press **Enter**. The panels update immediately. Farma remembers the choice in the `language` file beside `config.toml`, independently of the saved panel locations. With a new profile, Farma uses the active message locale, falling back to English.

English · Русский · Українська · 日本語 · Español · Deutsch · Italiano · Svenska

## Settings and keymaps

Copy [the sample configuration](config/farma.toml) as `config.toml` in your profile directory. Set `FARMA_HOME` to an absolute directory to use a separate profile. With the defaults, macOS uses `~/Library/Application Support/Farma`. Linux reads settings from `$XDG_CONFIG_HOME/farma` and writes session state to `$XDG_STATE_HOME/farma`, falling back to `~/.config/farma` and `~/.local/state/farma`.

```toml
remember_panels = true
quick_view = false

[user_menu]
"Disk space" = "df -h ."

[panels]
copy = ["F5", "Alt+C"]

[editor]
save = ["F2", "Ctrl+W"]

[viewer]
toggle_mode = ["F4", "x"]
```

Key names include `F1` through `F24`, `Space`, `Tab`, `PageUp` and single characters, with modifiers like `Ctrl+W` or `Shift+F5`. An action’s configured keys replace its defaults. F1 help shows the active keys and provides menu access to actions whose bindings were reassigned. Dialog controls remain fixed. On macOS, use Fn with a function key if the system uses that key for media controls, or open help with Alt+H.

## Discover plugins with F11

Press **F11** in the panels and select a plugin to see its formats, status and manifest or executable path. Release packages include **Delimited table**, a Python 3 plugin for CSV and TSV. Highlight a table and press **Ctrl+Q** to preview it. If a provider fails, Quick View tries the built-in preview and F11 shows the error.

Select a panel provider in **F11** and press **Enter** to browse it. **Enter** opens a folder, **F3** reads a virtual file, **Ctrl+PageUp** returns to the parent and **Esc** closes the panel. Release packages include the search-results provider. Its entries keep their original local paths or archive member identities. [Panel protocol](docs/plugins.md#install-a-panel-provider)

![F11 lists Delimited table and Search results, with the panel provider selected and its list and read capabilities visible](docs/screenshots/plugins.png)

To add another provider, install its directory under `plugins/` beside your `config.toml` and press **F5** inside F11 to reload. Plugins run with your account’s permissions. The plugin guide includes the user directories, manifest fields and a working example. [Plugin guide](docs/plugins.md#install-a-quick-view-plugin)

![A CSV file rendered by the Delimited table plugin in Quick View](docs/screenshots/table-preview.png)

### SFTP and Farma Safe

1. Add a named profile to `~/.ssh/config`. Verify the server’s host key through a trusted channel and register it with OpenSSH before connecting. Farma rejects unknown or changed keys.
2. Choose **F11 → SFTP**, select the profile and press **Enter**. By default Farma uses your OpenSSH keys or SSH agent.
3. Press **Enter** to open a folder and **F3** to view a file. **Ctrl+PageUp** goes back. **Esc** cancels a pending read or closes the current view.
4. To download a file, place the cursor on it and press **F5**. To download several files, use **Insert** to mark and advance or **Space** to toggle a mark. Marks take priority over the cursor.
5. Press **Enter** to use the opposite local panel’s folder. To change it, press **Shift+Tab**, then **Ctrl+U** and type or paste an existing folder path. Relative paths start at the suggested folder.

For a **download** conflict, choose **O** to overwrite, **S** to skip, **R** to rename or **A** to append. [Remember a choice](#copy-conflicts) with **M** for the current job. **Esc** or **Ctrl+C** stops the transfer. Completed files remain in place. Farma discards the partial file and leaves an existing destination intact.

**To upload**, open your source folder in the opposite local panel before connecting. Browse to the remote destination, press **Tab** to focus the local files, then select a file or mark several with **Insert** or **Space**. Press **F5**, check the profile and folder, then press **Enter**. **Tab** returns to the remote listing.

For each existing remote file, press **Enter** or **S** to skip, **R** to use a new name, **O** to overwrite or **Esc** to cancel. **Esc** or **Ctrl+C** during transfer stops the batch. Completed uploads stay in place. Farma stages each file privately and requests owner-only permissions, including on replacement. Overwriting briefly moves the original aside. If publication fails, Farma tries to restore it without replacing a competing file. If a connection drops or recovery fails, check the reported `.bak` or `.part` path before retrying. [Recovery steps and limits](docs/plugins.md#upload-recovery)

**Ctrl+R** reloads a folder. After a dropped or interrupted read, **Ctrl+R** returns to the profile list so you can reconnect. Farma checks remote metadata and the number of bytes read. SFTP v3 can miss changes that preserve all reported attributes, including size and the modification time in whole seconds.

For a password login, select the profile and press **F4** before connecting. Type the remote password, then enter and confirm a separate Safe passphrase of at least 12 characters. When you open that profile again, enter its Safe passphrase. **F8** on the profile asks for the passphrase and forgets the saved password. It leaves the remote account and files untouched.

Farma Safe encrypts each saved password. Keep the passphrase somewhere safe. Farma cannot recover it. F3 snapshots are limited to 64 MiB. F5 streams larger regular files to disk. Transfers support regular files only. Recursive folders and remote editing remain unavailable. [SSH profile example, Safe commands and limits](docs/plugins.md#sftp-workspace-and-farma-safe)

### Docker explorer

Docker is built into Farma and enabled by default. Install the Docker CLI on your PATH and configure a context. Press **F11**, select **Docker**, then press **Enter** on a context and a container. **F3** on **Container status** shows its image, state and ports. **F3** on **Recent logs** captures up to 200 lines and keeps the last 1 MiB of output. Close and reopen the file to refresh it. **Esc** cancels a pending request.

### Process inspector

Choose **F11 → Processes** to list visible local processes, newest first. Type part of a name or PID to filter the list. **Backspace** edits the filter. **Esc** clears it, then closes the panel.

Press **F3** or **Enter** for the executable, owner, parent PID, elapsed time, cumulative CPU time, resident memory and thread count. Close the viewer and press **F5** to refresh the list while keeping the filter. If the process exited or its PID was reused, Farma reports an expired entry. The inspector is read-only and built into every binary. [Platform details](docs/plugins.md#process-inspector)

### AI agent runs

Open the folder containing your exported runs in the active panel. Choose **F11 → AI agent runs**, press **Enter** on a run and use **F3** to read an artifact. **Ctrl+PageUp** returns to the list. **Esc** cancels a read or closes the panel. Folder names distinguish runs with the same title.

The inbox is built in and works offline. It reads local exports without starting an agent, contacting a model or applying changes. To try it from the repository or an extracted release, open `docs/agent-runs` in Farma. Each run has its own folder with a `run.json` manifest and the files it references. [Example export](docs/agent-runs/example/run.json) · [Export format](docs/plugins.md#ai-agent-runs)

### Kubernetes explorer

Kubernetes is built in and enabled by default. Install `kubectl` on your PATH and configure access to your cluster. Open **F11 → Kubernetes**, then choose a context, namespace and pod. Press **F3** on **Pod conditions**, or open a container and press **F3** on **Current logs** or **Previous logs**. Previous logs require a retained, terminated container instance. Each snapshot requests the last 200 lines, up to 1 MiB. Reopen it to refresh. **Esc** cancels a pending request.

The explorer uses your existing kubeconfig and RBAC permissions. It passes the selected context explicitly and leaves your current context unchanged. [Plugin guide](docs/plugins.md#kubernetes-explorer) · [Plugin roadmap](docs/PLAN.md#plugin-roadmap)

## Preview files and update ZIP archives

Press **Ctrl+Q** on a file. Quick View follows the cursor while you navigate. PNG, JPEG, WebP and GIF open with the built-in decoder. Animated GIF and WebP previews show the first frame by default. [TGK](docs/install.md#optional-tgk-previews) adds animated GIF, WebP and APNG playback and previews of AVIF, JPEG XL and simple SVG drawings.

| With Quick View open | Action |
| --- | --- |
| **Alt+=** / **Alt+-** | Zoom a still image in or out through Fit, 2×, 4× and 8×. Zoom centers on the image. |
| **Alt+0** | Fit the entire image to the panel. |
| **Alt+1** / **Alt+2** / **Alt+3** | Preview the beginning, midpoint or final frame of a video. |
| **[** / **]** | Step backward or forward by one nominal video frame, or turn a PDF page. |
| **Alt+6** | With TGK enabled, play a local video silently from the selected position or stop and return to the poster. Also toggles animated images. Remap with `media_play` in `[panels]`. |
| **Ctrl+P** | Open a local video in your preferred player. For a video inside an archive, use F5 to extract a copy first. |

![Farma showing a WebP illustration at 2× zoom in Kitty](docs/screenshots/image-zoom.png)

Farma uses native pixels in local Kitty, Ghostty, WezTerm and iTerm2 3.6+ sessions. Over SSH, inside a multiplexer or in other terminals, it draws colored character cells. Set `FARMA_GRAPHICS=cells` to select that renderer, or `FARMA_GRAPHICS=kitty` to request pixels on a connection that passes Kitty graphics sequences through. `NO_COLOR=1` uses grayscale characters.

![Farma showing the midpoint of a six-second harbor video in Quick View](docs/screenshots/video-preview.png)

Quick View reads MP4, M4V, MOV, WebM and MKV locally without copying the whole video to a temporary directory. For playback, Farma uses the macOS or Linux desktop default. Set `FARMA_PLAYER` to an absolute player executable, such as `/usr/bin/mpv`, to choose another. The player receives the selected path as one argument. F1 help lists the Quick View actions if your terminal intercepts a shortcut.

PDF previews show the selected page and its text. DOCX and ODT previews show paragraphs. Supported archive members use the same preview controls.

Run `farma --doctor` from a shell to check all five optional PDF and video tools. It prints each resolved path and a repair hint for any failed version check. Exit status 0 means all five succeeded. A missing tool affects only the corresponding preview features. Farma searches absolute directories on `PATH` and respects the overrides below.

For PDF, put Poppler’s `pdfinfo`, `pdftotext` and `pdftoppm` on PATH. For video, put `ffprobe` and `ffmpeg` on PATH. You can also set their absolute paths with `FARMA_PDFINFO`, `FARMA_PDFTOTEXT`, `FARMA_PDFTOPPM`, `FARMA_FFPROBE` and `FARMA_FFMPEG`. Missing tools leave available text or metadata visible. Install both sets of helpers with `brew install ffmpeg poppler` on Homebrew, or `sudo apt install ffmpeg poppler-utils` on Debian and Ubuntu.

### Preview a Git repository

Select a repository folder and press **Ctrl+Q**. If you are already inside the repository root, put the cursor on `..` to preview that repository. Linked worktrees and bare repositories also work. The preview shows the current branch or detached HEAD and the latest commits.

| While browsing Git | Action |
| --- | --- |
| **Ctrl+G** | Give the Git preview keyboard focus. |
| **↑ / ↓**, **PgUp / PgDn** | Select a row or move between pages of 24 commits or branches. |
| **B**, then **Enter** | Choose a local branch or remote-tracking ref. The working tree stays on its current branch. |
| **/**, then **Enter** | Search the displayed branch’s commit messages for literal text, or enter an unambiguous 7–64 digit hexadecimal hash. An empty search restores the full history. |
| **Enter** on a commit | Read its full hash, author, date and message. Scroll with **↑ / ↓**. |
| **Esc**, **Ctrl+Q** | Esc returns from details or branches, cancels search input, or gives focus back to the file panel. Ctrl+Q closes Quick View. |

Farma uses `git` from `PATH` and reads local objects. Browsing another branch works with uncommitted files. Moving the panel cursor to a different entry cancels a pending preview. [Git preview tests](tests/pty_git.py)

![Git Quick View showing the main branch and four commits for the selected fieldwork repository](docs/screenshots/git-history.png)

### Create an archive

Open the destination folder in the opposite panel. Mark files and folders with **Insert** or **Space**, then press **Shift+F1**. With no marks, Farma packs the item under the cursor. Enter a name, use **F6** to choose the format and press **Enter**. For example, entering `photos` and choosing TGZ creates `photos.tgz`. The selected format determines the suffix. TGZ also accepts `.tar.gz`.

| Format | Create | Browse and extract | Change existing members |
| --- | --- | --- | --- |
| ZIP | Built in | Yes | Add, replace, delete |
| TGZ (gzip-compressed TAR) | Built in | Yes | — |
| RAR | Requires the `rar` command on `PATH` | Yes, with system libarchive | — |
| TAR (uncompressed) | — | Yes | — |
| 7z, TAR.XZ, TAR.BZ2 | — | Yes, with system libarchive | — |

**Esc** cancels creation. Farma stages the output and requires a fresh destination name, so an existing archive is preserved. Selections may contain regular files and folders, including empty ones, up to 20,000 entries and 512 MiB of file contents. For RAR, install the command-line writer for your platform and check that `command -v rar` finds it in the terminal where you launch Farma. [RARLAB downloads](https://www.rarlab.com/download.htm)

With a ZIP open in the passive panel, **F5** adds local selections to the current ZIP directory. Confirm before matching files are replaced. In a ZIP panel, **F8** removes selected members after confirmation. ZIP writes stage and verify a new archive before replacing the original. Other archive panels are read-only.

### Browse and extract an archive

Press **Enter** on an archive, navigate to a member, and press **F3** to read it or **Ctrl+Q** for Quick View. **F5** extracts the marked items, or the current item, to the other local panel. Existing destination files use the [copy conflict choices](#copy-conflicts). **Enter** on `..` at the archive root returns to the containing folder.

7z, single-volume RAR (including RAR5), TAR.XZ and TAR.BZ2 use the system libarchive runtime. Farma also recognizes `.txz`, `.tbz` and `.tbz2`. Encrypted archives, split volumes and unsupported codecs produce a diagnostic. Reading RAR requires only libarchive. [Runtime installation](docs/install.md#archive-readers-v0120)

## View and edit text

**F3** opens a read-only viewer for local files and archive members. The viewer and editor share 199 bundled syntax definitions for source code, markup and data, including Python, Rust, TypeScript, shell, SQL, JSON, YAML, TOML and Markdown. Farma recognizes filenames such as `Dockerfile` and `Makefile`, and can identify extensionless scripts from their shebang. Unknown text opens in plain text. Press F4 inside the viewer to switch between text and hex. [Bundled syntax catalog](https://docs.rs/two-face/latest/two_face/#syntaxes)

![F3 viewer showing highlighted YAML in survey.yaml inside fieldnotes.zip](docs/screenshots/viewer.png)

Press **Shift+F8** in the viewer to read a file as UTF-8, UTF-16LE, UTF-16BE, Windows-1251, Windows-1252 or CP866. The viewer recognizes Unicode byte-order marks (BOMs). Switching encodings keeps your position in the original bytes and leaves the file untouched.

In the viewer, press **F7** or **Ctrl+F**, enter case-sensitive text and press **Enter**. **Shift+F7** finds the next match and **Alt+F7** finds the previous one. Both wrap at the end of the file. **Esc** cancels a running search and leaves the viewer open. **Ctrl+G** jumps to a byte offset, such as `1048576` or `0x100000`, in text, dump or hex mode. These actions are also available through **F1** help.

| Choose the source encoding with Shift+F8 | Find Cyrillic text at its original byte offset |
| --- | --- |
| ![F3 code-page menu with Windows-1251 selected for stations.ini](docs/screenshots/viewer-code-pages.png) | ![F3 highlighting the matching station register text and showing its byte offset](docs/screenshots/viewer-encoded-search.png) |

### Editor actions

Open a file with **F4**, then press **F11**. The built-in actions work offline.

| Action | Where to put the cursor |
| --- | --- |
| Match bracket or select inside brackets | On or just after either delimiter in `()`, `[]`, `{}`, `<>` or `«»`. Matching counts nested pairs of the same kind. |
| Uppercase or lowercase | On a word, or select a continuous range. Unicode conversions can change the length of a word. |
| Reflow paragraph | In a paragraph, or select text. Farma joins lines and wraps at word boundaries at 72 columns, keeping the first line’s indentation. |

Use **Ctrl+Z** to undo a change in one step and **F2** to save. Rectangular selections need to be cleared first. For custom transformations, [configure an editor extension](docs/plugins.md#editor-actions). Only run programs you trust.

### System clipboard

| Where | Keys and result |
| --- | --- |
| File panels | **Ctrl+Insert** copies the marked names in panel order, or the current name with no marks. **Alt+Shift+Insert** copies full paths. Archive members use `archive.zip!/folder/file`. |
| Command line | **Ctrl+Insert** copies a nonempty command. **Ctrl+Shift+Insert** always copies panel names. **Shift+Insert** or **Ctrl+V** pastes text into the command line. Line breaks become spaces. Check the command before pressing Enter. |
| F3 | **Ctrl+Insert** copies the current search match as text in the viewer’s encoding. |
| F4 | **Ctrl+Insert** copies a selection, **Shift+Delete** or **Ctrl+X** cuts it. With no selection these keys use the current line. **Shift+Insert** or **Ctrl+V** pastes. **Ctrl+Z** undoes a cut or paste. |

Rectangular blocks stay on Farma’s internal clipboard across editors. Paste uses the last copied block until a successful system copy. **Ctrl+Alt+V** always requests the system clipboard. Farma keeps your text when a cut fails. Clipboard text is limited to 8 MiB. Names containing line breaks or invalid UTF-8 cannot be copied as a list.

macOS supplies `pbcopy` and `pbpaste`. Linux uses `wl-copy` and `wl-paste` from `wl-clipboard` on Wayland or `xclip` on X11. A desktop clipboard must be available on the host running Farma. Terminal paste still works without these helpers. If your keyboard lacks Insert, use **F1** or [remap the keys](config/farma.toml).

### Advanced viewing and editing

| In the F3 viewer | Keys |
| --- | --- |
| Wrap text to the terminal width | **F2** toggles wrapping. **Shift+F2** selects character or word wrapping. |
| Read a continuous dump | **Shift+F4** switches between text and dump. **F4** toggles hex and returns to the previous mode. **F2** in dump returns to text. Dump rows ignore newlines and reserve a cell per byte or UTF-16 unit. Dots stand in for controls and characters that cannot fit. |
| Find a pattern | **F7 → F6** switches to regular expressions. Try `^ERROR [0-9]+`. **Shift+F7** and **Alt+F7** repeat in either direction with wraparound. Matches use the selected encoding and report byte offsets, including in archives. The Rust regex engine checks each line separately, skips empty matches and stops with a message if a line exceeds 1 MiB. |
| Set or recall one of ten positions in the open viewer | **Ctrl+Shift+digit** sets a bookmark. **Ctrl+digit** recalls it. When the terminal intercepts these keys, use **Alt+B** to set or **Alt+J** to recall, then enter the digit. |
| Find exact bytes | **F7** opens search. Use **F4** in the prompt to switch between text and hex. Enter pairs such as `DE AD BE EF`. Repeat forward with **Shift+F7** or backward with **Alt+F7**. |
| Edit at this position | **F6** opens a local file in the built-in editor using the viewer’s encoding. **F12** switches back to the viewer. If the file already has an editor with unsaved changes, Farma resumes that buffer and its cursor. Archive members can be extracted with **F5** from the panels. |

| In the F4 editor | Keys |
| --- | --- |
| Bookmark an editor position | **Alt+B** sets a bookmark and **Alt+J** recalls it. Enter a digit from 0 to 9 and press **Enter**. **Ctrl+Shift+digit** and **Ctrl+digit** are direct shortcuts. Each open editor keeps its own bookmarks through edits, undo and F12 switches. |
| Go to a line | **Alt+F8** or **Ctrl+G**, then a one-based line or `line:column`. |
| Find or replace a pattern | **Ctrl+F** finds and **Ctrl+R** replaces. **F6** in the search prompt toggles regex. Patterns match within each line. Use numbered or named captures in the replacement, such as `$1` or `${name}`. In the replacement prompt, **Enter** replaces one match and **F6** replaces all. **Ctrl+Z** undoes a replace-all. |
| Edit a rectangle | Hold **Alt+Shift** and use the arrows. **Ctrl+Insert** copies, **Shift+Delete** cuts and **Shift+Insert** pastes the block, including into another open editor. **Ctrl+U** clears the selection. |
| Choose line endings | **Shift+F2** opens Save As. **F6** cycles through preserving the original endings, LF, CRLF and CR. **F8** chooses the output encoding. |

![F4 Replace dialog with a regular expression matching numbered station keys in survey.toml](docs/screenshots/editor-regex.png)

From a local panel, **Shift+F4** or **F9 → Files → Open or create file** prompts for a filename. An existing file opens for editing. A new file appears on disk at the first successful save. Cancelling or discarding the draft leaves the directory untouched.

**F4** from the panels opens a local file for editing. Colors update while you type and when you undo an edit.

![F4 editor showing a Python script with highlighted keywords, functions and strings](docs/screenshots/editor.png)

In the editor, use Ctrl+Z and Ctrl+Y for undo and redo. Ctrl+F searches for literal text, F3 finds the next match, and Ctrl+R replaces a match. Shift+arrow keys extend a selection. Ctrl+N or Ctrl+Space completes words from the buffer without a language server.

**F4** opens text directly. If a parked file has changed on disk, F4 reloads it unless you have unsaved edits. **F6** in the viewer uses the same detection and keeps an explicit **Shift+F8** choice. The title bar shows the detected encoding. Farma recognizes Unicode byte-order marks and checks for UTF-8, UTF-16, Windows-1251, Windows-1252 and CP866. Short files without a BOM can be ambiguous. If the text looks wrong, press **Shift+F8** before editing and choose the correct encoding. A failed reload keeps the current text on screen. **F2** keeps the current encoding and existing line endings. The editable file limit is 8 MiB.

To convert, press **Shift+F2** (or **Ctrl+Shift+S**), then **F8** to choose the output encoding. Enter a new filename to create a copy, or leave the path empty to convert the current file. UTF-8 and both UTF-16 byte orders are available with or without a BOM. If Windows-1251, Windows-1252 or CP866 cannot represent a character, the editor reports the error and keeps the files and edits intact.

The example below converts the Windows-1251 station register into a separate UTF-16LE file.

| Choose UTF-16LE with a BOM | Enter the new filename in Save As |
| --- | --- |
| ![F4 output encoding menu with UTF-16LE + BOM selected](docs/screenshots/editor-output-encoding.png) | ![F4 Save As showing stations-unicode.ini and UTF-16LE + BOM](docs/screenshots/editor-save-converted.png) |

Open the saved copy with **F3**, then press **F4** for hex view. The first two bytes, `FF FE`, are the UTF-16LE byte-order mark.

![F3 hex view of stations-unicode.ini beginning with FF FE](docs/screenshots/viewer-converted-hex.png)

External editor services are opt-in. Set `FARMA_LSP` to an absolute language-server executable path. If you installed rust-analyzer with rustup, use the toolchain’s executable.

```sh
FARMA_LSP="$(rustup which rust-analyzer)" cargo run --locked -- /path/to/project/src
```

Use `FARMA_LSP_ARGS` for an optional JSON array of arguments. `FARMA_HIGHLIGHTER` and `FARMA_HIGHLIGHTER_ARGS` configure an external colorizer. [Editor plugin protocol](docs/plugins.md#editor-plugins-in-farma)

## Test Farma

Run the unit and terminal tests from the project root.

```sh
cargo test --locked
cargo build --locked
python3 tests/pty_smoke.py
python3 tests/pty_milestone2.py
python3 tests/pty_file_ops.py
python3 tests/pty_editor.py
python3 tests/pty_encoding.py target/debug/farma
python3 tests/pty_rich.py
python3 tests/pty_media.py
python3 tests/pty_settings.py
python3 tests/pty_search.py
python3 tests/pty_panel_viewer.py
python3 tests/pty_compare_plugins.py
python3 tests/pty_recursive.py target/debug/farma
python3 tests/pty_classic.py
python3 tests/pty_foreground.py target/debug/farma
python3 tests/pty_advanced_documents.py target/debug/farma
python3 tests/pty_document_controls.py target/debug/farma
python3 tests/pty_advanced_copy.py target/debug/farma
python3 tests/pty_attributes.py target/debug/farma
python3 tests/pty_temp_panel.py target/debug/farma
```

To include the real language-server check, pass `--rust-analyzer "$(rustup which rust-analyzer)"` to `tests/pty_editor.py`.

To check actual terminal colors in F3 and F4, install `benchmarks/requirements.txt` in a Python virtual environment and run `python tests/pty_syntax.py`.

## Rewrite design

The local reference checkout, when present at `Far-Manager/`, contains excerpts from several file managers. Far Group’s upstream source and help define the Windows behavior. The Unix port far2l provides a runnable comparison on the two target platforms. [Source inventory and traced workflows](docs/source-map.md)

| Document | What it covers |
| --- | --- |
| [Source map](docs/source-map.md) | Which code belongs to which project, how commands reach the editor and plugins, and where to check an ambiguous behavior |
| [Feature and plugin roadmap](docs/PLAN.md) | v0.45.1 includes 41 of 43 items, including the [gallery](docs/PLAN.md#thumbnail-gallery). [Remaining work](docs/PLAN.md#remaining-work) covers interactive agents and patch review. |
| [Far compatibility audit](docs/far-parity.md) | How the shipped keyboard, file, editor and plugin workflows compare with Far Manager |
| [Architecture](docs/architecture.md) | Terminal and shell ownership, async scheduling, filesystem semantics, editing and memory limits |
| [Plugin contract and format support](docs/plugins.md) | Shipped panel and preview protocols, editor integrations, archive formats and proposed API extensions |
| [Delivery and performance tests](docs/delivery.md) | Feature scope by milestone, the first implementation slice, platform tests and the comparison that would justify a speed or memory claim |
| [Install and package Farma](docs/install.md) | Release archive contents, checksum verification and clean-install checks |
| [far2l benchmarks](docs/benchmarks.md) | Measured startup and memory, platform details and gate results |

## Project decisions

- **Compatibility means workflows and keyboard commands.** Existing Windows DLLs, far2l native modules and LuaMacro scripts require porting or an adapter. The first public extension API is a versioned local process protocol. Familiar F-keys have menu equivalents for terminals that intercept them.
- **Make expensive features pay for themselves when opened.** Keep panels, file operations and text/hex viewing in the core. Start archive, language and media helpers on demand. A missing helper leaves local file management usable.
- **Measure responsiveness and memory together.** Farma met the warm startup and idle RSS targets against far2l on macOS and Linux. Copy throughput and syntax-highlighted editor memory missed their targets. [Qualification results](docs/benchmark-gates.md)

## License

Farma is released under the [MIT License](LICENSE). The [Far Manager license](docs/far-manager-license.md) and bundled dependency notices cover their respective material.

## Author

[Renat "MpaK" Ibragimov](http://aomega.co)

[Made in Austin ✩ Texas](http://aomega.co)

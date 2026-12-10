# Farma feature plan

At v0.9.0, items 1 and 3–12 have shipped, item 2 is partial, and items 13–17 are planned. Order numbers stay fixed across releases. The full Far comparison records additional gaps and their dependencies, including directory history, panel modes, multi-document screens, macros and virtual panels. [Compatibility audit](far-parity.md)

| Order | Feature | First complete workflow | Effort | Status in v0.7.0 |
| --- | --- | --- | --- | --- |
| 1 | Alt+F7 file and content search | Search a local directory tree by filename mask, literal content, or both. Browse results while the search runs, open one with F3 or F4, reveal it in its folder, or mark several and copy them with F5. Cancel while the panels remain responsive. | Medium–large | Done |
| 2 | Preview diagnostics | Show which preview helper failed, its path and a repair hint. Run `farma --doctor` to check FFmpeg, ffprobe and Poppler before opening a file. | Small | Partial · missing-helper messages exist. The diagnostic command is planned. |
| 3 | Panel sorting, filtering and selection by mask | Sort by size or modification time, toggle hidden entries and mark every file matching a mask for F5. Preserve the cursor and marks across sorting. | Medium | Done |
| 4 | Search inside the F3 viewer | Find text in a multi-gigabyte log, step through matches in either direction and jump to a byte offset with bounded memory use. | Medium | Done |
| 5 | Video previews and playback | Inspect frames from the beginning, middle and end, step through a clip or open it in the preferred player. Preview large local videos without copying the entire file to scratch space. | Medium | Done · start, midpoint, end, frame stepping and external playback. |
| 6 | Sharper image previews | Add WebP and GIF, zoom and fit-to-panel. Display pixels in graphics-capable terminals and retain character-cell previews over SSH and in other terminals. | Medium | Done · WebP/GIF first frame, zoom, fit, native pixels and cell fallback. |
| 7 | Move to Trash | Recover deleted local files through macOS or Linux Trash. Offer permanent deletion explicitly and indicate when a filesystem cannot use Trash. | Medium | Done · F8 moves local selections to system Trash. Shift+F8 confirms permanent deletion. |
| 8 | Move folders across drives | Use F6 to move a directory across filesystems. Verify copied entries before removing their sources and report what remains after cancellation or a full disk. | Large | Done · staged and verified folder moves, collision handling and source-retention reports. |
| 9 | Compare the two panels | Mark one-sided files and differences in size or modification time, optionally compare contents, then review and copy selected differences with F5. | Medium | Done · Ctrl+Alt+D compares visible entries in local and archive panels. Esc preserves the previous marks. |
| 10 | F11 plugin menu and discovery | List installed plugins, supported file types and startup errors. Exercise discovery with an independently installed preview plugin. | Large | Done · F11 discovers preview providers, lists configured editor services and shows errors. F5 reloads the registry. |

## Completed in v0.9.0

| Order | Feature | Shipped behavior |
| --- | --- | --- |
| 11 | Open a local file with Enter | Launches the default desktop application with a single absolute path and reports launcher failures. Directories and supported archives open in the panel. |
| 12 | Confirm deletion with Delete | Delete and F8 share the same configurable panel action. It confirms moving local entries to Trash or removing ZIP members. Marks take precedence over the cursor. |

## Next tasks

| Order | Feature | Current behavior and implementation | Acceptance check | Effort |
| --- | --- | --- | --- | --- |
| 13 | Choose a text encoding in the F3 viewer | Open the code-page selector with Shift+F8, as in Far Manager. Start with UTF-8, UTF-16 LE/BE, Windows-1251 and CP866. Reuse the windowed reader and track original byte offsets when decoding. | Open a Cyrillic fixture in two encodings, switch to hex at the same byte, and search decoded text across a read boundary. Viewing leaves the file byte-identical. | Medium |
| 14 | Convert and save a file in another encoding in F4 | The editor already preserves UTF-8 and BOM-marked UTF-16. Share item 13’s encoding catalog, offer an output encoding in Shift+F2 (Save As), and validate representability before the staged save. | Round-trip a Windows-1251 file through UTF-8, verify bytes and line endings, and keep the original when the chosen encoding cannot represent a character. | Medium |
| 15 | Create ZIP, RAR or TGZ archives from selected files and folders | Extend the existing ZIP creation dialog with a format selector. Use the built-in ZIP writer, add a gzip-compressed TAR writer and evaluate an embeddable RAR writer for interoperability and redistribution. Offer the installed RAR command as a fallback through the same dialog. | Pack a mix of files and nested folders in each available format. Check the result with an independent reader. Cancellation preserves any previous archive. Explain how to enable RAR when its writer is missing. | Large |
| 16 | Browse and extract popular archive formats | ZIP, TAR and TAR.GZ already support browsing and F5 extraction. Add 7z, RAR, TAR.XZ and TAR.BZ2 to the archive worker. Report unsupported variants, including encryption, explicitly. | Browse and extract representative archives on both platforms. Verify file hashes, collision prompts, cancellation, path confinement and extraction limits. | Large |
| 17 | Preview Git repositories, browse branches and search commits | Add a read-only repository view to Quick View with branch selection, paged history, commit details and search by message or hash. Compare an embedded Git backend against invoking the installed `git` executable. | Test branches, detached HEAD, an empty repository, search and a missing system Git. Measure stripped binary size and startup on both platforms. Prefer the embedded backend if its size is acceptable, otherwise detect and use system Git. | Large |

Items 13 and 14 share an encoding catalog and test files. The viewer must retain the byte position when switching encodings. The editor must decode using the source encoding before writing in the chosen output encoding. [Far Manager viewer and editor shortcuts](https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4)

Items 15 and 16 need separate read and write capability lists. For example, libarchive lists RAR among its input formats, while RAR creation needs a writer of its own. Item 17 can use paged Git history and message filtering from the system executable while the size comparison is underway. [libarchive formats](https://www.libarchive.org/) · [Git history and filtering](https://git-scm.com/docs/git-log)

## Verification

The comparison and plugin terminal tests copy marked differences in both directions, compare an archive with a folder, cancel a large comparison, and install a separate preview provider into a fresh profile. They exercise F11 reload, invalid manifests, failed launches and the built-in fallback. [Comparison and plugin tests](../tests/pty_compare_plugins.py)

Alt+F7 met the 50 ms navigation target during a 10,000-file search on macOS and Linux. The terminal tests exercise panel sorting and masking through F5, and viewer search and byte jumps on a multi-gigabyte sparse file. [Search measurements](benchmark-gates.md#navigation-during-search) · [Panel and viewer tests](../tests/pty_panel_viewer.py)

The media tests check WebP/GIF decoding, pixel uploads and cleanup, zoom, color changes while seeking, and the path passed to an external player. A 512 MiB test video verifies that the helpers read the original file. [Media terminal tests](../tests/pty_media.py)

File-operation tests exercise F8 recovery, Shift+F8 permanent deletion, collisions and cancellation during a cross-drive folder move. Release checks also filled a disposable APFS volume on macOS and a size-limited tmpfs on Linux. Both retained the source file with its original SHA-256 and removed the staged copy. Cancelling an APFS move immediately after publication left all 1,280 destination files byte-identical and reported the originals that remained. [File-operation terminal tests](../tests/pty_file_ops.py)

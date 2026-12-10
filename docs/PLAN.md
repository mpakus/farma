# Farma feature plan

Version 0.5.0 completes items 1, 3, 4, 5 and 6. The status column records which parts of each workflow are available. The order numbers stay fixed so issues and releases can refer to them.

| Order | Feature | First complete workflow | Effort | Status in v0.5.0 |
| --- | --- | --- | --- | --- |
| 1 | Alt+F7 file and content search | Search a local directory tree by filename mask, literal content, or both. Browse results while the search runs, open one with F3 or F4, reveal it in its folder, or mark several and copy them with F5. Cancel while the panels remain responsive. | Medium–large | Done |
| 2 | Preview diagnostics | Show which preview helper failed, its path and a repair hint. Run `farma --doctor` to check FFmpeg, ffprobe and Poppler before opening a file. | Small | Partial · missing-helper messages exist. The diagnostic command is planned. |
| 3 | Panel sorting, filtering and selection by mask | Sort by size or modification time, toggle hidden entries and mark every file matching a mask for F5. Preserve the cursor and marks across sorting. | Medium | Done |
| 4 | Search inside the F3 viewer | Find text in a multi-gigabyte log, step through matches in either direction and jump to a byte offset with bounded memory use. | Medium | Done |
| 5 | Video previews and playback | Inspect frames from the beginning, middle and end, step through a clip or open it in the preferred player. Preview large local videos without copying the entire file to scratch space. | Medium | Done · start, midpoint, end, frame stepping and external playback. |
| 6 | Sharper image previews | Add WebP and GIF, zoom and fit-to-panel. Display pixels in graphics-capable terminals and retain character-cell previews over SSH and in other terminals. | Medium | Done · WebP/GIF first frame, zoom, fit, native pixels and cell fallback. |
| 7 | Move to Trash | Recover deleted local files through macOS or Linux Trash. Offer permanent deletion explicitly and indicate when a filesystem cannot use Trash. | Medium | Planned · F8 currently deletes permanently. |
| 8 | Move folders across drives | Use F6 to move a directory across filesystems. Verify copied entries before removing their sources and report what remains after cancellation or a full disk. | Large | Planned · cross-device moves currently support regular files and symlinks. |
| 9 | Compare the two panels | Mark one-sided files and differences in size or modification time, optionally compare contents, then review and copy selected differences with F5. | Medium | Planned |
| 10 | F11 plugin menu and discovery | List installed plugins, supported file types and startup errors. Exercise discovery with an independently installed preview plugin. | Large | Planned · editor plugins are configured by executable path. |

## Verification

Alt+F7 met the 50 ms navigation target during a 10,000-file search on macOS and Linux. The terminal tests exercise panel sorting and masking through F5, and viewer search and byte jumps on a multi-gigabyte sparse file. [Search measurements](benchmark-gates.md#navigation-during-search) · [Panel and viewer tests](../tests/pty_panel_viewer.py)

The media tests check WebP/GIF decoding, pixel uploads and cleanup, zoom, color changes while seeking, and the path passed to an external player. A 512 MiB test video verifies that the helpers read the original file. [Media terminal tests](../tests/pty_media.py)

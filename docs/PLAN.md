# Farma feature plan

Item 1 is implemented in the source build. Items 2–10 are planned in priority order. Effort includes implementation and verification on both macOS and Linux. [Alt+F7 usage](../README.md#find-files-with-altf7)

| Order | Feature | First complete workflow | Effort |
| --- | --- | --- | --- |
| 1 | Alt+F7 file and content search | Search a local directory tree by filename mask, literal content, or both. Browse results while the search runs, open one with F3 or F4, reveal it in its folder, or mark several and copy them with F5. Cancel while the panels remain responsive. | Medium–large |
| 2 | Preview diagnostics | Show which preview helper failed, its path and a repair hint. Run `farma --doctor` to check FFmpeg, ffprobe and Poppler before opening a file. | Small |
| 3 | Panel sorting, filtering and selection by mask | Sort by size or modification time, toggle hidden entries and mark every file matching a mask for F5. Preserve the cursor and marks across sorting. | Medium |
| 4 | Search inside the F3 viewer | Find text in a multi-gigabyte log, step through matches in either direction and jump to a byte offset with bounded memory use. | Medium |
| 5 | Video previews and playback | Inspect frames from the beginning, middle and end, step through a clip or open it in the preferred player. Preview large local videos without copying the entire file to scratch space. | Medium |
| 6 | Sharper image previews | Add WebP and GIF, zoom and fit-to-panel. Display pixels in graphics-capable terminals and retain character-cell previews over SSH and in other terminals. | Medium |
| 7 | Move to Trash | Recover deleted local files through macOS or Linux Trash. Offer permanent deletion explicitly and indicate when a filesystem cannot use Trash. | Medium |
| 8 | Move folders across drives | Use F6 to move a directory across filesystems. Verify copied entries before removing their sources and report what remains after cancellation or a full disk. | Large |
| 9 | Compare the two panels | Mark one-sided files and differences in size or modification time, optionally compare contents, then review and copy selected differences with F5. | Medium |
| 10 | F11 plugin menu and discovery | List installed plugins, supported file types and startup errors. Exercise discovery with an independently installed preview plugin. | Large |

## Next release milestone

Items 1–3 form the next release milestone. With item 1, you can already search a project for `*.toml` files containing a setting, inspect a match with F3, return to the results, mark two matches and copy them into the opposite panel. Search met the 50 ms p95 navigation target across 500 keypresses per platform. [Benchmark results](benchmark-gates.md#navigation-during-search)

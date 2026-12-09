# Rust rewrite of Far Manager for macOS and Linux

Build a terminal file manager around Far’s two-panel workflow. A user should be able to select files in one panel, copy them to the other, enter an archive, preview a member, and open a source file in an editor with highlighting and completion. The same commands should work over SSH and in a local terminal. A graphical terminal can additionally display image, document and video thumbnails.

## Run Farma

Run this in a macOS or Linux terminal with stable Rust.

```sh
rtk cargo run --locked -- /path/to/left /path/to/right
```

Explicit paths take precedence over the last saved directories. A missing or unavailable saved path falls back to the current directory. Tab switches panels. Use the arrows, Home, End, and Page Up/Down to move, Enter to open a directory, and Backspace to go to its parent. Space toggles a mark, and Insert toggles and advances. F5 copies the marked items or the current entry to the other panel. Press Enter to confirm, then use O to replace or merge, S to skip, or Escape to cancel if a destination exists.

| Key | Action |
| --- | --- |
| F1 or Alt+H | Open help for the panels, editor or viewer. Select a command and press Enter to run it. In the panels, ? also opens help. |
| F3 | View the current file. F4 or X toggles text and hex. Arrow keys, Page Up/Down, Home and End navigate the view. Esc or F3 returns to the panels. |
| F4 | Edit the current local text file. F2 saves, F12 saves to a new path, and Esc returns to the panels. |
| F6 | Move the marked entries or current item to the other panel. Shift+F6 or R renames a single selected item in place. |
| F7 | Create a directory in the active panel. |
| F8 | Permanently delete selected entries and directory contents. Press Y at the confirmation to proceed. |
| Enter on ZIP, TAR, TAR.GZ or TGZ | Browse an archive. Use F3 to view a member and F5 to extract selected entries to the other panel. Backspace at the archive root restores the original panel. |
| Ctrl+Q or V | Show or hide Quick View in the passive panel. Use `[` and `]` to turn PDF pages. |
| Shift+F5 or Z | Create a ZIP in the other local panel from the marked entries or current item. |
| Esc | Back out of a dialog or cancel the active file operation. |
| F10 or Q | Exit. |

File jobs run one at a time in the background. A staged overwrite keeps the original file in place until the replacement is complete. Cancellation preserves entries already copied, moved or deleted. Same-filesystem moves use rename, while cross-filesystem moves support regular files and symlinks whose metadata can be preserved. A directory on a different filesystem stays in place with an error. Directory listings are synchronous.

## Settings and keymaps

Copy [the sample configuration](config/farma.toml) as `config.toml` in your profile directory. Set `FARMA_HOME` to an absolute directory to use a separate profile. With the defaults, macOS uses `~/Library/Application Support/Farma`. Linux reads settings from `$XDG_CONFIG_HOME/farma` and writes session state to `$XDG_STATE_HOME/farma`, falling back to `~/.config/farma` and `~/.local/state/farma`.

```toml
remember_panels = true
quick_view = false

[panels]
copy = ["F5", "c"]

[editor]
save = ["F2", "Ctrl+W"]

[viewer]
toggle_mode = ["F4", "x"]
```

Key names include `F1` through `F24`, `Space`, `Tab`, `PageUp` and single characters, with modifiers like `Ctrl+W` or `Shift+F5`. An action’s configured keys replace its defaults. F1 help shows the active keys and provides menu access to actions whose bindings were reassigned. Dialog controls remain fixed. On macOS, use Fn with a function key if the system uses that key for media controls, or open help with Alt+H.

## Preview files and update ZIP archives

Quick View follows the cursor. PNG and JPEG show a scaled thumbnail, PDF shows a page and its text, DOCX and ODT show paragraphs, and MP4, MOV, WebM and MKV show video metadata and a poster frame. It renders thumbnails as colored terminal cells. Set `NO_COLOR=1` for grayscale characters. Local files and supported archive members use the same preview controls.

For PDF, put Poppler’s `pdfinfo`, `pdftotext` and `pdftoppm` on PATH. For video, put `ffprobe` and `ffmpeg` on PATH. You can also set their absolute paths with `FARMA_PDFINFO`, `FARMA_PDFTOTEXT`, `FARMA_PDFTOPPM`, `FARMA_FFPROBE` and `FARMA_FFMPEG`. Missing tools leave available text or metadata visible.

With a ZIP open in the passive panel, **F5** adds local selections to the current ZIP directory. Confirm before matching files are replaced. In a ZIP panel, **F8** removes selected members after confirmation. ZIP writes stage and verify a new archive before replacing the original. TAR and TAR.GZ remain read-only.

## Edit text

Use Ctrl+Z and Ctrl+Y for undo and redo. Ctrl+F searches for literal text, F3 finds the next match, and Ctrl+R replaces a match. Shift+arrow keys extend a selection. Ctrl+N or Ctrl+Space opens completion. The built-in colorizer highlights Rust, and the editor can complete words from the buffer without a server.

The editor preserves UTF-8 and BOM-marked UTF-16, including the original BOM and existing line endings. It caps editable files at 8 MiB and offers F3 for other inputs. F2 stages a replacement and checks whether the destination changed. Use F12 to save a new copy while keeping the original, or use the explicit overwrite or reload choice when a save conflict is shown.

Plugins are opt-in. Set `FARMA_LSP` to an absolute language-server executable path. If you installed rust-analyzer with rustup, use the toolchain’s executable.

```sh
FARMA_LSP="$(rtk proxy rustup which rust-analyzer)" rtk cargo run --locked -- /path/to/project/src
```

Use `FARMA_LSP_ARGS` for an optional JSON array of arguments. `FARMA_HIGHLIGHTER` and `FARMA_HIGHLIGHTER_ARGS` configure an external colorizer. [Editor plugin protocol](docs/plugins.md#editor-plugins-in-farma)

Run the unit tests and terminal smoke test from the project root.

```sh
rtk cargo test --locked
rtk cargo build --locked
rtk proxy python3 tests/pty_smoke.py
rtk proxy python3 tests/pty_milestone2.py
rtk proxy python3 tests/pty_editor.py
rtk proxy python3 tests/pty_rich.py
rtk proxy python3 tests/pty_settings.py
```

To include the real language-server check, pass `--rust-analyzer "$(rtk proxy rustup which rust-analyzer)"` to `tests/pty_editor.py`.

## Rewrite design

The local reference checkout, when present at `Far-Manager/`, contains excerpts from several file managers. Far Group’s upstream source and help define the Windows behavior. The Unix port far2l provides a runnable comparison on the two target platforms. [Source inventory and traced workflows](docs/source-map.md)

| Read | What it decides |
| --- | --- |
| [Source map](docs/source-map.md) | Which code belongs to which project, how commands reach the editor and plugins, and where to check an ambiguous behavior |
| [Architecture](docs/architecture.md) | Terminal and shell ownership, async scheduling, filesystem semantics, editing and memory limits |
| [Plugin contract and format support](docs/plugins.md) | How to implement a colorizer, completion provider, archive panel or previewer, including fallbacks and failure handling |
| [Delivery and performance tests](docs/delivery.md) | Feature scope by milestone, the first implementation slice, platform tests and the comparison that would justify a speed or memory claim |
| [Install and package Farma](docs/install.md) | Release archive contents, checksum verification and clean-install checks |
| [far2l benchmarks](docs/benchmarks.md) | Measured startup and memory, platform details and gate results |

## Project decisions

- **Compatibility means workflows and keyboard commands.** Existing Windows DLLs, far2l native modules and LuaMacro scripts require porting or an adapter. The first public extension API is a versioned local process protocol. Familiar F-keys have menu equivalents for terminals that intercept them.
- **Make expensive features pay for themselves when opened.** Keep panels, file operations and text/hex viewing in the core. Start archive, language and media helpers on demand. A missing helper leaves local file management usable.
- **Measure responsiveness and memory together.** The proposed release gates include 20% lower warm startup time and 20% lower idle resident memory than far2l on each OS, with a separate input-latency gate during file operations. Include child processes and report feature-on results. All targets await measurements.

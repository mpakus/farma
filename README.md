# Rust rewrite of Far Manager for macOS and Linux

Build a terminal file manager around Far’s two-panel workflow. A user should be able to select files in one panel, copy them to the other, enter an archive, preview a member, and open a source file in an editor with highlighting and completion. The same commands should work over SSH and in a local terminal. A graphical terminal can additionally display image, document and video thumbnails.

## Run the first milestone

Run this in a macOS or Linux terminal with stable Rust.

```sh
rtk cargo run --locked -- /path/to/left /path/to/right
```

Both paths default to the current directory. Tab switches panels. Use the arrows, Home, End, and Page Up/Down to move, Enter to open a directory, and Backspace to go to its parent. Space toggles a mark, and Insert toggles and advances. F5 copies the marked items or the current entry to the other panel. Press Enter to confirm, then use O to replace or merge, S to skip, or Escape to cancel if a destination exists.

A copy runs in the background, so you can browse while it runs. Press Escape to stop it. An overwrite leaves the original file in place until the replacement is complete. Entries already copied before cancellation stay in the destination. The copy preserves symlinks as links and regular file modes and modification times. F10 or Q exits. The first milestone runs one copy job at a time and lists each directory synchronously.

Run the unit tests and terminal smoke test from the project root.

```sh
rtk cargo test --locked
rtk cargo build --locked
rtk proxy python3 tests/pty_smoke.py
```

## Rewrite design

The local reference checkout, when present at `Far-Manager/`, contains excerpts from several file managers. Far Group’s upstream source and help define the Windows behavior. The Unix port far2l provides a runnable comparison on the two target platforms. [Source inventory and traced workflows](docs/source-map.md)

| Read | What it decides |
| --- | --- |
| [Source map](docs/source-map.md) | Which code belongs to which project, how commands reach the editor and plugins, and where to check an ambiguous behavior |
| [Architecture](docs/architecture.md) | Terminal and shell ownership, async scheduling, filesystem semantics, editing and memory limits |
| [Plugin contract and format support](docs/plugins.md) | How to implement a colorizer, completion provider, archive panel or previewer, including fallbacks and failure handling |
| [Delivery and performance tests](docs/delivery.md) | Feature scope by milestone, the first implementation slice, platform tests and the comparison that would justify a speed or memory claim |

## Project decisions

- **Compatibility means workflows and keyboard commands.** Existing Windows DLLs, far2l native modules and LuaMacro scripts require porting or an adapter. The first public extension API is a versioned local process protocol. Familiar F-keys have menu equivalents for terminals that intercept them.
- **Make expensive features pay for themselves when opened.** Keep panels, file operations and text/hex viewing in the core. Start archive, language and media helpers on demand. A missing helper leaves local file management usable.
- **Measure responsiveness and memory together.** The proposed release gates include 20% lower warm startup time and 20% lower idle resident memory than far2l on each OS, with a separate input-latency gate during file operations. Include child processes and report feature-on results. All targets await measurements.

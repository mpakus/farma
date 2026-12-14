@/Users/mpak/.codex/RTK.md

## Far Manager compatibility

Use [the compatibility audit](docs/far-parity.md) for shipped behavior and known gaps, and [the feature plan](docs/PLAN.md) for numbered work. Keep existing task numbers stable. Architecture and delivery documents also contain proposed designs.

For a parity change, trace the user action in the pinned Far Group help and C++ handler, then follow the corresponding Farma input, state and operation paths. The local `Far-Manager/` directory is a mixed source sample. For plugin features, identify the upstream provider and the Farma entry point. Use far2l for Unix benchmarks and record which build was measured. [Source inventory](docs/source-map.md)

When behavior changes, update the relevant audit row and any affected plan item. Link the Rust implementation and a focused test. For keyboard changes, exercise the real terminal dispatch in its active context. For operations on files, check what happens when the cursor and marks disagree, when the target is an archive member, and when the user cancels. Document deliberate differences in destructive shortcuts before changing a default.

## Keeping the audit current

- Record the Farma tag and commit, Far Group revision and review date in [the audit](docs/far-parity.md#verification-scope). Separate released behavior, locally reproduced defects, proposed changes and historical runs. State which OS, build and fixtures actually ran.
- Count a [roadmap](docs/PLAN.md) item as shipped when its stated workflow is reachable. Keep the first release tag and update the current controls, tests and totals. Track narrower Far differences in the audit and [plugin inventory](docs/PLAN.md#far-manager-plugin-inventory). Keep unassigned recommendations outside the numbered totals.
- Use pinned source links for the optional `Far-Manager/` sample. For default keys follow [settings](src/settings.rs) through [dispatch](src/main.rs), including dialogs, the command line and the active document. Verify menu and remapped entry points independently when they share a handler.
- Distinguish host actions from the [external panel protocol](docs/plugins.md#panel-protocol-10). Exercise the method through the host before claiming support. Keep provider IDs, local paths and archive identities separate. A Safe credential type alone does not establish a working transport.

## Regression checks

- For copy, delete or comparison changes, exercise marks A/B with the cursor on C through the default keys and a writable ZIP. Check both comparison modes, exact marked sides, directory exclusion in metadata mode, and cancellation. Run `tests/pty_cursor_ops.py`, `tests/pty_file_ops.py` and `tests/pty_compare_plugins.py` on macOS and Linux.

- For rename changes, keep Shift+F6, its remapping and Files → Rename in place on the cursor. F6 → R follows the single move source and F11 → Batch rename uses the selection. Exercise no marks, A marked and A+B marked with C focused. Verify source and destination bytes, retained marks, cancellation, collisions, replacements and ZIP handling. Run [cursor operations](tests/pty_cursor_ops.py), [move](tests/pty_milestone2.py) and [batch rename](tests/pty_batch.py) on macOS and Linux. [Audit](docs/far-parity.md#differences-that-affect-the-result-of-a-command)
- For document changes, check F3 → F6 with detected and manually chosen encodings, F2 after marking files, dirty F12 buffers and external replacement after a save. Repeat from temporary results. Use `tests/pty_encoding.py`, `tests/pty_documents.py`, `tests/pty_temp_panel.py` and `tests/pty_working_sets.py`.
- For P11 and P12, keep P03 exports readable offline. Use a fixture agent to check exactly which text is sent, cancellation and transcript consent. Keep Safe secrets out of prompts and logs. Test stale revisions, rejected hunks, Unicode boundaries, one-step undo and unchanged disk contents until save. Start with `tests/pty_agent_runs.py` and `tests/pty_actions.py`.
- For a destructive confirmation, test a replacement at the same pathname between opening the dialog and pressing Yes. Check the replacement’s contents and the worker’s reported result. Use an isolated fixture for Trash and permanent deletion. [File-operation PTY](tests/pty_file_ops.py)
- For updater changes, run `python3 tests/pty_updates.py target/debug/farma` on macOS and Linux. Use disposable install prefixes and record requests separately for metadata and packages. Check consent, skip across restart, disabled automatic checks, cancellation, checksums, atomic replacement and the Homebrew command path. Use the packaged binary for clean-install verification.
- For mounted-volume changes, run `python3 tests/pty_volumes.py target/debug/farma` on both platforms. It uses a temporary APFS image on macOS and a directory on the existing /dev/shm mount on Linux. Verify passive-panel focus and selection when the menu opens from the keyboard and from F9.
- For folder history and shortcut changes, exercise restart, overlapping sessions, local and archive folder jumps, active/passive targeting, cancellation, missing destinations and disabled recording. Keep raw Unix path bytes separate from display text. Run `python3 tests/pty_folders.py target/debug/farma` on macOS and Linux.
- For in-panel fast find, exercise both local and archive listings, forward and reverse wraparound, retained marks, terminal paste and Japanese input. Run `python3 tests/pty_fast_find.py target/debug/farma`.
- For Git preview changes, use disposable repositories and verify HEAD, refs and working-tree contents after browsing. Exercise message and hash search against the selected branch, detached and unborn HEAD, linked worktrees, bare repositories, missing Git and cancellation. Keep repository reads off the UI thread and preserve the helper’s deadline and output limit. Run `python3 tests/pty_git.py target/debug/farma`.
- For an archive reader change, exercise Enter, F3 and F5 on macOS and Linux with independently produced fixtures. Check marked-folder extraction, Unicode names, destination collisions, cancellation during staging, changed archives, size limits and confined paths. Keep new formats on the worker’s validated member-stream path. Update the README capability table when read or write support changes. Run `python3 tests/pty_archive_formats.py target/debug/farma` with the system libarchive runtime available. [Archive fixtures](tests/fixtures/archives/README.md)
- For ZIP metadata changes, check the local source against the written member with an independent reader. Include the format’s timestamp precision. [ZIP PTY](tests/pty_rich.py)
- For video seeking, check the displayed frame as well as the position label. If the installed FFmpeg lacks fixture encoders, pass `--fixture-ffmpeg /path/to/encoder` to the media test. The preview still uses the FFmpeg on `PATH`. [Media PTY](tests/pty_media.py)
- For preview helper changes, run `python3 tests/doctor.py target/debug/farma` and verify actual rendering separately with [the packaged tests](docs/install.md#verify-a-clean-install). For performance claims, repeat the [paired benchmarks](docs/benchmark-gates.md) with matching settings and report file fidelity and timing together.
- Capture README screenshots from the running TUI with disposable files and an isolated profile. Keep the screenshots next to the keys that produce them. Identify working-tree fixes separately from the latest tagged release in the compatibility audit.

## Interface translations

Every new module and every change to user-facing text must ship in English, Russian, Ukrainian, Japanese, Spanish, German, Italian and Swedish in the same commit. This applies to menus, buttons, prompts, help, CLI usage, status messages and application-generated errors.

Use `crate::i18n::tr` for fixed labels and `crate::i18n::format` for complete messages with numbered placeholders such as `{0}`. Add or update the matching row in `locales/*.tsv`. Use the column order `en ru uk ja es de it sv`, separated by tabs. Keep the same placeholders in every translation. Translators may reorder them. Use literal `\n` for a line break within a field.

Keep file names, user input, command output, external diagnostics and protocol identifiers intact. Measure terminal text in display cells for alignment and mouse hit targets. Check localized controls at narrow widths and with Japanese wide characters. Run `cargo test --locked` and `python3 tests/pty_language.py target/debug/farma` after building the current executable.

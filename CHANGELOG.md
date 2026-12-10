# Changelog

## Unreleased

- F3 and F4 share syntax highlighting for programming languages, markup, scripts and configuration files. F3 also colors text inside archives. F4 updates highlighting as you edit.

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

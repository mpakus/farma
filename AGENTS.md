@/Users/mpak/.codex/RTK.md

## Interface translations

Every new module and every change to user-facing text must ship in English, Russian, Ukrainian, Japanese, Spanish, German, Italian and Swedish in the same commit. This applies to menus, buttons, prompts, help, CLI usage, status messages and application-generated errors.

Use `crate::i18n::tr` for fixed labels and `crate::i18n::format` for complete messages with numbered placeholders such as `{0}`. Add or update the matching row in `locales/*.tsv`. Use the column order `en ru uk ja es de it sv`, separated by tabs. Keep the same placeholders in every translation. Translators may reorder them. Use literal `\n` for a line break within a field.

Keep file names, user input, command output, external diagnostics and protocol identifiers intact. Measure terminal text in display cells for alignment and mouse hit targets. Check localized controls at narrow widths and with Japanese wide characters. Run `cargo test --locked` and `python3 tests/pty_language.py target/debug/farma` after building the current executable.

# Build and install a Farma package

Farma packages contain the executable, a sample keymap and settings file, release documentation, and third-party notices for the locked build. A package’s companion SHA-256 file checks its bytes. The build manifest records the target, compiler, Git revision when available, and minimum macOS or required glibc symbol version. Use the same architecture as the destination host.

## Create a package

Run from the source checkout with Python 3.11 or later and the Rust toolchain. The packaging script reads Mach-O load commands with `otool` on macOS and ELF symbol requirements with `readelf` on Linux.

```sh
python3 scripts/package.py
```

The default output directory is `target/dist`. Use `--output DIR` to place both the archive and its checksum elsewhere. The script builds for the host by default. To cross-compile, pass `--target TRIPLE` and provide the corresponding Rust target, linker, and an executable reader for that format. The script supports arm64 and x86-64 package names for Linux and macOS. Each build still needs platform-specific testing.

Choose a codesigning identity with `--sign-identity ID` on macOS, or use `--sign-identity -` for an ad-hoc signature. The v0.1.0 macOS archives use ad-hoc signatures. Downloads from a browser can require approval in macOS Privacy & Security before opening. [Apple’s guidance on opening downloaded apps](https://support.apple.com/en-us/102445)

## Install and run

Verify the SHA-256 file in the download directory using `shasum -a 256 -c PACKAGE.tar.gz.sha256` on macOS or `sha256sum -c PACKAGE.tar.gz.sha256` on Linux. Extract with `tar -xzf PACKAGE.tar.gz` and run the extracted `bin/farma` in a terminal. Keep the archive’s companion documentation and notices with the installation.

Farma can run from a read-only installation directory. To configure it, copy `config/farma.toml` from the archive to `config.toml` in the user profile. On Linux the configuration directory is `$XDG_CONFIG_HOME/farma` or `~/.config/farma`. On macOS it is `~/Library/Application Support/Farma`. Set `FARMA_HOME` to an absolute path to keep configuration and state together in a separate profile.

The editor, ZIP/TAR browsing and PNG/JPEG and office text previews ship with the executable. Video previews use `ffmpeg` and `ffprobe`. PDF previews use `pdfinfo`, `pdftoppm`, and `pdftotext` from Poppler. Put the helpers on PATH or configure their absolute executable paths. [Controls and helper overrides](../README.md#preview-files-and-update-zip-archives)

## Verify a clean install

Run the verifier from the checkout as an ordinary user. It validates the archive, extracts it into a temporary read-only prefix, and runs the terminal suites against the installed binary with a fresh profile.

```sh
python3 scripts/check_install.py target/dist/PACKAGE.tar.gz
python3 scripts/check_install.py target/dist/PACKAGE.tar.gz --with-helpers
```

The second command requires the media helpers and exercises video and PDF previews. Pass `--rust-analyzer PATH` to include real language-server completion. Source and native test coverage, signature state, and benchmark results remain separate parts of release qualification.

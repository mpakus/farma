# Build and install a Farma package

Farma packages contain the executable, a sample settings file and keymap, release documentation, and third-party notices for the locked build. The included CSV/TSV preview plugin uses Python 3 and lives under `share/farma/plugins/delimited`. Keep the extracted directory layout so F11 can find it. A package’s companion SHA-256 file checks its bytes. The build manifest records the target, compiler, Git revision when available, and minimum macOS or required glibc symbol version. Use the same architecture as the destination host.

## Install or upgrade

**Homebrew on macOS or Linux**

```sh
brew install mpakus/tap/farma
farma --version
```

Use `brew upgrade farma` for updates and `brew uninstall farma` to remove it.

**User installation on macOS or Linux**

```sh
curl -fsSL https://github.com/mpakus/farma/releases/latest/download/install.sh | sh
```

The installer selects the archive for your OS and CPU, checks the minimum OS or glibc version, and verifies the archive against the SHA-256 embedded in that release’s installer. It uses curl, tar and either sha256sum or shasum. It installs the executable, notices and documentation under `~/.local/share/farma/` and links `~/.local/bin/farma` to the executable. Follow the printed PATH instruction if your shell cannot find `farma`. Rerun the same command to upgrade. Each release also has a version-pinned installer under its own GitHub release assets.

To uninstall the script installation, remove the `~/.local/bin/farma` link and the installed release directories under `~/.local/share/farma/`. Both installation methods keep settings and saved panel locations in your profile.

## Updates from inside Farma

Choose **F9 → Options → Check for updates**. The optional daily check uses curl to request release metadata over HTTPS. Enabling checks, disabling them and skipping a version are saved in your Farma profile. Automatic checks start off. The prompt shows the installed and available versions, an excerpt from the release notes and the full release URL. [Prompt choices](../README.md#optional-update-checks)

| Running installation | What Update now does |
| --- | --- |
| `brew install mpakus/tap/farma` | Runs `brew update`, checks the tap offers the selected version, and runs `brew upgrade mpakus/tap/farma`. Homebrew manages the transaction once the upgrade begins. |
| Public per-user installer | Verifies SHA-256, the target in `build.json` and the new executable’s version. Publishes the complete package under `~/.local/share/farma/` and atomically switches the `~/.local/bin/farma` link. The previous release directory remains available. |
| Extracted release archive | Stages and verifies the complete new package on the same filesystem, then swaps it with the running package directory. The previous tree, including any added files, is retained beside it under `.farma-update-*/package/`. The parent directory must be writable and the filesystem must support atomic directory exchange. |
| Source checkout or copied executable without its package manifest | Use your existing build or installation method. Release downloads are linked in the update prompt. |

If the download, checksum, version check or atomic switch fails, the standalone launcher continues to point to the working installation. Restart after a successful update.

## Optional PDF and video previews

Install the helpers with the package manager you already use.

| Platform | Command |
| --- | --- |
| Homebrew on macOS or Linux | `brew install ffmpeg poppler` |
| Debian or Ubuntu | `sudo apt install ffmpeg poppler-utils` |

Run `farma --doctor` from the shell you use to start Farma. It checks `ffmpeg`, `ffprobe`, `pdfinfo`, `pdftotext` and `pdftoppm` and reports missing or broken tools with repair hints. A failed check returns exit status 1. This checks the helper programs. Use [the package tests](#verify-a-clean-install) with `--with-helpers` to verify rendering.

The panels, editor, ZIP and TGZ writers, archive panels, image previews and office text previews work with the base source build.

## Optional TGK previews

Farma 0.45.1 can use [Terminal Graphics Kit](https://github.com/terminal-graphics/tgk) as a separate helper. Install the [upstream bundle](https://github.com/terminal-graphics/tgk/releases/tag/v0.2.0) with its Ladybird runtime and put `bin/tg` on your PATH. Keep the runtime next to the executable in the original directory structure. Upstream provides macOS 15+ Apple silicon and Linux x86-64 builds. For video, install FFmpeg and ffprobe as described above.

```sh
# Apple silicon
brew install --cask terminal-graphics/tap/tgk

# Check the installed tools and enable TGK for this session
farma --doctor
FARMA_GRAPHICS=tgk farma
```

From v0.45.1, Farma sets the scale for its own TGK process. Retina displays no longer need a `TGK_SCALE` override.

Set `FARMA_TGK` to the absolute path of the TGK `tg` executable if another program has the same name. An empty value disables the helper. The doctor reports discovery only. Its exit status still depends on the five PDF and video checks.

Open **Ctrl+Q** or [the thumbnail gallery](../README.md#review-photos-in-a-thumbnail-grid). Focused animations start automatically. Press **Alt+6** to play or stop. In Quick View, use **Alt+1**, **Alt+2**, **Alt+3** or **[** and **]** to choose a starting point. The preview has no audio. **Ctrl+P** opens the external player for normal playback.

With TGK disabled or unavailable, Farma keeps its normal image and video poster paths. TGK-only formats fall back to text or file information in Quick View and a placeholder in the gallery. The terminal still uses Farma’s automatic Kitty or cell renderer. `FARMA_GRAPHICS=cells`, `FARMA_GRAPHICS=kitty` and `NO_COLOR=1` bypass TGK. [Limits and protocol](plugins.md#tgk-media)

Run `python3 tests/pty_tgk.py target/debug/farma` with FFmpeg installed for the protocol fixture. Add `--tg /absolute/path/to/tg` for live decoding. [Platform results](far-parity.md#verification-scope)

## Optional camera previews

[Thumbnails and full-screen review](../README.md#review-photos-in-a-thumbnail-grid) use the same camera decoders as Quick View. Install only the formats you need.

| Preview | Homebrew | Debian 12 | Executable override |
| --- | --- | --- | --- |
| HEIC / HEIF | `brew install libheif` | `sudo apt install heif-thumbnailer` | `FARMA_HEIF_THUMBNAILER` |
| Camera RAW | `brew install libraw` | `sudo apt install libraw-bin` | `FARMA_DCRAW_EMU` |
| Video posters | `brew install ffmpeg` | `sudo apt install ffmpeg` | `FARMA_FFMPEG` |

Run `farma --doctor` to see the paths to `heif-thumbnailer` and `dcraw_emu`. Camera tool discovery is informational. The five PDF and video probes above still determine the exit code. Set an override to an absolute executable path, or to an empty string to disable that helper. Camera and codec support depends on the installed builds.

For a rendering check, run `python3 tests/pty_gallery_media.py target/debug/farma` from the checkout. It generates disposable DNG, HEIC, JPEG, PNG and MP4 files. The fixture generator also needs `heif-enc` (Debian package `libheif-examples`). [Decode limits](plugins.md#gallery-media)

## Optional RAR creation (v0.11.0)

Install the RAR command-line writer for your platform, then run `command -v rar` in the shell that starts Farma. Choose RAR with F6 in the Shift+F1 dialog. To verify a local installation of the writer, run `python3 tests/pty_pack.py target/debug/farma --rar-dir /path/to/rar-directory` from the source checkout with `bsdtar` on PATH. [RARLAB downloads](https://www.rarlab.com/download.htm) · [Archive controls](../README.md#create-an-archive)

## Desktop clipboard

macOS uses the built-in `pbcopy` and `pbpaste` tools. On Linux install `wl-clipboard` for Wayland or `xclip` for X11. Run Farma inside the desktop session that owns the clipboard. The [clipboard shortcuts](../README.md#system-clipboard) start helpers only on request. The clean-install tests substitute temporary helpers and never require a live desktop.

## Archive readers (v0.12.0)

macOS supplies libarchive. On Linux, install your distribution’s libarchive 3 runtime providing `libarchive.so.13` to browse 7z, RAR, TAR.XZ and TAR.BZ2. On Debian 12 the command is `sudo apt install libarchive13`. The worker loads the library when one of these formats is opened. ZIP, TAR and TGZ use the built-in readers. Creating RAR archives separately requires the writer described above.

To check the reader from a source checkout, run `cargo build --locked` and `python3 tests/pty_archive_formats.py target/debug/farma`. The suite includes small RAR and 7z fixtures and uses Python’s standard library to create compressed TARs.

## Create a package

Run from the source checkout with Python 3.11 or later and the Rust toolchain. The packaging script reads Mach-O load commands with `otool` on macOS and ELF symbol requirements with `readelf` on Linux.

```sh
python3 scripts/package.py
```

The default output directory is `target/dist`. Use `--output DIR` to place both the archive and its checksum elsewhere. The script builds for the host by default. To cross-compile, pass `--target TRIPLE` and provide the corresponding Rust target, linker, and an executable reader for that format. The script supports arm64 and x86-64 package names for Linux and macOS. Each build still needs platform-specific testing.

Choose a codesigning identity with `--sign-identity ID` on macOS, or use `--sign-identity -` for an ad-hoc signature. For a Developer ID release, supply your Developer ID Application identity. The packager enables hardened runtime and secure timestamping. Add `--notary-profile NAME` to submit the signed executable to Apple using stored notarytool credentials. Packaging then requires an Accepted response and records its submission ID in `build.json`. The same signed executable goes into the download archive. Downloads from a browser can require approval in macOS Privacy & Security before opening. [Apple’s guidance on opening downloaded apps](https://support.apple.com/en-us/102445)

## Manual installation

Verify the SHA-256 file in the download directory using `shasum -a 256 -c PACKAGE.tar.gz.sha256` on macOS or `sha256sum -c PACKAGE.tar.gz.sha256` on Linux. Extract with `tar -xzf PACKAGE.tar.gz` and run the extracted `bin/farma` in a terminal. Keep the archive’s companion documentation and notices with the installation.

Farma can run from a read-only installation directory. To configure it, copy `config/farma.toml` from the archive to `config.toml` in the user profile. On Linux the configuration directory is `$XDG_CONFIG_HOME/farma` or `~/.config/farma`. On macOS it is `~/Library/Application Support/Farma`. Set `FARMA_HOME` to an absolute path to keep configuration and state together in a separate profile.

The editor, ZIP/TAR browsing and PNG/JPEG/WebP/GIF and office text previews ship with the executable. Video previews use `ffmpeg` and `ffprobe`. PDF previews use `pdfinfo`, `pdftoppm`, and `pdftotext` from Poppler. Put the helpers on PATH or configure their absolute executable paths. [Controls and helper overrides](../README.md#preview-files-and-update-zip-archives)

## Verify a clean install

Run the verifier from the checkout as an ordinary user. It validates the archive, extracts it into a temporary read-only prefix, and runs the terminal suites against the installed binary with a fresh profile.

```sh
python3 scripts/check_install.py target/dist/PACKAGE.tar.gz
python3 scripts/check_install.py target/dist/PACKAGE.tar.gz --with-helpers
```

The standard suite includes grid navigation, full-screen review and two-shot comparison for v0.44.0 and later. The second command requires the media helpers and exercises video and PDF previews. From v0.45.0 it also checks TGK playback and fallback with a protocol fixture and real FFmpeg. If the system FFmpeg lacks a fixture encoder, pass `--fixture-ffmpeg PATH` to generate the media files with a separate encoder. Playback still uses FFmpeg on PATH. Add `--with-gallery-media` with the [camera tools](#optional-camera-previews) installed to check HEIC, DNG, large photos and video posters against the packaged binary. Pass `--rust-analyzer PATH` to include real language-server completion. Pass `--cross-device-dir DIR` to exercise Trash recovery and folder moves with a writable test directory on a separate mounted filesystem. Source and native test coverage, signature state, and benchmark results remain separate parts of release qualification.


## Publish installers for a release

Once clean-install checks have passed for all four archives, run the following in the Farma checkout. The generator reads the version from Cargo.toml and verifies the archives against their sidecars and build manifests.

```sh
python3 scripts/install_assets.py --dist dist
```

Attach `dist/install.sh` to the same GitHub release as the four archives and checksum files. The latest-download URL follows GitHub’s latest release. To update an existing release, supply its version explicitly to the generator and upload the installer to the matching tag.

Copy the generated `dist/farma.rb` to `Formula/farma.rb` in the Homebrew tap. Commit and push the formula after its release URLs are live. In a fresh environment, run the README install commands, `farma --version`, and `brew test mpakus/tap/farma`. Check both the installer and Homebrew on macOS and Linux. [Farma Homebrew tap](https://github.com/mpakus/homebrew-tap)

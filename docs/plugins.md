# Plugin API and format support

Farma 0.45.0 discovers file-panel and Quick View providers by manifest. External editor actions, highlighting and Rust LSP completion use explicitly configured executables. Archives use Farma’s own worker. External programs run with the user’s OS permissions. The [unified protocol](#proposed-unified-wire-contract) and extension roles below are design proposals. Use [the current entry points](PLAN.md#what-a-plugin-can-do-today) for integrations. [Shipped capabilities and Far SDK comparison](far-parity.md#shell-customization-and-extensions)

## Editor plugins in Farma

F3 and F4 use the same Syntect colorizer and the syntax definitions curated by the bat project. Farma detects the language from the filename, compound extension or first line. The viewer uses the member name inside an archive. Syntax colors and the editor's buffer-word completion work offline. [Bundled syntax catalog](https://docs.rs/two-face/latest/two_face/#syntaxes)

For language-server completion in Rust files, point `FARMA_LSP` at an absolute executable such as rust-analyzer. Provide extra arguments as a JSON string array in `FARMA_LSP_ARGS`. The adapter synchronizes the open UTF-8 buffer, translates LSP positions to byte ranges, and applies an accepted completion as one undo step. Buffer-word completion remains available when the server is missing, incompatible or slow.

An external colorizer can be set with `FARMA_HIGHLIGHTER` and optional `FARMA_HIGHLIGHTER_ARGS` using the same path and argument conventions. The editor starts the explicitly configured program for a bounded request. Each frame is a four-byte big-endian length followed by UTF-8 JSON. Stdout is reserved for replies.

1. The host sends `{"method":"hello","major":1}`. Reply with `{"major":1}`.
2. The host sends an `editor.highlight` request with `revision`, `path`, `text`, `start_byte` and `end_byte`. Return the same revision and a `spans` array.
3. Each span supplies `start_byte`, `end_byte` and a `kind` of `comment`, `string`, `keyword`, `type`, `number` or `function`. The offsets are half-open UTF-8 byte ranges. The editor checks the boundary and revision before applying a span.

F4 colors editable documents up to the editor's 8 MiB limit. It parses in the background and reuses earlier line states after edits. Both screens display individual lines over 8 KiB in plain text. F3 streams the file and keeps recent parser states. After a distant jump it looks back up to 128 display rows. A multiline string or comment that starts farther back can show approximate colors until the viewer recovers its context.

External highlighting and LSP completion accept snapshots up to 256 KiB. A valid external response overrides built-in editor colors for the current revision and viewport. The fixture implements the protocol above. [Test colorizer](../tests/highlight_fixture.py)

### Editor actions

F4 → F11 offers built-in [text actions](../README.md#editor-actions). To add **Run extension on selection**, set `FARMA_EDITOR_ACTION` to an absolute executable path. Optional `FARMA_EDITOR_ACTION_ARGS` takes a JSON array of strings. The panels’ F11 registry shows the configured program. The editor launches it only when you explicitly choose the action on a linear selection of up to 256 KiB. The process runs with your account’s permissions.

Use the same framing and `hello` exchange as the highlighter. A fresh process has two seconds for the exchange, with a 1 MiB limit per frame. **Esc** cancels the request. The host supplies only the selected text, the revision and its half-open byte range in the UTF-8 buffer. For example, selecting `雪` inside `[雪]` sends a request like this.

```json
{"method":"editor.action","revision":7,"start_byte":1,"end_byte":4,"text":"雪"}
```

Reply with the same revision and an absolute range inside that selection. This example replaces the selection with `snow`.

```json
{"revision":7,"start_byte":1,"end_byte":4,"replacement":"snow"}
```

Omit `replacement` to select the returned range or move the cursor to an empty range. An empty replacement string deletes the range. The [editor](../src/editor/actions.rs) rejects stale revisions, invalid offsets, split characters and split CRLF pairs. Replacements follow normal editor character and size checks and undo as a single edit. [Provider and terminal fixtures](../tests/pty_actions.py)

## Install a Quick View plugin

Press **F11** to list discovered preview plugins and configured editor services. Each entry shows its role, supported formats, installation path and status. F4 highlighter and language-server results remain visible in F11 after the editor closes. **F5** rescans both locations and refreshes Quick View. A preview provider starts when **Ctrl+Q** previews a matching local file or archive member. Discovery happens on the first plugin menu or preview request.

Use one directory per plugin. Put its `plugin.toml` and executable together under one of these roots.

| Installation | Plugin root |
| --- | --- |
| macOS user | `~/Library/Application Support/Farma/plugins/` |
| Linux user | `$XDG_CONFIG_HOME/farma/plugins/`, defaulting to `~/.config/farma/plugins/` |
| Explicit profile | `$FARMA_HOME/plugins/` with an absolute `FARMA_HOME` |
| Binary package or Homebrew | `<prefix>/share/farma/plugins/` alongside `<prefix>/bin/farma` |

User plugins take precedence, followed by packaged plugins. Within each root, directories are sorted by name. The first available provider matching the filename extension wins. A repeated ID is listed as shadowed. Opening a panel in a directory containing a manifest has no effect on discovery.

The release includes **Delimited table**, a standalone Python 3 executable that previews CSV and TSV files. It shows field counts, a sample of records and where a large input was truncated. From a source checkout you can install a separate user copy by setting `plugin_root` to the appropriate directory above and running the following commands. The destination directory name must be unused.

```sh
mkdir -p "$plugin_root"
mkdir "$plugin_root/delimited"
install -m 644 examples/plugins/delimited/plugin.toml "$plugin_root/delimited/plugin.toml"
install -m 755 examples/plugins/delimited/preview.py "$plugin_root/delimited/preview.py"
```

Press **F5** in the **F11** menu, select a CSV in a file panel and press **Ctrl+Q**. [Delimited table source](https://github.com/mpakus/farma/tree/v0.7.0/examples/plugins/delimited)

### Preview protocol 1.0

Each manifest is a regular UTF-8 TOML file of at most 16 KiB. Each root can contain up to 128 entries. The executable must resolve inside its package and have execute permission. The current preview role accepts filename extensions without a leading dot and matches them case-insensitively. Plugins run with your account’s permissions.

```toml
id = "org.farma.delimited"
name = "Delimited table"
executable = "preview.py"
protocol_major = 1
roles = ["preview.render"]
extensions = ["csv", "tsv"]
```

Each request uses a fresh process and a two-second deadline. Frames use UTF-8 JSON preceded by a four-byte, unsigned big-endian length, with a 1 MiB maximum. Write only frames to stdout. The host closes the pipes, terminates the process group and reaps the process on completion, cancellation or timeout.

1. Farma sends `{"method":"hello","major":1}`. The plugin replies with `{"major":1}`.
2. Farma sends one `preview.render` frame. The optional `language` field carries the active interface language code so providers can localize their own headings. The payload includes a display-safe leaf name, lowercase extension, total byte length, base64-encoded prefix of up to 64 KiB and a flag indicating whether more bytes exist. It uses the same input contract for local files and archive members.
3. Reply with the request ID and either a text result or an error. The heading allows 128 characters. The result accepts up to 160 lines of 512 characters each and 32 KiB total line content. Terminal controls, embedded line separators and directional overrides are rejected. Put one line in each array element.

```json
{"id":"h1","method":"preview.render","params":{"name":"sample.csv","extension":"csv","size":8,"data":"YSxiCjEsMgo=","truncated":false}}
```

```json
{"id":"h1","result":{"heading":"Table preview","lines":["2 columns","a │ b","1 │ 2"]}}
```

Return an error as `{"id":"h1","error":{"message":"Expected UTF-8 CSV"}}`. F11 records startup and request errors. Quick View falls back to its built-in handling of the selected file. Cancellation discards the obsolete request and leaves the plugin’s previous status intact.

## Install a panel provider

Install the manifest and executable in the same plugin roots as Quick View providers. Press **F11**, select the provider and press **Enter**. **Enter** opens a folder or file, **F3** views a file, **Ctrl+PageUp** returns to the parent and **Esc** closes the provider browser. Read and navigation requests run in the background. Escape during a request cancels it. A provider supplies an opaque ID for each row. Two rows may have the same display name.

```toml
id = "org.example.catalog"
name = "Catalog"
executable = "catalog"
protocol_major = 1
roles = ["panel.list", "panel.read"]
```

### Panel protocol 1.0

The preview protocol's framing and major-version handshake also apply to panel providers. A fresh process handles each directory listing or file read and may receive several requests before exit. Identifiers must remain usable across processes. The host keeps the executable's working directory inside the installed package. Each response must echo the request ID. External executables run with the user's OS permissions.

| Method | Request parameters | Result |
| --- | --- | --- |
| `panel.list` | `{"dir":"","offset":0,"limit":128}`. The root ID is the empty string. For a subdirectory, use its ID from the parent listing. | `{"entries":[{"id":"item-1","name":"Notes.txt","directory":false}],"more":false}`. Return at most the requested limit. A nonfinal page must contain entries. Each ID must be unique within the directory. |
| `panel.read` | `{"id":"item-1","offset":0,"limit":65536}`. Offset and limit count bytes. | `{"data":"SGVsbG8=","eof":true}`. Return base64-encoded bytes. The host advances by the decoded length. Return an empty chunk only at EOF. |

The host accepts up to 10,000 entries per directory and 64 MiB per file. Entry names and IDs must be nonempty and free of terminal controls. The limit per request is two seconds, with a 30-second total limit per operation. A provider may add `panel.write` to its roles to advertise write capability in F11. This version opens external providers for browsing and reading only.

### SFTP workspace and Farma Safe

**F11 → SFTP** is built in. Enter a literal alias from `~/.ssh/config` such as `reports` in this example.

```sshconfig
Host reports
    HostName files.example.org
    User reader
    Port 22
    IdentityFile ~/.ssh/id_ed25519
```

The list reads the top-level file, up to 1 MiB. Use an ASCII letter or digit first, followed by letters, digits, dots, underscores or hyphens. Wildcards, negations and aliases defined only in included files are excluded from discovery. Set `FARMA_SSH_CONFIG` to an absolute path to use another trusted file. Farma passes that file to `/usr/bin/ssh -F`. Treat it as trusted code because OpenSSH configuration can run local commands.

Verify the host key independently and install it in your OpenSSH known hosts before connecting. Farma requests [strict host-key checking](https://man.openbsd.org/ssh_config#StrictHostKeyChecking) even if the profile requests automatic acceptance. Load encrypted keys into your SSH agent first. Farma leaves private keys, the agent, host aliases, usernames and known hosts under OpenSSH’s control.

- **Enter** on a profile starts an SFTP v3 session in the account’s starting folder. **Enter** on a folder opens it. **F3** or **Enter** on a regular file opens a temporary viewer snapshot. **Ctrl+PageUp** moves up. Returning to the profile list closes the connection. **Esc** cancels an operation or leaves the current view. Reopen the profile after a dropped or cancelled connection.
- **F5** downloads marked regular files from this folder, or the cursor file when no marks exist. **Insert** toggles and advances, **Space** toggles in place. Confirm the opposite local folder or use **Shift+Tab** to edit it. **Ctrl+U** clears the field. A temporary panel or archive cannot receive downloads. **Ctrl+R** reloads the listing or returns to profiles after disconnection.
- **Tab** in a remote folder focuses the opposite local panel. Select regular files with **Insert** or **Space**, or leave the cursor on one file. **F5** asks for confirmation before uploading. **Tab** returns to SFTP. Choose the local folder before connecting. Archives, temporary panels, directories and symlinks cannot supply upload files.
- **F4** on a profile sets its password. Choose a strong passphrase for this Safe entry, at least 12 characters. Replacing the password requires the existing passphrase. **F8** forgets the entry after passphrase verification. **Esc** dismisses an unfinished prompt. The passphrase cannot be recovered.
- Password mode supports direct SSH password authentication. Use keys for a proxy or jump host. Interactive challenges are unsupported. During login the [transport](../src/sftp/transport.rs) supplies the password through an [OpenSSH askpass helper](https://man.openbsd.org/ssh#SSH_ASKPASS) and a private one-use Unix socket. Arguments and environment variables carry no passwords.

The same Safe is available from a terminal. Both commands prompt without echo. Replace `sftp` with `ssh`, `ftp` or `ftps` for a separate entry. Only the SFTP browser consumes saved entries today. There is no password display or export command.

```sh
farma --safe set sftp reports
farma --safe remove sftp reports
```

[Safe storage](../src/safe.rs) uses an owner-only `safe.json` beside `state.json`. A digest of the protocol and alias indexes each entry. A fresh salt and [scrypt](https://docs.rs/scrypt/0.11.0/scrypt/struct.Params.html) (N = 131072, r = 8, p = 1) derive a 256-bit key from the passphrase. [XChaCha20-Poly1305](https://docs.rs/chacha20poly1305/0.10.1/chacha20poly1305/) authenticates the scope and encrypts the password and endpoint with a fresh 24-byte nonce. SFTP checks the resolved user, hostname and port before releasing a password. After an endpoint change, verify the host and set its password again. Keep the Safe file private. Encryption protects stored records, while an unlocked process and other programs running as your account require a trusted environment.

The [browser](../src/provider_browser.rs) reserves the built-in ID `org.farma.sftp`. It keeps the connection in the browser instead of giving secrets to a manifest plugin. The [reader](../src/sftp/wire.rs) allows 12 seconds for the handshake, 30 seconds per listing or viewer snapshot, up to 10,000 entries and 64 MiB per snapshot. It skips symlinks, special files and non-UTF-8 names.

The built-in SFTP browser provides F5 directly. External panel protocol 1.0 is unchanged. For downloads, each selected row carries the server’s listing attributes. The worker compares them with both the path (`LSTAT`) and the open file (`FSTAT`) before and after reading. It requires a regular file, size and modification time, checks mode and reported ownership, and verifies the final byte count. Access time may change during a read. SFTP v3 reports modification time in whole seconds. A replacement with identical metadata can escape these checks.

F5 streams 32 KiB chunks with a 30-second deadline renewed on progress. The [copy worker](../src/copy.rs) asks about [conflicts](../README.md#copy-conflicts) before downloading and refuses symlinks, directories and special files as target entries. It stages data beside the target, includes the old contents for append, syncs the file and rechecks the directory and destination before publication. A new name uses no-clobber publication. **Esc** or **Ctrl+C** cancels the batch. An error stops the batch, and completed files remain. A failed or cancelled remote read closes that connection to discard any partial SFTP reply.

### Upload recovery

The [upload worker](../src/sftp/upload.rs) checks local file identity before confirmation and rechecks the path and open handle during transfer. For an existing regular file, **Enter** or **S** skips, **O** overwrites, **R** asks for an unused name in this folder and **Esc** cancels. Use a single UTF-8 file name. Each choice applies to one file. Farma refuses links and special files, rechecks directory types and compares the destination’s size, whole-second modification time, mode and reported ownership before publishing.

Each upload uses exclusive creation of a random `.farma-….part` beside the destination, 32 KiB writes and a final size check. The new file requests mode `0600`. Overwrites replace the file, so previous ownership, permissions, ACLs and hard links are not preserved. Farma relies on standard SFTP v3 rename refusing occupied names. Use a trusted server and directory. Matching metadata can hide a replacement, and v3 has no atomic compare-and-swap.

On overwrite, Farma renames the original to a unique `.farma-….bak`, checks it and publishes the staged file. The target name is briefly absent. Cancellation before publication or a rejected rename triggers a restore attempt. A committed file survives cancellation. **Esc** or **Ctrl+C** allows an outstanding write up to two seconds to finish before disconnecting. A dropped reply can leave the result uncertain.

If Farma reports a recovery path, stop and reconnect. Inspect the destination and the named files using an SFTP client that shows hidden files. The `.bak` holds the previous version and the `.part` may be incomplete. Save a copy of the backup before resolving any competing file. Restore it to the original name only when that name is free. Verify the contents before removing any leftovers. Farma never retries an uncertain rename automatically. [Loopback failure tests](../tests/pty_sftp_upload.py)

[Terminal tests](../tests/pty_sftp.py) use disposable profiles. Run with the binary path for cancellation and Safe checks, add `--cli` for all four credential namespaces, or use `--live` with AsyncSSH installed for an independent loopback server. The live suite pauses the second read to test cancellation and replacement races, verifies both completed and discarded files and compares SHA-256 for a transfer above the viewer limit. Initial key-based listings measured 32 ms on macOS and 110 ms in Linux Docker during development. These single local runs fit the generic provider’s two-second budget. Remote network latency will vary.

### Docker explorer

The built-in `org.farma.docker` worker uses the same panel protocol. F11 discovery starts no Docker processes. Opening Docker lists configured contexts. All subsequent CLI calls specify the selected context and identify containers by full ID. The panel exposes status and a snapshot of the last 200 log lines (up to 1 MiB including stderr). Each listing or read stays fixed while the host requests pages. Reopening a file obtains a new snapshot. Missing Docker, expired containers and daemon errors appear in the status line. The panel was exercised on macOS and Linux with the Docker CLI and a disposable Docker Desktop container. To repeat the live terminal check, use a container whose logs include `farma-docker-live` and run `python3 tests/pty_docker.py target/debug/farma --live CONTEXT CONTAINER`. Esc cancels the provider and its CLI process. [Implementation](../src/docker.rs) · [Tests](../tests/pty_docker.py)

### Kubernetes explorer

`org.farma.kubernetes` ships in every binary. F11 discovery makes no cluster requests. The worker uses `kubectl config get-contexts` to list context names and passes the chosen context and namespace on resource reads. Browsing requires permission to list namespaces and pods and get the selected pod. Viewing logs also requires get access to the pods/log subresource.

Each pod row carries its UID. F3 shows condition types, statuses and reasons. The container list includes regular, init and ephemeral containers. Open a container for a snapshot of current logs or the previous instance’s logs. The worker checks the pod UID and reported container instance before and after fetching logs and discards a changed result. Logs are limited to 200 lines and 1 MiB, and the snapshot stays fixed while paging. Only projected fields and log bytes reach Farma. Esc cancels the worker and CLI together.

Kubernetes panel requests have a 12-second deadline within the 30-second operation budget, allowing for credential helper startup and the two identity checks. Its compound IDs allow up to 4,096 characters for qualified context and resource names. [Implementation](../src/kubernetes.rs) · [Terminal and snapshot tests](../tests/pty_kubernetes.py)

To repeat the live check, use a ready test pod whose selected container has restarted once. Its previous logs must contain `farma-p02-previous` and its current logs must contain `farma-p02-current`. Run `python3 tests/pty_kubernetes.py target/debug/farma --live CONTEXT NAMESPACE POD CONTAINER` with a kubeconfig that can read that workload.

### Batch rename

**F11 → Batch rename** opens the built-in `org.farma.batch-rename` command, enabled by default. Farma takes the active local panel’s marked entries, falling back to the current item. The host keeps the directory open and records each source’s identity without following symlinks. Previewing and cancelling with Esc leave the directory untouched. Archive members, search results and non-UTF-8 names are excluded. [Preview keys](../README.md#batch-rename)

F4 selects Unicode lowercase, uppercase, case-sensitive literal replacement of all matches, or a two-entry swap. F6 scopes a conversion to the full name, stem or final extension. A leading dot alone does not introduce an extension. A swap always exchanges complete names. Empty names, `.`, `..` and paths containing `/` are invalid.

On F2 the file worker tests names using exclusive creation of empty markers in a private directory on the same filesystem. Its lookup rules determine whether names collide. Existing targets must belong to entries that will move. Unchanged entries keep their names. Farma rechecks the folder and source identities, stages the moving entries under their old names, then publishes without overwriting targets.

The operation spans multiple filesystem calls. If cancelled or interrupted by an error, the worker tries to restore the old names. If a new occupant prevents restoration, check the reported `.farma-move-…` directory for retained originals. A crash or power loss can also leave staged entries there. [Host worker](../src/file_ops/batch.rs) · [Preview](../src/batch.rs) · [Terminal checks](../tests/pty_batch.py)

### Recursive comparison

**F11 → Recursive comparison** runs the built-in `org.farma.compare` command. The host passes the two local roots to its comparison worker and keeps Unix paths and file identities in memory. Archive and temporary search panels require switching back to local folders first.

**Enter** compares both complete trees. **F4** opens the depth and scope dialog. **F6** selects the union of marked top-level names from both sides. Each name is compared on both sides even when marked on only one. The worker checks marked identities, requires marks in this mode, and skips unselected roots before reading their metadata. Depth zero compares root entries, one descends a single folder level, and blank is unlimited. These options are scoped to the scan. [Scope tests](../tests/pty_filter_scope.py)

The scan includes hidden entries and ignores display masks. It pairs exact relative names, lists one-sided folders and their children, and reports changes in file type, file bytes or symlink target. Matching directories are traversed. Special files are compared by type and device without reading their contents. Timestamps and permissions alone do not count as differences. Esc cancels the worker. If there are more than 10,000 differences or an input cannot be read, the scan reports an error and discards the partial list.

Use **←** and **→** to reveal the chosen side. **Enter** prefers the active side and falls back to the other side for a one-sided result. Farma checks both roots and the selected pair before and after loading the target panel. If the file has been replaced or a missing counterpart has appeared, rerun the comparison. Closing the list preserves the original selections. Revealing a result follows normal panel navigation, which clears marks when changing folders. [Worker](../src/panels/compare/recursive.rs) · [Temporary list](../src/temp_panel.rs) · [Terminal checks](../tests/pty_recursive.py)

### Process inspector

The built-in `org.farma.processes` worker samples visible processes when the panel opens or the user presses F5. It uses macOS libproc or Linux procfs and needs no external command. Rows show a PID and the kernel’s process name, which can be truncated. The worker excludes itself, skips zombies and omits processes the OS prevents it from sampling. The list stays fixed while paging. Type to filter by name or PID. Refresh retains the selected process if its identity still matches.

F3 collects fresh details. The row ID combines the PID with the macOS creation timestamp in microseconds or Linux start ticks since boot. The worker verifies this identity before and after looking up the executable and owner. An exited process or a different start time produces an expired-entry message. The viewer shows the executable path where accessible, falling back to the kernel name. Owner uses the effective UID with the account name when available.

Elapsed time uses hours, minutes and seconds. CPU time adds user and kernel time across threads, with milliseconds. Resident memory is shown in KiB. The worker excludes arguments and environment variables from the report. [macOS collector](../src/processes/macos.rs) · [Linux collector](../src/processes/linux.rs) · [Provider](../src/processes.rs) · [Live terminal tests](../tests/pty_processes.py)

### AI agent runs

F11 → AI agent runs opens the active local directory as a read-only inbox. The built-in provider `org.farma.agent-runs` looks for `run.json` inside each immediate subdirectory. It reads only local files. A typical version 1 export looks like this.

```json
{
  "version": 1,
  "title": "Fix the greeting",
  "task": "task.md",
  "transcript": "transcript.md",
  "changed_files": "files.txt",
  "diff": "change.diff"
}
```

Use UTF-8 JSON up to 64 KiB with a nonblank title of at most 160 characters. Each of the four file fields is optional. Omit fields for unfinished work. A partial manifest can expose just the task. An unreadable or malformed manifest leaves other runs accessible. If a referenced patch is missing, F3 reports the error and you can still open the transcript.

Paths use slash-separated names relative to that run. Nested folders are allowed. Absolute paths, empty components, `.`, `..`, symlinks, multiply linked files and special files are rejected. Keep each artifact within 64 MiB. The worker snapshots each read, so paging through a transcript remains consistent. Reopen it to refresh. Run IDs include the folder name, device and inode and allow up to 512 characters. A folder replaced by a different inode requires reopening the list.

Open `docs/agent-runs` to try the bundled sample. [Sample manifest](agent-runs/example/run.json) · [Implementation](../src/agent_runs.rs) · [Terminal and confinement tests](../tests/pty_agent_runs.py)

### Search results provider

The release includes `org.farma.search-results`. From the Alt+F7 results, **Panel** exports a snapshot. The host sends the provider pages of `panel.list` requests with an additional `sources` array containing the search results' opaque IDs, display labels and directory flags. The provider returns all IDs on each page exactly once, in display order. Farma retains the original Unix paths and archive versions for subsequent reads, copies and navigation. In a source build without an installed search provider, the host keeps the same search order.

The bundled shell launcher uses `FARMA_PANEL_HOST` to run the Rust implementation in the installed Farma executable. It requires only `/bin/sh`. To install it separately, copy the `search-results` example directory under your user plugin root, preserve execute permission on `panel.sh` and press **F5** in F11. [Provider package](../examples/plugins/search-results/) · [Rust protocol](../src/panel_provider.rs) · [Provider browser](../src/provider_browser.rs)

### Saved working sets

The built-in **F11 → Working sets** command (`org.farma.working-sets`) reopens a saved temporary panel on the active side. In the temporary panel, **F2** or **Alt+Shift+F2** saves its current contents. The latter binding is configurable as `save_working_set` in `[panels]`. The F2 alternative follows the panel user-menu binding. [Keyboard walkthrough](../README.md#saved-working-sets)

Farma writes `working-sets.json` beside `state.json` with owner-only permissions. It contains names, Unix path bytes, source identities, directory flags, cursor and marks in display order. It contains no file contents. These paths are readable to the profile owner. A set can hold up to 10,000 results. The combined file is limited to 32 MiB. The host restores it without running the original search or provider.

Opening a set checks local device and inode, file type and creation time where available. Archive members retain their relative paths and the container’s identity, size and timestamps. A missing or changed result stays visible with a flag. Unmark unavailable entries to copy the remaining marks. If you edit a file with F4, save the working set again after saving the file so the stored identity follows the editor’s atomic replacement.

Saving under an existing name and forgetting a set both require confirmation. **Cancel** is selected first. A profile lock and an atomic write protect concurrent saves. If another session changes a set after you open the list or a confirmation, reopen the list before retrying. Forgetting a set removes only its saved record. [Implementation](../src/temp_panel/working_sets.rs) · [Restart and concurrency tests](../tests/pty_working_sets.py)

The following sections describe a proposed extension to the shipped editor and preview protocols.

## Proposed unified wire contract

Discover manifests in the installed bundle and the user’s configured plugin directory. Ignore executables or manifests that happen to be in the browsed directory. Read manifests without starting processes. Match declared roles, language IDs, media types and a bounded content prefix. Prefer a user override, then a matching installed provider in configured order. Record the selected provider in diagnostics. Validate executable paths relative to their installation.

A Rust colorizer could declare its entry point and activation rule in this manifest.

```toml
id = "org.example.rust-colors"
executable = "bin/rust-colors"
protocol_major = 1
protocol_minor = 0
roles = ["editor.highlight"]
languages = ["rust"]
```

Use UTF-8 JSON over a four-byte unsigned big-endian length prefix on stdin/stdout. Reserve stderr for bounded diagnostics. Start with a 1 MiB maximum frame, validated before allocation, and 64 KiB raw chunks encoded as base64 for byte reads. This is a prototype contract. Publish it as v1 after independently packaged editor, archive and preview plugins pass the conformance tests.

1. **Connect.** The host sends `hello` with supported major/minor versions, roles, limits and session ID. The plugin returns one common version and its supported subset. Major versions must agree. Add optional fields within a major, ignore unknown optional fields and enable methods only after negotiation. Show incompatible providers as unavailable.
2. **Request.** Use a unique session-local string ID, method and params. Prefix host IDs with `h` and plugin IDs with `p` so either side may initiate a call. Replies carry the same ID and exactly one result or structured error. Stream long results through paged host requests with bounded cursors/chunks. Cap outstanding requests and total in-flight bytes. Drain both directions while a call is pending.
3. **Cancel.** Send `cancel` with the request ID when a view closes or a deadline expires. Drop any late result with a stale generation or revision. On a missed shutdown deadline terminate and reap the plugin process group, invalidate its handles and clear its UI contributions. Preserve unsaved text and committed job results. Restart at the next explicit invocation after a repeated failure.
4. **Release.** Handles belong to one plugin session and have explicit close or abort operations. Close them on view teardown, crash or EOF. Preview scratch belongs to the host and is removed after child exit. Persist edits and finished file-operation results only after their own commit rules.

These two decoded frames show a completion request and response. The buffer contains the word `pri` and the cursor is just after it. The response proposes a replacement over the half-open byte range. The host applies it in one undo step only if the user accepts while the document revision and cursor request still match.

```json
{"id":"h12","method":"editor.complete","params":{"document":"d4","revision":8,"cursor_byte":3}}
```

```json
{"id":"h12","result":{"document":"d4","revision":8,"items":[{"label":"print","start_byte":0,"end_byte":3,"insert":"print"}]}}
```

Common errors carry a code, message and retryability, for example `unsupported`, `unavailable`, `stale`, `denied`, `limit`, `cancelled` or `io`. Unexpected EOF fails pending calls. A post-commit disconnect requires reconciliation before retrying a mutation.

## Extension roles

These roles belong to the proposed unified contract. Current external panels use `panel.list` and `panel.read`. The [offline inbox](#ai-agent-runs) and [single editor action](#editor-actions) are available now. Interactive sessions and selective patch application remain [P11 and P12](PLAN.md#plugin-roadmap).

| Role | Host/plugin exchange | First acceptance test |
| --- | --- | --- |
| Syntax colorizer | Host sends `editor.open` with a versioned read handle, ordered `editor.change` deltas and `editor.close`. Plugin requests text chunks, incrementally updates its Tree-sitter tree and returns themed capture names and byte ranges for a requested viewport and revision. On a revision gap, resync from a fresh snapshot. The host validates all ranges and owns theme, selection and cursor layering. [Tree-sitter](https://tree-sitter.github.io/tree-sitter/) | Edit a multiline Rust comment above the viewport. Colors below it update. A delayed result for the old revision cannot repaint the new text. |
| Autocomplete | Provide buffer-word completion first. An optional LSP adapter manages a configured language server per workspace/language and forwards document changes, completion requests and cancellation. Translate negotiated LSP positions, including the UTF-16 default, to revision-specific UTF-8 byte offsets. Start with plain insert/replace text. Advertise snippet or additional-edit support only once application and rollback work. [Language Server Protocol](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/) | Complete a Rust identifier after an emoji with a configured rust-analyzer. One undo reverses the accepted edit. Typing again or moving the cursor dismisses stale suggestions. With no server, buffer words still work. |
| Virtual file provider | `provider.open` returns a root handle and per-location capabilities. `list(dir, cursor, limit)` returns entry IDs, labels, types and the next cursor. `open_read(entry)` returns a byte handle with seek or sequential capability. Read and release it through the host broker. Add `begin_write / write_chunk / commit / abort`, mkdir, rename and delete only for writable locations. | List an archive, move the cursor, open a member in F3, copy it to the passive panel, and leave the archive with the previous panel state restored. |
| Preview | `preview.render` receives a read handle, content type hint, generation, cell/pixel bounds and optional page or timestamp. It returns bounded text, metadata or an RGBA thumbnail via chunks. The host checks dimensions, byte counts and generation, escapes text controls and emits any terminal graphics sequences itself. | Select a video, immediately select a PDF, then resize. The PDF occupies the new bounds. Late video frames, images and temporary files disappear. |
| Command | Register a named action for a context and return a result or request a host command on selected handles. The host owns prompts and file mutations. | An F11 action can inspect the selection. A failed action restores focus to the invoking panel. |

Plugin handles are opaque. A previewer reading an archive member receives a read handle from the host. The host routes reads to the archive plugin, bounds the expanded data, and spools to a private file only when a seek-dependent decoder needs it. Stdio ports, file descriptors, pointers, raw terminal escapes and platform-specific path encodings are outside the public data model. Carry original name bytes separately when a provider needs a lossless leaf name.

## Archive semantics

Farma reads ZIP, TAR and TAR.GZ using Rust libraries, so the executable needs no external archiver. The host launches its built-in archive helper on demand. The helper exchanges length-prefixed JSON over stdio and checks the protocol major version. This private index-and-extract protocol will inform the public provider interface. It synthesizes missing parent directories, rejects ambiguous duplicate files, and checks that the archive still matches the indexed file before staging. TAR.GZ scans sequentially for a selected member. For 7z and RAR, the worker loads the system libarchive 3 reader on demand and passes validated member streams to the same staging code. For TAR.XZ and TAR.BZ2, it streams the decompressor output to the existing bounded TAR reader. [libarchive](https://www.libarchive.org/)

The helper writes validated relative member paths into a private scratch directory. It lists and extracts regular files and directories, and omits links and special entries. Encrypted archives and multi-volume RARs produce explicit errors. F5 passes staged entries to the host’s copy worker for its normal destination and collision checks. The host stops the helper on cancellation or after a 60-second deadline. The worker caps each index at 20,000 entries and each staging request at 512 MiB of expanded content. F3 uses a 64 MiB limit for a single archive member. The cumulative scan limit is 768 MiB. For 7z and RAR the reader checks declared regular-member sizes against that budget. Some installed libarchive versions omit the RAR5 encrypted-entry flag, so the worker also checks RAR5 headers before listing. [System reader](../src/archive/native.rs) · [RAR5 header layout](https://www.rarlab.com/technote.htm)

ZIP creation, addition, replacement and deletion run as host file jobs. The writer closes and reopens a staged sibling ZIP, validates its index and changed members, then rechecks any mounted archive version before atomic publication. It preserves untouched compressed records and metadata or refuses the operation. Creation requires a fresh destination name. Updates merge directories, replace matching files after confirmation, and refuse file/directory type conflicts. Existing TAR and TAR.GZ archives support browsing and extraction.

### Archive creation

Shift+F1 collects the marked local files and folders, or the current entry. Each writer uses the same member-name validation, depth, entry-count and expanded-size limits. The TGZ writer streams file data through TAR and gzip. The RAR writer snapshots the selection into a private directory in the destination filesystem, so it needs scratch space for both the uncompressed selection and the output. The snapshot preserves file and directory modification times and group/other permission bits. Its owner retains read access to files and full access to directories for packing and cleanup. It invokes `rar a` on that directory and runs `rar t` before publication. Cancelling kills and reaps an active helper. A competing destination wins the final no-overwrite operation. [Writers](../src/zip_write/pack.rs) · [Terminal regression](../tests/pty_pack.py)

We evaluated the Rust `rars` 0.13.2 builder as an embedded writer. The published crate is Apache-2.0 and declares Rust 1.89, while Farma supports Rust 1.88. Using the separately installed RARLAB writer keeps the existing compiler requirement and avoids shipping an additional codec or vendor executable. ZIP and TGZ use dependencies already in the locked build. [Published crate manifest](https://docs.rs/crate/rars/0.13.2/source/Cargo.toml) · [RAR builder API](https://docs.rs/rars/0.13.2/rars/builder/struct.Builder.html) · [RARLAB downloads](https://www.rarlab.com/download.htm)

## Preview coverage

Ctrl+Q previews the selected entry in the other panel. Farma debounces cursor changes, cancels superseded work and retains one decoded result. Local terminals with Kitty graphics support display pixel images. Other terminals and SSH sessions use RGB half-blocks. `NO_COLOR` or a dumb terminal uses grayscale characters. [Quick View controls](../README.md#preview-files-and-update-zip-archives)

| Content | Quick View in v0.45.0 | Limits and fallback |
| --- | --- | --- |
| Text, source, binary | The [built-in preview](../src/preview.rs) reads up to 32 KiB, including UTF-16 and legacy text. | Binary data can show metadata. Open F3 for text/hex switching, wrap, search and byte navigation. |
| PNG, JPEG, GIF, WebP | The built-in decoder bounds dimensions and decoded bytes. Still previews retain up to 1280 pixels on the longest edge for fit and centered zoom. | Animated GIF and WebP show their first frame by default. [Optional TGK](#tgk-media) plays animations, including APNG, and adds AVIF, JPEG XL and simple SVG previews. |
| HEIC and camera RAW | Optional [camera tools](install.md#optional-camera-previews) generate the preview. | [Format and size limits](#gallery-media) apply to both Quick View and the gallery. |
| PDF | Optional Poppler tools for a selected page’s text and a scaled raster. Page navigation starts at page 1. [Poppler](https://poppler.freedesktop.org/) | Text and raster requests report errors separately. Check helper availability with [`farma --doctor`](install.md#optional-pdf-and-video-previews). |
| DOCX, ODT | Read bounded paragraph text from the document XML inside the ZIP container. Use an XML reader with external resolution disabled. Preserve paragraph breaks and ignore embedded active content. | Text preview on both platforms. Layout fidelity, legacy binary DOC, spreadsheets and slide rendering require separate adapters. |
| Video | ffprobe reads stream metadata. FFmpeg decodes frames at the beginning, midpoint, end or a stepped timestamp using a seekable file descriptor. | With [TGK](#tgk-media), Alt+6 plays a silent preview. Ctrl+P opens local videos through the system player or `FARMA_PLAYER`. Extract archive videos before starting an external player. |

Local preview inputs are capped at 192 MiB for JPEG, PNG and camera files, 48 MiB for GIF and WebP, 24 MiB for DOCX/ODT, and 160 MiB for PDF. Local videos use the original open file without whole-file staging. Archive previews use the archive reader’s 64 MiB staging limit. Media helpers run in private scratch directories with bounded output and an eight-second request deadline. Linux enforces a virtual-memory limit, while macOS samples helper resident memory. Cancellation terminates and reaps the running helper. Video probing and decoding are restricted to supported local containers.

### TGK media

The [optional media worker](../src/preview/tgk.rs) calls [`tg serve` protocol 1.3](https://github.com/terminal-graphics/tgk/blob/v0.2.0/crates/tg/src/serve.rs). This is a built-in helper integration separate from the external panel protocol. It applies to regular local files only. Archive members retain the original preview and extraction workflow.

- Farma displays the built-in poster while the focused preview loads. The worker verifies the open file against the cached device, inode, size and timestamps. Changing focus, closing the view or covering it with a dialog drops the live stream. Other tiles retain their stills.
- TGK receives private copies of image inputs up to 16 MiB. The regular JPEG, PNG, GIF and WebP paths above retain their own limits. Large stills and JPEGs with detected EXIF stay on the photo path. AVIF and JPEG XL use TGK for the initial image. SVG accepts up to 1 MiB of basic shapes and text. Farma rebuilds the allowed elements and attributes before rendering. Scripts, styles and external references are unsupported.
- [Video playback](../src/preview/tgk/video_stream.rs) uses one FFmpeg stream from the verified descriptor. It requests 10 frames per second, up to 480 pixels on the longest edge or 160 for a grid tile. A single private PNG is reused for successive frames. Playback ends at EOF or on stop and returns to the selected poster.
- The [JSON-lines reader](../src/preview/tgk/server.rs) requests bounded inline PNGs, validates the decoded size and strips cell padding. Each frame has an eight-second deadline. Farma keeps at most one queued frame and draws through its [existing terminal renderer](../src/quick_view/images.rs). TGK does not read terminal input or place images directly. [Setup](install.md#optional-tgk-previews) · [Tests](../tests/pty_tgk.py)

In the **v0.45.1 source build**, Farma sets `TGK_SCALE=1` only on the helper process. SVG layout and PNG dimensions then use the same units when Farma removes cell padding. Each native image slot alternates between two IDs. The renderer uploads the next image in the background and uses a synchronized terminal update to place it and delete the old image, in that order. [Frame swaps](../src/quick_view/images.rs) · [Regression tests](../tests/pty_tgk.py)

### Gallery media

The [gallery](../src/panels/gallery.rs) uses two decoding slots per panel. A cancelled worker occupies its slot until it stops. The cache holds the visible grid and up to two enlarged frames. The gallery opens regular local files, rejects symlinks and checks the listed inode. The camera and video helpers require a matching extension and container signature. Each reads the already open file. Private scratch directories and the eight-second request deadline apply here too.

| Format | How Farma produces the preview | Limits |
| --- | --- | --- |
| JPEG and PNG | The [large-photo path](../src/preview/photos.rs) scales JPEG during decoding and samples PNG one row at a time. It applies EXIF orientation after resizing. | Up to 192 MiB, 80 MP and 24,000 pixels per side. Large progressive JPEGs are limited to 24 MP. Large CMYK and lossless JPEGs and large interlaced PNGs are unsupported. |
| GIF and WebP | The first frame uses the regular still decoder. | 48 MiB, 16 MP and 12,000 pixels per side. |
| HEIC, HEIF, HIF | `heif-thumbnailer` may use an embedded thumbnail for the grid. Enlarged views request the primary image. | 192 MiB input. Codec availability depends on libheif. |
| Camera RAW | `dcraw_emu` develops a half-size RGB preview with camera white balance. Farma checks the PPM header and exact byte count. | 192 MiB input and up to 20 MP after development. Candidates include DNG, NEF, NRW, CR2, CR3, ARW, SR2, RAF, RW2, ORF, PEF and RAW. Actual camera support depends on LibRaw. |
| MP4, M4V, MOV, WebM and MKV | [FFmpeg](../src/preview/video.rs) decodes the first frame without a separate probe. Quick View retains its own seeking controls. | The frame is limited to 16 MP. The enlarged poster fits within 960 pixels. |

Grid tiles retain up to 160 pixels on the longest edge. Enlarged stills retain up to 1280. Zoom crops the retained preview around the center. Quick View shares the still decoders and keeps its archive staging limit. [Install helpers](install.md#optional-camera-previews) · [Media fixtures](../tests/pty_gallery_media.py)

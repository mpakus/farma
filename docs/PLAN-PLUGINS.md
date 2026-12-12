# Farma plugin roadmap

**P01 shipped in v0.27.0.** The built-in Docker explorer lets users open F11, pick a Docker context and container, and read recent logs in F3. This exercises Farma’s shipping panel interface on both operating systems. P02 shipped in v0.28.0 with the same navigation for Kubernetes pod conditions and container logs. P03 shipped in v0.29.0 with an offline inbox for exported AI agent runs. P04 shipped in v0.30.0 with a local process inspector. P05 shipped in v0.31.0 with recursive comparison and a temporary list of differences. P06 shipped in v0.32.0 with batch rename and a live preview. Add interactive requests and reviewed edits once the host can carry a session and show the user exactly what an agent will receive or change.

This plan compares Farma **v0.26.0** with Far Group revision **70bbc268**. The inventory uses the upstream nightly build, plugin help and C++ sources. The local `Far-Manager/` checkout is a 52-file sample mixing several projects, including a far2l Hexitor adaptation. The inventory covers the official source tree and its nightly additions. The wider third-party plugin catalog is outside its scope. The P-numbers below are stable proposal IDs, independent of the core roadmap’s items 1–30. [Farma source][farma] · [Source provenance](source-map.md) · [Far nightly build][nightly] · [Core roadmap](PLAN.md)

## What a plugin can do today

| Farma entry point | Shipped behavior and design consequence |
| --- | --- |
| F11 → provider → Enter → F3 | A discovered executable lists directories and serves file bytes using opaque IDs. A fresh process handles each list or read operation. IDs must survive a restart. The host pages up to 128 rows at a time, caps each directory at 10,000 rows and each file at 64 MiB, and reads in 64 KiB chunks. Requests have a two-second deadline and operations a 30-second total deadline. Use finite snapshots for logs. `panel.write` is an advertised capability only. [Protocol](plugins.md#panel-protocol-10) · [Host implementation](../src/panel_provider.rs) |
| Alt+F7 results → F6 | A bundled provider orders a snapshot of search hits. Farma retains the source paths and archive identities, so F3, F4 and F5 can act on the originals. Those operations are specific to this integration. The general provider browser supports navigation and reading. [Temporary panel](../src/temp_panel.rs) · [Generic browser](../src/provider_browser.rs) · [Terminal test](../tests/pty_temp_panel.py) |
| Ctrl+Q, F3 and F4 | A discovered previewer receives a bounded file prefix and returns text. The bundled example handles CSV/TSV. F3/F4 share built-in syntax coloring. F4 also accepts an explicitly configured highlighter and Rust LSP completion. These interfaces do not deliver arbitrary editor commands or changes to a buffer. [Preview and editor contracts](plugins.md) · [Packaged examples](../examples/plugins/) |
| F2 user menu and associations | Users can already run configured commands over selected local files. A plugin that needs the current unsaved selection, a previewable edit or a new host action needs an API for that workflow. External executables run with the user’s OS permissions. [Command substitutions](../src/command_template.rs) · [Registry](../src/plugins.rs) |

Far exposes separate entry points for plugin metadata, panel listings, file transfers and editor input. For example, Find Files passes a list to a plugin, and TmpPanel stores the group for subsequent panel operations. This is a useful distinction for Farma: browsing a resource, changing it and acting on an editor selection are three different capabilities. [Far SDK][sdk] · [Find results handler][find] · [TmpPanel implementation][tmpcpp]

## Far Manager plugin inventory

The first 16 entries are the plugins named by the pinned nightly’s main plugin build. The remaining rows identify separately packaged or source-only projects. Each source link points to the revision used for this comparison. [Main plugin build][build] · [Older plugin packaging][old] · [Upstream plugin tree][tree]

| Far plugin | What the Far user does | Farma v0.26.0 and proposed direction |
| --- | --- | --- |
| [Align][align] | Reflow or justify a selected editor block to a margin. | F4 has block selection. Add paragraph reflow as one undoable editor action (P07). |
| [ArcLite][arclite] | Browse archives, extract files and configure archive creation or updates. | Farma already browses several formats, creates archives and updates ZIP. Extend the existing archive worker when a particular format or operation is needed. [Formats and limits](plugins.md#archive-semantics) |
| [AutoWrap][autowrap] | Insert line breaks while typing past a margin, with per-file masks. | F3’s display wrapping leaves file bytes intact. An F4 hard-wrap option belongs with editor actions and should be explicitly enabled per mask (P07). |
| [Brackets][brackets] | Jump to a matching delimiter or select the enclosed text. | A good first navigation command for the F4 editor interface (P07). Syntax coloring already exists. |
| [Compare][compare] | Compare panels with options such as recursion and maximum depth. | Ctrl+Alt+D compares one level by metadata or contents. F11 compares full local trees by contents (P05). [Current comparison](../src/panels/compare.rs) |
| [DrawLine][drawline] | Draw intersecting single or double box lines inside the editor. | A niche candidate for an editor-action example after P07. Prioritize reflow and bracket selection. |
| [EditCase][editcase] | Change case on the current word or selected text. | A small F4 transform for P07. Exercise Unicode expansion and one-step undo. |
| [EMenu][emenu] | Invoke Explorer’s context menu for marked files or folders. | Enter already opens a local file externally and associations supply per-mask commands. Consider native macOS/Linux “Open with” choices if users need more than those hooks. |
| [FarCmds][farcmds] | Use prefixes for operations such as opening a viewer, editing, navigating or creating links. | Farma has a shell prompt, associations and F2 substitutions. A registry of named host actions would support prefixes and later automation (P08). |
| [FileCase][filecase] | Change filename and extension case independently for marked entries. | F11 → Batch rename (P06) previews case changes, literal replacements and two-name swaps. [Rules and limits](plugins.md#batch-rename) |
| [HlfViewer][hlfviewer] | Preview Far help files and topics while editing them. | F1 already shows Farma help. Defer an HLF-specific renderer until importing Far help becomes a goal. |
| [LuaMacro][luamacro] | Bind and run context-sensitive macros through Lua. | Configurable keys and F2 commands cover simpler cases. Start with named actions and focused playback tests (P08). Existing Lua macros would need a compatibility layer. |
| [Network][network] | Browse a Windows network and map or unmap shares. | Alt+F1/F2 already lists mounted volumes. For unmounted resources, start with an SSH/SFTP provider (P09). Windows drive-letter mapping has no direct Unix equivalent. |
| [ProcList][proclist] | Browse running processes, inspect them in F3 and terminate selected processes. | P04 provides a read-only F11 process list and F3 details. A signal action needs a fresh identity check and a host confirmation. |
| [SameFolder][samefolder] | Point the opposite panel at the current panel’s directory. | A small core navigation action could reuse the folder loader and retain focus. A separate provider would add little value. |
| [TmpPanel][tmppanel] | Collect files from several directories and work on them as one group, including file lists. | Search-to-panel shipped in v0.26.0. Named, saved working sets and reopening a list after restart are the next useful slice (P10). |
| [FarColorer][colorer] | Use separately distributed highlighting schemes in the editor. The nightly fetches the plugin and schemes. | Farma’s built-in offline coloring and configurable editor highlighter cover the main use case. Track concrete grammar gaps before porting scheme compatibility. [Farma highlighting](../src/editor_plugins/syntax.rs) |
| [NetBox][netbox] | Browse remote files over SFTP, SCP, FTP, WebDAV or S3 through a separately distributed network client. The nightly fetches its release. | Stronger precedent for a modern remote-files panel than Windows share mapping. Scope the first milestone to SFTP listing and reads (P09). [NetBox project][netbox-project] |
| [FTP][ftp] | Treat an FTP server as a file panel, including transfers and directory operations. | The older packaging script builds it separately. Follow up on FTP if protocol compatibility is required after the SFTP workflow. |
| [MultiArc][multiarc] | Browse archives through format definitions and external archivers. | Separately packaged by the older script. Farma already confines archive reads and staged extraction. Evaluate a new adapter per missing format. |
| [MacroView][macroview] | Browse, edit, export and organize Far macros. | Its build invocation is commented out in the older packaging script. Revisit a macro browser once Farma has saved macros. |
| [NewArc][newarc] and [NewArc.Ex][newarcex] | Explore alternative archive-module APIs and format backends. | Source projects outside the main nightly plugin list. Useful references if Farma later exposes a public archive-provider API. |
| [HelloWorld][hello] | Build a minimal Far plugin as a developer example. | Farma already ships two working packages. Add a minimal independent panel fixture to the plugin guide so authors can test against the real host. |

## Proposed delivery order

The order favors useful daily workflows that fit the shipping API, followed by the host changes needed for richer operations. Each row describes a first release and a test for deciding whether it is done. P01–P06 have shipped. P07–P12 are proposed.

| ID | Plugin or host change | First useful interaction | Dependency and acceptance check |
| --- | --- | --- | --- |
| **P01** | **Docker explorer · shipped v0.27.0** | F11 → Docker → context → container → F3 on a status summary or recent logs. Show image, state, ports and a bounded log tail. | Use the installed Docker CLI and pass the selected context explicitly on every call. Identify containers by immutable ID. [Terminal and snapshot tests](../tests/pty_docker.py) cover two contexts with the same container name, a stopped daemon and cancellation. Read a captured log across two chunks while new lines arrive. [Docker contexts][docker] · [Container logs][dockerlogs] |
| **P02** | **Kubernetes explorer · shipped v0.28.0** | Browse context → namespace → pod → container. F3 shows pod conditions and recent current or previous container logs. | Use the configured `kubectl`, explicit context and namespace, and existing RBAC. Bind rows to pod UID and container name. Test two namespaces with the same pod name, a restarted container, a replaced pod and denied log access. The current kubeconfig context stays unchanged. [Terminal and identity tests](../tests/pty_kubernetes.py) · [Cluster contexts][kube] · [Log options][kubelogs] |
| **P03** | **AI agent run inbox · shipped v0.29.0** | F11 → AI agent runs opens exports in the active local folder. F3 reads tasks, transcripts, changed files and proposed diffs offline. | Each run has a [local manifest](plugins.md#ai-agent-runs). Duplicate titles retain distinct folder identities. Incomplete runs and missing files leave other artifacts accessible. Path checks confine reads to the run. [Sample](agent-runs/example/run.json) · [Provider](../src/agent_runs.rs) · [Tests](../tests/pty_agent_runs.py) |
| **P04** | **Process inspector · shipped v0.30.0** | F11 → Processes lists local processes. Filter by name or PID, press F3 to inspect ownership, elapsed time and resource use, or F5 to refresh. | [Native collectors](plugins.md#process-inspector) check PID and start time around each read. [Tests](../tests/pty_processes.py) exercise a live exit and simulated PID reuse. Container processes remain a future Docker view. Inspired by [ProcList][proclist]. |
| **P05** | **Recursive comparison panel · shipped v0.31.0** | F11 → Recursive comparison lists left-only, right-only and changed relative paths. Reveal either side with ← or →. | The [worker](../src/panels/compare/recursive.rs) pins both root identities and compares file bytes and symlink targets. [Terminal tests](../tests/pty_recursive.py) cover nested paths, repeated names, loops, stale entries and cancellation. |
| **P06** | **Batch rename · shipped v0.32.0** | F11 → Batch rename previews the marked entries or cursor item. F4 chooses a rule, F6 changes its scope and F2 applies it. | The [worker](../src/file_ops/batch.rs) checks collisions on the active volume and stages swaps and case-only renames. [Terminal tests](../tests/pty_batch.py) cover cancellation, an occupied target, duplicate outputs and a replaced source. Inspired by [FileCase][filecase]. |
| **P07** | **Editor actions** | Offer bracket match/select, change case and paragraph reflow in F4. An extension returns a proposed selection or replacement against a document revision. | Add an editor action and revision-checked text edits. Check multibyte text, stale revisions and a single undo restoring the original block. Keep this reusable for P12. |
| **P08** | **Named commands and macros** | Record and replay a short sequence of existing panel actions, then bind it in F2 or the keymap. | Expose stable action IDs and expected focus. Replay a three-step workflow with renamed key bindings. If a dialog or an archive changes the available action, stop at that step. |
| **P09** | **SFTP workspace** | Choose an SSH profile, list a remote directory and view a remote file. | Reuse system SSH configuration and known-host verification. Measure connection setup against the current two-second request budget. If connection reuse is needed, add cancellable provider sessions. Test a changed host key and a dropped connection. Add transfers separately once the host supports staged writes. |
| **P10** | **Saved working sets** | Save a temporary panel to a named collection and reopen it tomorrow with its marks. | Persist lossless paths and member identities. Test a non-UTF-8 Unix name, a moved local file and a changed archive. Show missing items individually while keeping the rest usable. |
| **P11** | **Interactive AI agent** | In the panel or editor, ask a configured local agent to explain marked files or a selected block. Show the proposed input, accept streamed progress and cancel a run. Store an opted-in transcript for P03. | Add contextual commands, explicit input selection and cancellable long-lived sessions. An ACP adapter is one option. A fixture agent must receive only the approved text through the host, handle cancellation and leave the editor unchanged. Keep filesystem and terminal tool grants explicit. [Agent Client Protocol][acp] |
| **P12** | **Review and apply an agent patch** | Open a proposed diff from P03 or P11, inspect individual hunks and apply selected edits to an open buffer. | Reuse P07 revision checks and undo. Begin with a single open document. Test a rejected hunk, a buffer changed after generation and an accepted Unicode edit that undoes cleanly. Multi-file publication needs its own transaction design. |

### Delivery notes

- **Test Docker and Kubernetes resource identity separately.** Have a fixture CLI record its arguments and return two pages of resources, delayed replies and failures. Freeze resource membership for each listing and log bytes for each read so offsets stay meaningful. Exercise actual Docker on macOS and Linux and a disposable Kubernetes cluster before calling the corresponding provider supported. Project only the status fields the UI uses. Container environment values, kubeconfig credentials and Kubernetes Secrets stay outside the proposed views.
- **Keep daily file browsing independent of optional tools.** Discover manifests on demand. Start Docker or kubectl only when its provider is invoked. The inbox reads exports without launching an agent. Offer a usable diagnostic when a helper is missing. If realistic cold starts exceed the current deadline, measure them and extend the protocol explicitly. Snapshot viewing can ship ahead of live log streaming.
- **Treat generated changes like editor input.** A trusted local executable has the account’s permissions even when its manifest advertises reads only. Host-side input selection governs what Farma sends. Strong filesystem or network isolation would require a separately restricted process. Keep transcripts and logs as data and route proposed changes through the review UI.
- **Test the terminal entry point.** Extend the existing independent-provider PTY on macOS and Linux. Include repeated names, Esc during an operation and restoration of the original panel. New UI text ships in English, Russian, Ukrainian, Japanese, Spanish, German, Italian and Swedish, including narrow-terminal checks. [Provider PTY](../tests/pty_temp_panel.py) · [Project instructions](../AGENTS.md)

[nightly]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/misc/nightly/build.sh
[build]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/misc/nightly/plugins.sh
[old]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/misc/nightly/old_plugins.sh
[sdk]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/plugin.hpp#L3299
[find]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/findfile.cpp#L2854
[tmpcpp]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/tmppanel/TmpClass.cpp#L264
[align]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/align/AlignEng.lng
[arclite]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/arclite/arclite_eng.hlf
[autowrap]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/autowrap/AutoWrap.cpp
[brackets]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/brackets/BrackEng.hlf
[compare]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/compare/CmpEng.hlf
[drawline]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/drawline/DrawEng.hlf
[editcase]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/editcase/ECaseEng.hlf
[emenu]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/emenu/EMenuEng.hlf
[farcmds]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/farcmds/FARCmdsEng.hlf
[filecase]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/filecase/CaseEng.hlf
[hlfviewer]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/hlfviewer/HlfViewerEng.hlf
[luamacro]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/luamacro/keymacro.lua
[network]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/network/NetEng.hlf
[proclist]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/proclist/ProcEng.hlf
[samefolder]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/samefolder/SameFolderEng.hlf
[tmppanel]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/tmppanel/TmpEng.hlf
[colorer]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/misc/nightly/colorer.sh
[netbox]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/misc/nightly/netbox.sh
[ftp]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/ftp/FtpEng.hlf
[multiarc]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/multiarc/arceng.hlf
[macroview]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/macroview/MacroEng.hlf
[hello]: https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/helloworld/HelloWorld_eng.hlf
[tree]: https://github.com/FarGroup/FarManager/tree/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins
[newarc]: https://github.com/FarGroup/FarManager/tree/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/newarc
[newarcex]: https://github.com/FarGroup/FarManager/tree/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/plugins/newarc.ex
[farma]: https://github.com/mpakus/farma/tree/v0.26.0
[netbox-project]: https://github.com/michaellukashov/Far-NetBox
[docker]: https://docs.docker.com/reference/cli/docker/context/
[dockerlogs]: https://docs.docker.com/reference/cli/docker/container/logs/
[kube]: https://kubernetes.io/docs/concepts/configuration/organize-cluster-access-kubeconfig/
[kubelogs]: https://kubernetes.io/docs/reference/kubectl/generated/kubectl_logs/
[acp]: https://agentclientprotocol.com/protocol/v1/overview

# Classic Far interface

The reference screen is an 80-column by 25-row console. Farma uses the supplied screenshot for the cell layout and RGB values, Far Group’s C++ source and English help for the controls, and Unix file metadata for the panel contents. The linked upstream files are pinned to the revision in the [source inventory](source-map.md).

| Surface | Behavior in Farma | Far reference |
| --- | --- | --- |
| Menu bar | Left, Files, Commands, Options and Right occupy the top row with a local clock at the right. F9 or Alt plus the menu’s first letter opens it. The bar and menu items accept clicks. | [Horizontal menu](https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/hmenu.cpp#L90) · [Menu help](https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L1381) |
| File panels | Two 40-cell panels have double frames, centered paths, yellow headers and a teal active row. The inner column widths are 16, 6, 8 and 5 cells at 80 columns. The status line shows the full current name. Narrow terminals drop detail columns. File colors distinguish directories, ordinary files, executables and marks. | [File list and path title](https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/filelist.cpp#L7810) · [Default palette](https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/palette.cpp#L61) |
| Dialogs | File operations and editor prompts use centered double frames, editable fields and keyboard or mouse buttons. Destructive prompts use a red surface and initially focus Cancel. | [Dialog button rendering](https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/dialog.cpp#L630) · [Supplied copy dialog](../Far-Manager/copy.cpp#L650) |
| Command line | The penultimate row displays the active local path and editable command. Ctrl+O shows the user screen. Enter runs a shell command with captured output. The foreground shell and command actions give interactive programs the actual terminal. | [Supplied command-line renderer](../Far-Manager/cmdline.cpp#L292) · [Command-line keys](https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/FarEng.hlf.m4#L566) |
| Function keys | The bottom row contains ten equal-width slots, with numbers on black and command labels on teal. Labels follow the active keymap and context. F1 lists all bindings, including remapped shortcuts. | [Key bar](https://github.com/FarGroup/FarManager/blob/70bbc2685998ad13a4f2c60dd5743e10e3e970e1/far/keybar.cpp#L69) |

The screenshot’s panel background is `#000080`, its cursor and menu background are `#008080`, and its frames are `#00ffff`. Farma sends these as RGB colors. Glyph shape and pixel size depend on the terminal font and rendering engine.

## Coverage

The menus expose Farma’s implemented operations. Far’s additional panel modes, Windows drive chooser, macro menus, configuration dialogs and plugin-specific screens have no complete equivalents here. The Left and Right menus control sorting, filename filtering and selection by mask. Local and archive panels show size and modification time when the entry provides them. The command line uses the containing local directory when browsing an archive. Captured commands run in separate shells, while an interactive shell retains its own environment until exit.

The terminal regression tests cover the 80×25 grid, resize, menu input, shell commands and terminal restoration. For licensing and attribution, see the [Far Manager BSD license](far-manager-license.md).

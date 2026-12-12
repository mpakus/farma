"""Exercise language selection, localized help and Japanese menu hit targets in real terminals."""

import argparse
from pathlib import Path
import tempfile
from unittest.mock import patch

import pty_smoke
from pty_settings import ENTER, ESC, F1, F10
from pty_smoke import DOWN, HOME, launch


ALT_O = b"\x1bo"
F2 = b"\x1bOQ"
LANGUAGES = [
    # Language code, Options menu, Language command, first F1 action.
    ("en", "Options", "Language", "Switch panel"),
    ("ru", "Параметры", "Язык", "Перейти на другую панель"),
    ("uk", "Параметри", "Мова", "Перейти до іншої панелі"),
    ("ja", "設定", "言語", "パネルを切り替え"),
    ("es", "Opciones", "Idioma", "Cambiar de panel"),
    ("de", "Optionen", "Sprache", "Fenster wechseln"),
    ("it", "Opzioni", "Lingua", "Cambia pannello"),
    ("sv", "Inställningar", "Språk", "Växla panel"),
]


def panels(term, options, *, absent=None):
    return term.wait_screen(options, lambda screen: options in screen.splitlines()[0]
                            and "literal-{0}.txt" in screen
                            and (absent is None or absent not in screen))


def open_picker(term, command):
    term.send(ALT_O)
    term.wait_for(command)
    term.send(ENTER)
    term.wait_for("Svenska")


def check_languages(binary, root):
    left, right, profile = [root / directory for directory in ("left", "right", "profile")]
    for path in (left, right, profile):
        path.mkdir()
    file = left / "literal-{0}.txt"
    file.write_bytes(b"original bytes\n")
    (left / "Folder").write_bytes(b"literal catalog key")
    config = profile / "config.toml"
    original = b'# Keep this comment and user menu exactly as written\n[user_menu]\n"Find files" = "pwd"\n'
    config.write_bytes(original)
    env = {"FARMA_HOME": str(profile), "LC_ALL": "C"}
    previous = LANGUAGES[0]
    for index, language in enumerate(LANGUAGES):
        code, options, command, help_action = language
        # Each fresh process starts with the user's last choice despite the C locale.
        with launch(binary, left, right, env=env) as term:
            panels(term, previous[1])
            open_picker(term, previous[2])
            term.send(HOME + DOWN * index + ENTER)
            panels(term, options, absent="Svenska")
            assert (profile / "language").read_text().strip() == code
            term.send(F1)
            term.wait_for(help_action)
            term.send(ESC)
            panels(term, options, absent=help_action)
            if code == "ja":
                term.wait_for("Folder")  # A real filename equal to a translated catalog key.
                term.send(F2)
                term.wait_for("Find files")  # A user-supplied menu label.
                term.send(ESC)
                panels(term, options, absent="Find files")
            open_picker(term, command)
            term.send(HOME + DOWN + ESC)
            panels(term, options, absent="Svenska")
            assert (profile / "language").read_text().strip() == code
            term.send(F10)
        previous = language
    with launch(binary, left, right, env=env) as term:
        panels(term, previous[1])
        term.send(F10)
    assert config.read_bytes() == original
    assert file.read_bytes() == b"original bytes\n"
    assert (left / "Folder").read_bytes() == b"literal catalog key"

    # On a 48-cell terminal the Japanese Options label occupies cells 26–29.
    # A byte-width calculation puts this click in a different menu.
    with patch.object(pty_smoke, "COLS", 48), tempfile.TemporaryDirectory() as clean:
        with launch(binary, left, right, env={"FARMA_HOME": clean, "LC_ALL": "ja_JP.UTF-8"}) as term:
            term.wait_for("設定")
            term.send(b"\x1b[<0;27;1M\x1b[<0;27;1m")
            term.wait_for("言語")
            term.send(ENTER)
            term.wait_for("Svenska")
            term.send(ESC)
            term.wait_for("設定", absent="Svenska")
            term.send(F10)

    # The translated diagnostic includes the original configuration identifier and token.
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="farma-lang-") as invalid:
        path = Path(invalid)
        (path / "language").write_text("es\n")
        (path / "config.toml").write_text("[panels]\ncopy = 'MetaCase+X'\n")
        with launch(binary, left, right, env={"FARMA_HOME": invalid, "LC_ALL": "C"}) as term:
            term.wait_for("Se ignoró la configuración")
            term.wait_for('panels.copy: modificador de tecla desconocido "MetaCase"')
            term.send(F10)


def check_japanese_media(binary, root):
    from pty_editor import CTRL_F, F4
    from pty_milestone2 import F3, F7
    from pty_rich import png

    directory = root / "media"
    directory.mkdir()
    filename = "a{0}.txt"
    (directory / "z.png").write_bytes(png())
    (directory / filename).write_text("Find text {0}\n")
    env = {"LC_ALL": "ja_JP.UTF-8", "FARMA_LSP": "", "FARMA_HIGHLIGHTER": ""}
    with patch.object(pty_smoke, "COLS", 56), launch(binary, directory, directory, env=env) as term:
        term.wait_for(filename)
        term.send(HOME + DOWN + F3)
        term.wait_screen("Japanese viewer and unmodified file contents", lambda s:
                         "テキストビューアー" in s and "Find text {0}" in s)
        term.send(F7)
        term.wait_for("テキストを検索")
        term.send(ESC)
        term.wait_for("テキストビューアー", absent="テキストを検索")
        term.send(F4)
        term.wait_for("16 進ビューアー")
        term.send(ESC)
        term.wait_for("設定", absent="16 進ビューアー")
        term.send(F4)
        term.wait_screen("Japanese editor and cell-aligned location", lambda s:
                         "エディター" in s and "1 行、1 列" in s and "Find text {0}" in s)
        term.send(CTRL_F)
        term.wait_for("検索文字列")
        term.send(ESC)
        term.wait_for("1 行、1 列", absent="検索文字列")
        term.send(ESC)
        term.wait_for("設定", absent="1 行、1 列")
        term.send(b"\x11")  # Ctrl+Q
        term.wait_for("テキストプレビュー")
        term.send(b"\x1b[23~")  # F11
        term.wait_for("プラグイン")
        term.send(ESC)
        # The preview can remain visible above F11. Wait for Esc to dismiss
        # the plugin menu before sending the escape sequence for Down.
        term.wait_for("テキストプレビュー", absent="プラグイン")
        term.send(DOWN)
        term.wait_screen("both Japanese image controls fit the narrow preview", lambda screen:
                         "Alt+=/- ズーム" in screen and "Alt+0 全体表示" in screen)
        term.send(F10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", type=Path, default=Path("target/debug/farma"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="farma-language-") as temp:
        binary = args.binary.resolve(strict=True)
        check_languages(binary, Path(temp))
        check_japanese_media(binary, Path(temp))
    print("Eight UI languages, restart persistence, picker cancellation and Japanese mouse navigation passed.")

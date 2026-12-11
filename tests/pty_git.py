"""Browse repositories from Quick View and check that history navigation is read-only."""

import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time
from unittest.mock import patch

import pty_smoke
from pty_smoke import DOWN, HOME, launch

Q, FOCUS, ENTER, ESC, QUIT = b"\x11", b"\x07", b"\r", b"\x1b", b"\x1b[21~"
NEXT, PREV = b"\x1b[6~", b"\x1b[5~"


def git(repo, *args):
    env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
    env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
               GIT_AUTHOR_NAME="Test Author", GIT_COMMITTER_NAME="Test Author",
               GIT_AUTHOR_EMAIL="test@example.invalid", GIT_COMMITTER_EMAIL="test@example.invalid")
    return subprocess.check_output(["git", "-C", str(repo), *args], env=env, text=True).strip()


def preview(term, folder, expected):
    term.wait_for(folder)
    term.send(HOME + DOWN + Q)
    term.wait_for(expected)


def search(term, value, expected):
    term.send(b"/")
    term.wait_for("Search commits")
    term.send(value.encode() + ENTER)
    term.wait_for(expected, absent="Search commits")


def test(binary, root):
    parent, other = root / "left", root / "right"
    parent.mkdir()
    other.mkdir()
    repo = parent / "project"
    repo.mkdir()
    git(repo, "init", "-q", "-b", "main")
    git(repo, "commit", "-q", "--allow-empty", "-m", "first release", "-m", "literal [needle] in body")
    first = git(repo, "rev-parse", "HEAD")
    git(repo, "branch", "dev")
    for i in range(27):
        git(repo, "commit", "-q", "--allow-empty", "-m", f"update {i:02d}")
    git(repo, "switch", "-q", "dev")
    git(repo, "commit", "-q", "--allow-empty", "-m", "dev only")
    dev = git(repo, "rev-parse", "HEAD")
    git(repo, "switch", "-q", "main")
    tip = git(repo, "rev-parse", "HEAD")
    (repo / "untracked").write_text("keep this file")
    before = git(repo, "status", "--porcelain")
    refs = git(repo, "show-ref", "--heads")
    with launch(binary, parent, other) as term:
        preview(term, "project", "Git repository · main")
        term.wait_for("update 26")
        term.send(FOCUS)
        term.wait_for("B Branches")
        term.send(NEXT)
        term.wait_for("first release")
        term.send(PREV)
        term.wait_for("update 26")
        search(term, "[NEEDLE]", "first release")
        term.send(ENTER)
        term.wait_for("Test Author")
        term.wait_for(first)
        term.wait_for("literal [needle] in body")
        term.send(ESC)
        term.wait_for("first release", absent="Commit details")
        search(term, first[:10], "first release")
        search(term, dev[:12], "No matches.")
        search(term, "", "update 26")
        term.send(b"b")
        term.wait_for("Enter Select branch")
        term.send(HOME + ENTER)
        term.wait_for("Git repository · dev")
        term.wait_for("dev only")
        term.send(ESC)
        term.wait_for("Ctrl+G Browse Git")
        term.send(Q)
        term.wait_for("project", absent="Quick view")
        term.send(QUIT)
    assert git(repo, "symbolic-ref", "--short", "HEAD") == "main"
    assert git(repo, "rev-parse", "HEAD") == tip
    assert git(repo, "status", "--porcelain") == before
    assert git(repo, "show-ref", "--heads") == refs
    assert (repo / "untracked").read_text() == "keep this file"

    git(repo, "checkout", "-q", "--detach", first)
    with launch(binary, parent, other) as term:
        preview(term, "project", "Detached HEAD")
        term.wait_for("first release")
        term.send(QUIT)

    # Linked worktrees have a .git file and bare repos store HEAD at the root.
    linked = root / "linked"
    git(repo, "worktree", "add", "-q", str(linked), "dev")
    bare = root / "mirror.git"
    git(repo, "clone", "--bare", "-q", str(repo), str(bare))
    for path, label in [(linked, "Git repository · dev"), (bare, "Detached HEAD")]:
        with launch(binary, path, other) as term:
            term.wait_panels()
            term.send(HOME + Q)
            term.wait_for(label)
            term.send(QUIT)

    # Moving off a repository cancels its process and discards late results.
    slow_bin = root / "slow-bin"
    slow_bin.mkdir()
    marker = root / "started"
    fake = slow_bin / "git"
    fake.write_text('#!/bin/sh\necho $$ > "$MARKER"\nexec /bin/sleep 30\n')
    fake.chmod(0o755)
    (parent / "z-file.txt").write_text("fresh file preview")
    with launch(binary, parent, other, env={"PATH": str(slow_bin), "MARKER": str(marker)}) as term:
        preview(term, "project", "Loading preview")
        deadline = time.monotonic() + 5
        while not marker.exists():
            assert time.monotonic() < deadline
            time.sleep(0.01)
        term.send(DOWN)
        term.wait_for("fresh file preview")
        try:
            os.kill(int(marker.read_text()), 0)
        except ProcessLookupError:
            pass
        else:
            raise AssertionError("Git helper survived navigation")
        term.send(QUIT)

    empty = parent / "a-empty"
    empty.mkdir()
    git(empty, "init", "-q", "-b", "trunk")
    with launch(binary, parent, other) as term:
        preview(term, "a-empty", "Git repository · trunk")
        term.wait_for("No commits yet.")
        term.send(QUIT)
    with launch(binary, parent, other, env={"PATH": str(other)}) as term:
        preview(term, "a-empty", "git not installed")
        term.send(Q)
        term.wait_for("a-empty", absent="git not installed")
        term.send(QUIT)
    with patch.object(pty_smoke, "COLS", 64), launch(binary, repo, other, env={"LC_ALL": "ja_JP.UTF-8"}) as term:
        term.wait_for("untracked")
        term.send(HOME + Q)
        term.wait_for("コミット履歴")
        term.send(FOCUS + b"/")
        term.wait_for("コミット検索")
        term.send(ESC)
        term.wait_for("コミット履歴", absent="コミット検索")
        term.send(QUIT)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    binary = parser.parse_args().binary.resolve()
    with tempfile.TemporaryDirectory(prefix="farma-git-") as name:
        test(binary, Path(name))
    print("Git branches, paging, commit details, message/hash search, detached and empty repositories, missing Git and Japanese controls passed.")

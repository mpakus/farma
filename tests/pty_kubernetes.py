"""Qualify the built-in Kubernetes panel via F11 and its framed provider protocol."""
import base64
import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from unittest.mock import patch

import pty_smoke
from pty_docker import choose, session, ENTER, ESC, F3, QUIT
from pty_smoke import DOWN, HOME, PARENT, launch

FLAG = "--kubernetes-provider"
CONTEXT = "org:qa/cluster"
FIXTURE = r'''
import fcntl, json, os, pathlib, sys, time
root = pathlib.Path(os.environ["QA_CLUSTER"])
args = sys.argv[1:]
with (root / "calls").open("a") as log: print(json.dumps(args), file=log)
if args == ["config","get-contexts","-o","name"]:
    print("org:qa/cluster")
    raise SystemExit
assert args[:2] == ["--context","org:qa/cluster"], args
args = args[2:]
if args[:2] == ["get","namespaces"]:
    assert args[2] == "-o" and args[3].startswith("jsonpath=")
    print("blue\ngreen\nslow")
    raise SystemExit
assert args[0] == "--namespace" and args[1] in ("blue","green","slow"), args
ns = args[1]
args = args[2:]
uid = "uid-" + ns
if ns=="slow":
    lock = (root / "slow.lock").open("w")
    fcntl.flock(lock, fcntl.LOCK_EX)
    (root / "started").touch()
    time.sleep(25)
if args[:2] == ["get","pods"]:
    print("web\t"+uid)
    if (root / "many").exists():
        for i in range(130): print(f"pod{i}\tuid{i}")
elif args[:3] == ["get","pod","web"]:
    assert args[3]=="-o" and args[4].startswith("jsonpath=") and ".spec.containers" in args[4]
    print("new-uid" if (root/"new-uid").exists() else uid)
    print("T\tReady\tTrue\t\nC\tapp\nC\tinit\nC\tdebug")
    print("S\tapp\t"+("2" if (root/"restart").exists() else "1")+"\tcontainerd://abc\t")
elif args[:4] == ["logs","web","-c","app"]:
    assert args[4:6]==["--tail=200","--limit-bytes=1048576"] and args[6:] in ([],["--previous"])
    if (root / "deny").exists():
        print("Forbidden: pods/log", file=sys.stderr)
        raise SystemExit(1)
    if (root/"during").exists(): (root / (root/"during").read_text()).touch()
    print("warning from kubectl",file=sys.stderr)
    if (root/"payload").exists(): sys.stdout.buffer.write((root/"payload").read_bytes())
    else: print(ns+("-previous" if "--previous" in args else "-current"))
else: raise AssertionError(args)
'''


def protocol(binary, env, root):
    def key(*parts):
        return json.dumps([CONTEXT, "blue", *parts])
    def read(call):
        return call("read", id=key("web","uid-blue","app","current"), offset=0, limit=65536)
    with session(binary, env, FLAG) as call:
        (root / "many").touch()
        page = call("list", dir=key(), offset=0, limit=128)["result"]
        assert len(page["entries"]) == 128 and page["more"]
        (root / "many").unlink()
        page = call("list", dir=key(), offset=128, limit=128)["result"]
        assert len(page["entries"]) == 3 and not page["more"]
        original = b"A" * 65536 + b"old snapshot"
        payload = root / "payload"
        payload.write_bytes(original)
        chunk = read(call)["result"]
        assert not chunk["eof"]
        payload.write_bytes(b"new response")
        rest = call("read", id=key("web","uid-blue","app","current"), offset=65536,limit=65536)["result"]
        assert rest["eof"] and base64.b64decode(chunk["data"]) + base64.b64decode(rest["data"]) == original
        payload.unlink()
        for change in ("new-uid","restart"):
            (root / "during").write_text(change)
            assert "changed" in read(call)["error"]["message"]
            (root / change).unlink()
            (root / "during").unlink()
        (root / "new-uid").touch()
        before = (root / "calls").read_text().splitlines()
        assert "changed" in read(call)["error"]["message"]
        calls = (root / "calls").read_text().splitlines()[len(before):]
        assert len(calls) == 1 and "logs" not in json.loads(calls[0])
        (root / "new-uid").unlink()
        (root / "deny").touch()
        assert "Forbidden" in read(call)["error"]["message"]


def view(term, message, folder):
    term.send(F3)
    term.wait_for(message)
    term.send(F3)
    term.wait_for(folder, absent="Text viewer")


def terminal(binary, env, root):
    (root / "original.txt").touch()
    with launch(binary, root, root, env=env) as term:
        term.wait_for("original.txt")
        choose(term, "Kubernetes")
        assert not (root / "calls").exists()
        term.send(ENTER)
        term.wait_for(CONTEXT+"/")
        term.send(ENTER)
        term.wait_for("blue/")
        for i,ns in enumerate(("blue","green")):
            term.send(HOME+DOWN*i+ENTER)
            term.wait_for("web/")
            term.send(ENTER)
            term.wait_for("debug/")
            view(term, "Namespace: "+ns, "Pod conditions")
            term.send(DOWN+ENTER)
            term.wait_for("Previous logs")
            view(term, ns+"-current","Current logs")
            term.send(DOWN)
            view(term, ns+"-previous","Previous logs")
            for folder in ("Pod conditions","web/","blue/"):
                term.send(PARENT)
                term.wait_for(folder)
        term.send(HOME+DOWN*2+ENTER)
        deadline = time.monotonic() + 8
        while not (root/"started").exists() and time.monotonic()<deadline: time.sleep(.02)
        assert (root/"started").exists()
        term.send(ESC)
        term.wait_for("Open cancelled.")
        with (root/"slow.lock").open() as lock:
            fcntl.flock(lock, fcntl.LOCK_EX|fcntl.LOCK_NB)
        term.send(ESC)
        term.wait_for("original.txt", absent="blue/")
        term.send(QUIT)


def fixture(binary):
    with tempfile.TemporaryDirectory(prefix="farma-kube-") as tmp:
        root = Path(tmp)
        tool = root / "kubectl"
        tool.write_text("#!" + sys.executable + "\n" + FIXTURE)
        tool.chmod(0o755)
        env = {"LC_ALL":"C","PATH":tmp,"QA_CLUSTER":tmp,"FARMA_HOME":str(root/"profile")}
        terminal(binary,env,root)
        protocol(binary,env,root)
        tool.unlink()
        with patch.object(pty_smoke, "COLS", 58), launch(binary,root,root,env={**env,"LC_ALL":"ja_JP.UTF-8"}) as term:
            term.wait_for("設定")
            choose(term,"Kubernetes")
            term.send(ENTER)
            term.wait_for("kubectl をインストール")
            term.send(ESC)
            term.wait_for("設定", absent="Ctrl+PageUp")
            term.send(QUIT)
    print("Default F11 Kubernetes navigation, current/previous logs, RBAC, UID/restart races, snapshots, cancellation and Japanese diagnostics passed.")


def live(binary, context, ns, pod, container):
    """Uses a disposable pod with one restart and known current/previous log markers."""
    def output(*args):
        return subprocess.check_output(["kubectl", *args],text=True).strip()
    original = output("config","current-context")
    contexts = output("config","get-contexts","-o","name").splitlines()
    def names(*args):
        return output("--context",context,*args,"-o",'jsonpath={range .items[*]}{.metadata.name}{"\\n"}{end}').splitlines()
    spaces = names("get","namespaces")
    pods = names("--namespace",ns,"get","pods")
    container_names = output(
        "--context", context, "--namespace", ns, "get", "pod", pod, "-o",
        "jsonpath=" + "".join(
            '{range .spec.' + field + '[*]}{.name}{"\\n"}{end}'
            for field in ("containers", "initContainers", "ephemeralContainers")
        ),
    ).splitlines()
    with tempfile.TemporaryDirectory() as tmp, launch(binary,Path(tmp),Path(tmp)) as term:
        term.wait_panels()
        choose(term,"Kubernetes")
        for rows,name in ((contexts,context),(spaces,ns),(pods,pod)):
            term.send(ENTER)
            term.wait_for(name+"/")
            term.send(HOME+DOWN*rows.index(name))
        term.send(ENTER)
        term.wait_for(container+"/")
        view(term, "Ready: True","Pod conditions")
        term.send(HOME + DOWN * (1 + container_names.index(container)) + ENTER)
        term.wait_for("Current logs")
        view(term,"farma-p02-current","Current logs")
        term.send(DOWN)
        view(term,"farma-p02-previous","Previous logs")
        term.send(ESC)
        term.wait_panels(absent="Current logs")
        term.send(QUIT)
    assert output("config","current-context") == original
    print("Live pod conditions and both log generations passed without changing the kubeconfig context.")


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    if len(sys.argv)==7 and sys.argv[2]=="--live": live(binary,*sys.argv[3:])
    else: fixture(binary)

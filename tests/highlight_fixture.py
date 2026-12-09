"""An independent version-1 highlighter for the terminal integration test."""

import json
from pathlib import Path
import struct
import sys


def receive():
    size, = struct.unpack(">I", sys.stdin.buffer.read(4))
    assert size <= 1024 * 1024
    return json.loads(sys.stdin.buffer.read(size))


def send(message):
    payload = json.dumps(message).encode()
    sys.stdout.buffer.write(struct.pack(">I", len(payload)) + payload)
    sys.stdout.buffer.flush()


assert receive() == {"method": "hello", "major": 1}
send({"major": 1})
request = receive()
assert request["method"] == "editor.highlight"
data = request["text"].encode()
word = b"external_highlight_fixture"
start = data.index(word)
end = start + len(word)
assert request["start_byte"] <= start < end <= request["end_byte"]
Path(sys.argv[1]).write_text("highlight response sent")
send({
    "revision": request["revision"],
    "spans": [{"start_byte": start, "end_byte": end, "kind": "number"}],
})

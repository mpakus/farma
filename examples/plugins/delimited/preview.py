#!/usr/bin/env python3
"""Farma preview.render 1.0 provider for UTF-8 CSV and TSV."""
import base64
import codecs
import csv
import io
import json
import struct
import sys
import unicodedata


def read_frame():
    size, = struct.unpack(">I", sys.stdin.buffer.read(4))
    if not 0 < size <= 1024 * 1024:
        raise ValueError("Invalid frame length")
    return json.loads(sys.stdin.buffer.read(size))


def send(frame):
    data = json.dumps(frame, ensure_ascii=False).encode("utf-8")
    sys.stdout.buffer.write(struct.pack(">I", len(data)) + data)
    sys.stdout.buffer.flush()


def cell(value):
    return "".join(
        " " if unicodedata.category(ch) in ("Cc", "Cf", "Zl", "Zp") else ch
        for ch in value[:42]
    )


def preview(params):
    raw = base64.b64decode(params["data"], validate=True)
    truncated = params["truncated"]
    # An incomplete final UTF-8 character is valid at the bounded prefix boundary.
    text = codecs.getincrementaldecoder("utf-8-sig")().decode(raw, final=not truncated)
    if truncated:
        text = text[:max(text.rfind("\n"), text.rfind("\r")) + 1]
    rows = csv.reader(io.StringIO(text, newline=""), delimiter="\t" if params["extension"] == "tsv" else ",", strict=True)
    sample = []
    count = 0
    try:
        for row in rows:
            if len(sample) < 13:
                sample.append(row)
            count += 1
    except csv.Error:
        if not truncated:
            raise
    if not sample:
        empty = "No complete records in the first 64 KiB" if truncated else "Empty table"
        return {"heading": "Table preview", "lines": [empty]}
    columns = len(sample[0])
    n = max(0, count - 1)
    suffix = " in first 64 KiB" if truncated else ""
    column_word = "column" if columns == 1 else "columns"
    row_word = "row" if n == 1 else "rows"
    lines = [f"{columns} {column_word} · {n} data {row_word}{suffix}"]
    for row in sample:
        fields = [cell(value) for value in row[:8]]
        if len(row) > 8:
            fields.append("…")
        lines.append(" │ ".join(fields))
    return {"heading": "Table preview", "lines": lines}


def main():
    hello = read_frame()
    if hello.get("method") != "hello" or hello.get("major") != 1:
        return
    send({"major": 1})
    request = read_frame()
    try:
        if request["method"] != "preview.render":
            raise ValueError("Unsupported method")
        result = preview(request["params"])
        send({"id": request["id"], "result": result})
    except (KeyError, ValueError, csv.Error):
        send({"id": request.get("id"), "error": {"message": "Expected a UTF-8 CSV or TSV table"}})


if __name__ == "__main__":
    main()

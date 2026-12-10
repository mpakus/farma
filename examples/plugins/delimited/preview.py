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
from typing import NamedTuple


class Labels(NamedTuple):
    title: str
    empty: str
    incomplete: str
    summary: str
    prefix_note: str
    invalid: str


LABELS = {
    "en": Labels("Table preview", "Empty table", "No complete records in the first 64 KiB", "", " in first 64 KiB", "Expected a UTF-8 CSV or TSV table"),
    "ru": Labels("Просмотр таблицы", "Таблица пуста", "В первых 64 КиБ нет полных записей", "Столбцов: {0} · Строк данных: {1}", " в первых 64 КиБ", "Ожидается таблица CSV или TSV в UTF-8"),
    "uk": Labels("Перегляд таблиці", "Таблиця порожня", "У перших 64 КіБ немає повних записів", "Стовпців: {0} · Рядків даних: {1}", " у перших 64 КіБ", "Очікується таблиця CSV або TSV у UTF-8"),
    "ja": Labels("表のプレビュー", "空の表です", "先頭の 64 KiB に完全なレコードがありません", "{0} 列 · データ {1} 行", "（先頭の 64 KiB）", "UTF-8 の CSV または TSV が必要です"),
    "es": Labels("Vista previa de tabla", "Tabla vacía", "No hay registros completos en los primeros 64 KiB", "Columnas: {0} · Filas de datos: {1}", " en los primeros 64 KiB", "Se esperaba una tabla CSV o TSV en UTF-8"),
    "de": Labels("Tabellenvorschau", "Leere Tabelle", "Keine vollständigen Datensätze in den ersten 64 KiB", "Spalten: {0} · Datenzeilen: {1}", " in den ersten 64 KiB", "CSV- oder TSV-Tabelle in UTF-8 erwartet"),
    "it": Labels("Anteprima tabella", "Tabella vuota", "Nessun record completo nei primi 64 KiB", "Colonne: {0} · Righe di dati: {1}", " nei primi 64 KiB", "È richiesta una tabella CSV o TSV in UTF-8"),
    "sv": Labels("Tabellförhandsvisning", "Tom tabell", "Inga fullständiga poster i de första 64 KiB", "Kolumner: {0} · Datarader: {1}", " i de första 64 KiB", "En CSV- eller TSV-tabell i UTF-8 krävs"),
}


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
    labels = LABELS.get(params.get("language"), LABELS["en"])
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
        return {"heading": labels.title, "lines": [labels.incomplete if truncated else labels.empty]}
    columns = len(sample[0])
    n = max(0, count - 1)
    if labels.summary:
        summary = labels.summary.format(columns, n)
    else:
        column_word = "column" if columns == 1 else "columns"
        row_word = "row" if n == 1 else "rows"
        summary = f"{columns} {column_word} · {n} data {row_word}"
    lines = [summary + (labels.prefix_note if truncated else "")]
    for row in sample:
        fields = [cell(value) for value in row[:8]]
        if len(row) > 8:
            fields.append("…")
        lines.append(" │ ".join(fields))
    return {"heading": labels.title, "lines": lines}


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
        labels = LABELS.get(request.get("params", {}).get("language"), LABELS["en"])
        send({"id": request.get("id"), "error": {"message": labels.invalid}})


if __name__ == "__main__":
    main()

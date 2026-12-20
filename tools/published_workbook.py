"""Shared readers for the pinned core-contributor workbook inputs."""

import posixpath
import re
from decimal import Decimal
from pathlib import Path
from xml.etree import ElementTree as ET
from zipfile import ZipFile

import pyarrow as pa


ROOT = Path(__file__).resolve().parents[1] / "upstream" / "sdtm_rules"

def text_nodes(node):
    return "".join(t.text or "" for t in node.findall(".//{*}t"))


def workbook(path):
    """Read just the source workbook's cached cell values, indexed by A1 address."""
    with ZipFile(path) as archive:
        def xml(member):
            return ET.fromstring(archive.read(member))

        targets = {
            rel.get("Id"): rel.get("Target")
            for rel in xml("xl/_rels/workbook.xml.rels")
        }
        strings = (
            [text_nodes(item) for item in xml("xl/sharedStrings.xml")]
            if "xl/sharedStrings.xml" in archive.namelist()
            else []
        )
        sheets = {}
        for sheet in xml("xl/workbook.xml").findall(".//{*}sheet"):
            rid = sheet.get("{http://schemas.openxmlformats.org/officeDocument/2006/relationships}id")
            target = targets[rid]
            member = target.lstrip("/") if target.startswith("/") else posixpath.join("xl", target)
            rows = {}
            for row in xml(member).findall(".//{*}row"):
                cells = {}
                for cell in row.findall("{*}c"):
                    column = re.fullmatch(r"([A-Z]+)\d+", cell.get("r"))[1]
                    value = cell.findtext("{*}v")
                    kind = cell.get("t")
                    if kind == "s":
                        value = strings[int(value)]
                    elif kind == "inlineStr":
                        value = text_nodes(cell)
                    elif value not in (None, "") and kind in (None, "n"):
                        value = Decimal(value)
                    cells[column] = value
                rows[int(row.get("r"))] = cells
            sheets[sheet.get("name")] = rows
    return sheets


def dataset_rows(rows):
    columns = [col for col, name in rows[1].items() if name not in (None, "")]
    return columns, [
        index for index, row in sorted(rows.items())
        if index > 4 and any(row.get(column) not in (None, "") for column in columns)
    ]


def dataset_table(sheets, filename, dataset_class):
    declaration = sheets["Datasets"]
    columns = {text: col for col, text in declaration[1].items()}
    (attributes,) = [
        row for index, row in declaration.items()
        if index > 1 and row.get(columns["Filename"]) == filename
    ]
    rows = sheets[filename]
    domain = filename.removesuffix(".xpt").upper()
    metadata = {"name": domain, "domain": domain, "file_name": filename}
    if dataset_class is not None:
        metadata["dataset_class"] = dataset_class
    if "File Size" in columns:
        size = Decimal(attributes[columns["File Size"]])
        assert size == int(size)
        metadata["file_size"] = str(int(size))

    # The original worksheets put names, labels, SAS types, and lengths in
    # rows 1–4. Formatting-only and all-empty spreadsheet rows are not records.
    source, data_rows = dataset_rows(rows)
    fields, arrays = [], []
    for column in source:
        name = rows[1][column]
        label = rows[2].get(column)
        raw = [rows[index].get(column) for index in data_rows]
        if rows[3][column] == "Char":
            dtype = pa.string()
            values = [None if value is None else str(value) for value in raw]
        else:
            assert rows[3][column] == "Num", (filename, name, rows[3][column])
            values = [None if value in (None, "") else Decimal(value) for value in raw]
            integral = all(value is None or value == int(value) for value in values)
            dtype = pa.int64() if integral else pa.float64()
            coerce = int if integral else float
            values = [None if value is None else coerce(value) for value in values]
        length = rows.get(4, {}).get(column)
        attributes = {}
        if label is not None:
            attributes["label"] = str(label)
        if length not in (None, ""):
            attributes["length"] = str(length)
        fields.append(pa.field(name, dtype, metadata=attributes or None))
        arrays.append(pa.array(values, type=dtype))
    return pa.Table.from_arrays(arrays, schema=pa.schema(fields, metadata=metadata))

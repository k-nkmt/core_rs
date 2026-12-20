"""Regenerate corrected workbook replacements from replacements/manifest.json.

Stdlib-only zip surgery: every archive member is copied byte-for-byte except the edited
worksheet XMLs.  The original upstream workbook stays untouched.  Supported edits:

- cell value change: {"sheet"?, "cell": "B4", "before": <value>, "after": <value>}
- cell removal:      {"sheet"?, "cell": "F4", "before": <value>, "after": null}
- fill blank cell:   {"sheet"?, "cell": "G32", "before": null, "after": <value>}
                     (after "" writes an inlineStr cell that parses as empty text)
- row insertion:     {"sheet"?, "row": 3, "before": null, "after": {"A": ..., "B": ...}}
- row removal:       {"sheet"?, "row": 5, "before": {"A": ...}, "after": null}

"sheet" defaults to "Validation".  After writing each replacement, the script verifies
with the harness's own parser that the workbook differs exactly in the documented edits
and nothing else.  The fixed upstream revision is recorded once in the manifest;
individual file hashes are not part of the replacement contract.

Run: uv run --no-sync python tools/make_workbook_replacements.py
"""

import json
import posixpath
import re
import xml.etree.ElementTree as ET
from decimal import Decimal
from pathlib import Path
from zipfile import ZipFile, ZIP_DEFLATED

from published_workbook import ROOT, workbook

MAIN = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
RELS = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
MANIFEST = (Path(__file__).resolve().parents[1]
            / "tests/fixtures/published_replacements/manifest.json")

ET.register_namespace("", MAIN)
ET.register_namespace("r", RELS)
ET.register_namespace("mc", "http://schemas.openxmlformats.org/markup-compatibility/2006")
ET.register_namespace("x14ac", "http://schemas.microsoft.com/office/spreadsheetml/2009/9/ac")
ET.register_namespace("xr", "http://schemas.microsoft.com/office/spreadsheetml/2014/revision")
ET.register_namespace("xr2", "http://schemas.microsoft.com/office/spreadsheetml/2015/revision2")
ET.register_namespace("xr3", "http://schemas.microsoft.com/office/spreadsheetml/2016/revision3")


def sheet_members(archive):
    workbook_xml = ET.fromstring(archive.read("xl/workbook.xml"))
    rels = ET.fromstring(archive.read("xl/_rels/workbook.xml.rels"))
    targets = {rel.get("Id"): rel.get("Target") for rel in rels}
    members = {}
    for sheet in workbook_xml.findall(".//{*}sheet"):
        target = targets[sheet.get(f"{{{RELS}}}id")]
        member = target.lstrip("/") if target.startswith("/") else posixpath.join("xl", target)
        members[sheet.get("name")] = member
    return members


def cell_value(cell, strings=()):
    """The cell's value as the harness parser reads it (mirrors workbook())."""
    if cell.get("t") == "inlineStr":
        inline = cell.find(f"{{{MAIN}}}is")
        return "".join(inline.itertext()) if inline is not None else None
    value = cell.findtext(f"{{{MAIN}}}v")
    if cell.get("t") == "s":
        return strings[int(value)] if value not in (None, "") else value
    if cell.get("t") in ("str", "b") or value in (None, ""):
        return value
    return Decimal(value)


def column_index(column):
    index = 0
    for letter in column:
        index = index * 26 + ord(letter) - ord("A") + 1
    return index


def make_cell(ref, value):
    cell = ET.Element(f"{{{MAIN}}}c", {"r": ref})
    if isinstance(value, str):
        cell.set("t", "inlineStr")
        inline = ET.SubElement(cell, f"{{{MAIN}}}is")
        text = ET.SubElement(inline, f"{{{MAIN}}}t")
        text.text = value
    elif isinstance(value, (int, float, Decimal)) and float(value) == int(float(value)):
        cell.set("t", "n")
        number = ET.SubElement(cell, f"{{{MAIN}}}v")
        number.text = str(int(float(value)))
    else:
        raise ValueError(f"cell {ref}: unsupported inserted value {value!r}")
    return cell


def insert_cell(row_element, ref, value):
    column = re.fullmatch(r"([A-Z]+)\d+", ref)[1]
    cell = make_cell(ref, value)
    position = column_index(column)
    for index, existing in enumerate(row_element.findall(f"{{{MAIN}}}c")):
        existing_column = re.fullmatch(r"([A-Z]+)\d+", existing.get("r"))[1]
        if column_index(existing_column) > position:
            row_element.insert(index, cell)
            return
    row_element.append(cell)


def set_string(cell, text):
    if cell.get("t") == "inlineStr":
        target = cell.find(f"{{{MAIN}}}is/{{{MAIN}}}t")
        if target is None:
            raise ValueError(f"cell {cell.get('r')}: inlineStr cell has no text node")
        target.text = text
        return
    value = cell.find(f"{{{MAIN}}}v")
    if value is None:
        raise ValueError(f"cell {cell.get('r')} has no value element")
    value.text = text


def values_match(documented, actual):
    if isinstance(documented, (int, float)) and isinstance(actual, Decimal):
        return actual == Decimal(documented)
    return actual == documented


def apply_cell_edit(sheet, edit, strings=()):
    ref = edit["cell"]
    rows = {int(row.get("r")): row for row in sheet.findall(f".//{{{MAIN}}}row")}
    row_number = int(re.fullmatch(r"([A-Z]+)(\d+)", ref)[2])
    row_element = rows.get(row_number)
    cells = {cell.get("r"): cell for cell in sheet.findall(f".//{{{MAIN}}}c")}
    cell = cells.get(ref)
    before = edit["before"]
    if before is None and cell is None:
        if row_element is None:
            raise ValueError(f"cell {ref}: row {row_number} not found for insertion")
        insert_cell(row_element, ref, edit["after"])
        return
    if cell is None:
        raise ValueError(f"cell {ref} not found in sheet XML")
    current = cell_value(cell, strings)
    if not values_match(before, current):
        raise ValueError(f"cell {ref}: documented before {before!r} != actual {current!r}")
    after = edit["after"]
    if after is None:
        for candidate in sheet.findall(f".//{{{MAIN}}}row"):
            if cell in list(candidate):
                candidate.remove(cell)
                break
        else:
            raise ValueError(f"cell {ref}: parent row not found")
    elif isinstance(after, str):
        if cell.get("t") == "s":
            # Keep the replacement cell-local even when the original text is shared.
            value = cell.find(f"{{{MAIN}}}v")
            if value is not None:
                cell.remove(value)
            cell.set("t", "inlineStr")
            inline = ET.SubElement(cell, f"{{{MAIN}}}is")
            text = ET.SubElement(inline, f"{{{MAIN}}}t")
            text.text = after
        elif cell.get("t") in ("str", "inlineStr"):
            set_string(cell, after)
        else:
            # A corrected annotation can intentionally turn a numeric workbook
            # cell into text (for example a comma-separated full projection).
            # Make only that cell inline and leave shared strings untouched.
            value = cell.find(f"{{{MAIN}}}v")
            if value is not None:
                cell.remove(value)
            cell.set("t", "inlineStr")
            inline = ET.SubElement(cell, f"{{{MAIN}}}is")
            text = ET.SubElement(inline, f"{{{MAIN}}}t")
            text.text = after
    elif isinstance(after, (int, float)) and float(after).is_integer():
        value = cell.find(f"{{{MAIN}}}v")
        if value is None:
            raise ValueError(f"cell {ref} has no value element")
        if cell.get("t") == "str":
            cell.set("t", "n")
        value.text = str(int(after))
    else:
        raise ValueError(f"cell {ref}: unsupported replacement value {after!r}")


def apply_row_edit(sheet, edit, strings=()):
    number = edit["row"]
    data = sheet.find(f".//{{{MAIN}}}sheetData")
    rows = {int(row.get("r")): row for row in data.findall(f"{{{MAIN}}}row")}
    element = rows.get(number)
    before, after = edit["before"], edit["after"]
    if before is None:
        if element is not None:
            raise ValueError(f"row {number}: documented as absent but present")
        element = ET.Element(f"{{{MAIN}}}row", {"r": str(number)})
        for column in sorted(after, key=column_index):
            element.append(make_cell(f"{column}{number}", after[column]))
        inserted = False
        for index, existing in enumerate(data.findall(f"{{{MAIN}}}row")):
            if int(existing.get("r")) > number:
                data.insert(index, element)
                inserted = True
                break
        if not inserted:
            data.append(element)
        return
    if element is None:
        raise ValueError(f"row {number}: documented for removal but absent")
    if after is not None:
        raise ValueError(f"row {number}: row edits support insertion or removal only")
    cells = {}
    for cell in element.findall(f"{{{MAIN}}}c"):
        column = re.fullmatch(r"([A-Z]+)\d+", cell.get("r"))[1]
        cells[column] = cell_value(cell, strings)
    documented = {column: value for column, value in before.items()}
    for column, value in documented.items():
        if not values_match(value, cells.get(column)):
            raise ValueError(
                f"row {number} column {column}: documented {value!r} != actual {cells.get(column)!r}"
            )
    if set(cells) != set(documented):
        raise ValueError(
            f"row {number}: documented columns {sorted(documented)} != actual {sorted(cells)}"
        )
    data.remove(element)


def apply_edits(xml_bytes, edits, strings=()):
    sheet = ET.fromstring(xml_bytes)
    for edit in edits:
        if "cell" in edit:
            apply_cell_edit(sheet, edit, strings)
        else:
            apply_row_edit(sheet, edit, strings)
    body = ET.tostring(sheet, encoding="unicode")
    if xml_bytes.startswith(b"<?xml"):
        body = f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n{body}'
    return body.encode("utf-8")


def rewrite_archive(source, target, replacements):
    with ZipFile(source) as original, ZipFile(target, "x", ZIP_DEFLATED) as out:
        for info in original.infolist():
            body = original.read(info.filename)
            if info.filename in replacements:
                body = replacements[info.filename]
            out.writestr(info, body)


def cell_level_edits(edits):
    """Normalize row edits to cell-level (sheet, cell, before, after) quadruples."""
    normalized = []
    for edit in edits:
        sheet = edit.get("sheet", "Validation")
        if "cell" in edit:
            normalized.append((sheet, edit["cell"], edit["before"], edit["after"]))
            continue
        number = edit["row"]
        content = edit["after"] if edit["before"] is None else edit["before"]
        for column, value in content.items():
            before = None if edit["before"] is None else value
            after = value if edit["before"] is None else None
            normalized.append((sheet, f"{column}{number}", before, after))
    return normalized


def verify(original_sheets, corrected_sheets, edits):
    normalized = cell_level_edits(edits)
    documented = {}
    for sheet, ref, before, after in normalized:
        match = re.fullmatch(r"([A-Z]+)(\d+)", ref)
        documented[sheet, match[1], int(match[2])] = (before, after, ref)
    problems = []
    for name in sorted(set(original_sheets) | set(corrected_sheets)):
        original_rows = original_sheets.get(name, {})
        corrected_rows = corrected_sheets.get(name, {})
        if original_rows == corrected_rows:
            continue
        for row in sorted(set(original_rows) | set(corrected_rows)):
            original_row = original_rows.get(row, {})
            corrected_row = corrected_rows.get(row, {})
            for column in sorted(set(original_row) | set(corrected_row)):
                before = original_row.get(column)
                after = corrected_row.get(column)
                if before == after:
                    continue
                key = (name, column, row)
                edit = documented.pop(key, None)
                if edit is None:
                    problems.append(f"{name}!{column}{row}: undocumented difference {before!r} -> {after!r}")
                    continue
                want_before, want_after, ref = edit
                if isinstance(want_before, (int, float)):
                    want_before = Decimal(want_before)
                if isinstance(want_after, (int, float)):
                    want_after = Decimal(want_after)
                if before != want_before or after != want_after:
                    problems.append(
                        f"{name}!{column}{row}: {before!r} -> {after!r}, "
                        f"documented {want_before!r} -> {want_after!r}"
                    )
    problems.extend(
        f"{sheet}!{edit[2]}: documented edit not visible in corrected workbook"
        for (sheet, column, row), edit in sorted(documented.items())
    )
    return problems


def phantom_declaration_edits(edits, original_sheets):
    """True when every non-Validation edit deletes a declaration of an absent sheet."""
    saw = False
    for edit in edits:
        if edit.get("sheet", "Validation") == "Validation":
            continue
        if edit.get("sheet") != "Datasets" or "row" not in edit or edit.get("after") is not None:
            return False
        before = edit.get("before") or {}
        filename = before.get("A")
        if not isinstance(filename, str) or filename in original_sheets:
            return False
        saw = True
    return saw


def library_assembly_edits(edits):
    """True when Library edits repair the reference table's frame itself.

    Adding or correcting a version/value supplies different reference input,
    while fixing the header row or removing a duplicate product declaration
    determines whether a unique library table can be assembled at all.
    """
    saw = False
    for edit in edits:
        if edit.get("sheet", "Validation") != "Library":
            return False
        if edit.get("cell") in ("A1", "B1"):
            saw = True
            continue
        if "row" in edit and edit.get("before") is not None and edit.get("after") is None:
            saw = True
            continue
        return False
    return saw


def workbook_effect(original_sheets, corrected_sheets, edits):
    """Strict-comparison effect documented for a corrected workbook."""
    changed = sorted(name for name in {*original_sheets, *corrected_sheets}
                     if original_sheets.get(name) != corrected_sheets.get(name))
    if any(name != "Validation" for name in changed):
        if phantom_declaration_edits(edits, original_sheets) or library_assembly_edits(edits):
            return "assembly"
        return "input"
    return "annotation"


def main():
    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"), parse_float=Decimal)
    for entry in manifest.get("files", []):
        if entry.get("kind") != "workbook" or entry.get("remove"):
            continue
        path = entry["path"]
        source = ROOT / path
        if not source.is_file():
            raise ValueError(f"{path}: original workbook not found: {source}")
        original_sheets = workbook(source)
        by_sheet = {}
        for edit in entry["edits"]:
            by_sheet.setdefault(edit.get("sheet", "Validation"), []).append(edit)
        with ZipFile(source) as archive:
            members = sheet_members(archive)
            strings = []
            if "xl/sharedStrings.xml" in archive.namelist():
                shared = ET.fromstring(archive.read("xl/sharedStrings.xml"))
                strings = ["".join(item.itertext()) for item in shared.findall(f"{{{MAIN}}}si")]
            replacements = {}
            for sheet_name, edits in by_sheet.items():
                if sheet_name not in members:
                    raise ValueError(f"{path}: sheet {sheet_name} not found in workbook")
                member = members[sheet_name]
                replacements[member] = apply_edits(archive.read(member), edits, strings)
        target = MANIFEST.parent / entry["replacement"]
        target.parent.mkdir(parents=True, exist_ok=True)
        if target.exists():
            target.unlink()
        rewrite_archive(source, target, replacements)
        problems = verify(original_sheets, workbook(target), entry["edits"])
        if problems:
            target.unlink()
            raise ValueError(f"{path}: verification failed: {'; '.join(problems)}")
        print(f"{path}: wrote {target}")
    print(f"checked {MANIFEST}")


if __name__ == "__main__":
    main()

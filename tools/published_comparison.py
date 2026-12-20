"""Compare authored expectations and saved upstream results independently."""

import json
import re
from datetime import date
from decimal import Decimal, InvalidOperation


EXCEL_NUMBER = re.compile(r"-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?")


def comparison(status, checked=(), differences=(), reason=None):
    return {
        "status": status, "checked": list(checked),
        "differences": list(differences), "reason": reason,
    }


def values_of(values):
    return {
        key: item["value"] if isinstance(item, dict) and "value" in item else item
        for key, item in values.items()
    }


def findings(result):
    for table in result.get("reports", []):
        name = table["file_name"]
        for item in table["findings"]:
            values = values_of(item.get("values", {}))
            if "row_number" in item:
                if "variable_name" in item:
                    values = {"variable_name": item["variable_name"], **values}
                yield {"table": name, "level": "record", "row": item["row_number"], "values": values}
            elif "key" in item:
                keys = values_of(item["key"])
                yield {"table": name, "level": "group", "key": keys, "values": keys}
            elif "variable_findings" in item:
                for variable in item["variable_findings"]:
                    yield {
                        "table": name, "level": "dataset",
                        "variable_position": variable["variable_order_number"],
                        "values": {"variable_name": variable["variable_name"],
                                   **values_of(variable["values"])},
                    }
            elif "variable_order_number" in item:
                yield {
                    "table": name, "level": "variable",
                    "variable_position": item["variable_order_number"],
                    "values": {"variable_name": item["variable_name"], **values},
                }
            else:
                yield {"table": name, "level": "dataset", "values": values}
    study = result.get("study", {}).get("finding")
    if study is not None:
        yield {"level": "study", "values": values_of(study["values"])}
    for item in result.get("define_presence", {}).get("findings", []):
        yield {"level": "define_dataset", "values": values_of(item["values"])}


def cell_annotation_rows(rows, headers, row_maps, worksheet_rows):
    """Use the Record coordinate for the paired column-name annotation."""
    candidates = {}
    for number, row in rows.items():
        if number == 1:
            continue
        group = row.get(headers["Error group"])
        table = row.get(headers["Sheet"])
        if group not in (None, "") and table in row_maps:
            candidates.setdefault((table, group), []).append((number, row))

    coordinates = {}
    for (table, _), notes in candidates.items():
        if len(notes) != 2:
            continue
        by_role = {(str(row.get(headers["Error level"])).strip().lower(),
                    row.get(headers["Variable"])): (number, row) for number, row in notes}
        column_note = by_role.get(("variable", "variable_name"))
        cell_note = by_role.get(("record", "variable_value"))
        if column_note is None or cell_note is None:
            continue
        number, note = column_note
        _, cell = cell_note
        position = cell.get(headers["Row num"])
        if position not in row_maps[table] or note.get(headers["Row num"]) not in (1, position):
            continue
        field, value = note.get(headers["Error value"]), cell.get(headers["Error value"])
        if not isinstance(field, str) or not field or value in (None, "", "[ABSENT]", "[PRESENT]"):
            continue
        sheet = worksheet_rows.get(table, {})
        columns = [col for col, label in sheet.get(1, {}).items() if label == field]
        if len(columns) != 1:
            continue
        column, = columns
        raw = sheet.get(position, {}).get(column)
        declared = sheet.get(3, {}).get(column)
        if (raw not in (None, "") and
                ((declared == "Char" and equal(value, str(raw))) or
                 (declared == "Num" and type(raw) is Decimal and equal(value, raw)))):
            coordinates[number] = position
    return coordinates


def _record_schema_coordinates(rows, headers, row_maps, worksheet_rows):
    """Attach absence notes to the group's independently resolved physical row."""
    def fields(row):
        return (row.get(headers["Sheet"]), row.get(headers["Error group"]),
                str(row.get(headers["Error level"])).strip().lower(), row.get(headers["Row num"]),
                row.get(headers["Variable"]), row.get(headers["Error value"]))

    anchors, schema_only = {}, {}
    for number, row in rows.items():
        table, group, level, position, variable, value = fields(row)
        if level == "record" and table in row_maps and position in row_maps[table]:
            anchors.setdefault((table, group), set()).add(position)
        if number != 1:
            schema_only.setdefault((table, group), []).append((number, level, position, variable, value))
    coordinates = {}
    for number, row in rows.items():
        table, group, level, position, variable, value = fields(row)
        candidates = anchors.get((table, group), ())
        if (len(candidates) != 1 or value not in ("[ABSENT]", "Not in dataset")
                or not isinstance(variable, str) or not variable
                or variable.startswith("$") or variable in worksheet_rows[table][1].values()):
            continue
        anchor, = candidates
        if value == "Not in dataset" and position != anchor:
            continue
        if ((level in ("variable", "dataset") and position in (None, "", "N/A", 1, anchor))
                or (level == "record" and position in (None, "", "N/A"))):
            coordinates[number] = anchor
    for (table, group), notes in schema_only.items():
        if not group or table not in row_maps or table not in worksheet_rows:
            continue
        columns = worksheet_rows[table].get(1, {}).values()
        positions = {note[2] for note in notes}
        if (len(positions) == 1 and all(position in row_maps[table] for position in positions)
                and any(value == "[PRESENT]" for _, _, _, _, value in notes)
                and all(level == "variable" and isinstance(variable, str) and not variable.startswith("$")
                        and ((value == "[PRESENT]" and variable in columns)
                             or (value in ("[ABSENT]", "Not in dataset") and variable not in columns))
                        for _, level, _, variable, value in notes)):
            coordinates.update((number, position) for number, _, position, _, _ in notes)
    return coordinates


def validation_groups(rows, row_maps, worksheet_rows=None, *, record_schema=False, split_record_groups=False):
    if not rows:
        return [], [], False
    headers = {text: col for col, text in rows.get(1, {}).items()}
    expected_headers = {"Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"}
    if not expected_headers <= headers.keys():
        return [], ["Validation headers are missing or unrecognized"], False
    cell_rows = cell_annotation_rows(rows, headers, row_maps, worksheet_rows) if worksheet_rows else {}
    if record_schema and worksheet_rows:
        cell_rows.update(_record_schema_coordinates(rows, headers, row_maps, worksheet_rows))
    groups, issues = {}, []
    partial = False
    for number, row in sorted(rows.items()):
        if number == 1:
            continue
        group, table, level, position, variable, value = (
            row.get(headers[label])
            for label in ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value")
        )
        if all(item in (None, "") for item in (group, table, level, position, variable, value)):
            continue
        level = str(level).strip().lower()
        if number in cell_rows:
            level, position = "record", cell_rows[number]
        if group in (None, "") or level not in {"dataset", "record", "variable", "group", "study"}:
            issues.append(f"Validation row {number}: unknown finding group or level")
            continue
        location = {"level": level}
        if level != "study":
            if table not in row_maps:
                issues.append(f"Validation row {number}: unknown dataset {table!r}")
                continue
            location["table"] = table
        if isinstance(position, Decimal) and position == int(position):
            position = int(position)
        if level == "record":
            if type(position) is int and position in row_maps[table]:
                location["row"] = row_maps[table].index(position) + 1
            else:
                partial = True
                if position not in (None, "", "N/A"):
                    issues.append(f"Validation row {number}: cannot resolve worksheet row {position!r}")
        elif type(position) is int:
            if level in ("dataset", "variable"):
                location["variable_position"] = position
            else:
                partial = True
        group_id = (table, group)
        if split_record_groups and level == "record" and "row" in location:
            group_id = (*group_id, location["row"])
            location["error_group"] = group
        cell = groups.setdefault(group_id, {**location, "validation_rows": [], "values": {}})
        if any(cell.get(key) != val for key, val in location.items()):
            issues.append(f"Validation row {number}: inconsistent locations in error group {group}")
        cell["validation_rows"].append(number)
        if isinstance(variable, str) and variable and (
            value is not None or (record_schema and "row" in location)
        ):
            if variable in cell["values"] and cell["values"][variable] != value:
                issues.append(f"Validation row {number}: conflicting values for {variable}")
            cell["values"][variable] = value
        else:
            partial = True
    return list(groups.values()), issues, partial


def equal(a, b):
    if isinstance(a, bool) or isinstance(b, bool):
        return type(a) is type(b) and a == b
    if isinstance(a, list) and isinstance(b, list):
        return len(a) == len(b) and all(equal(i, j) for i, j in zip(a, b))
    if isinstance(a, (Decimal, int, float)) and isinstance(b, (Decimal, int, float)):
        return Decimal(str(a)) == Decimal(str(b))
    return type(a) is type(b) and a == b


def source_number_agrees(item, name, expected, actual, worksheet_rows, row_maps):
    """Verify a representation difference against the annotated source cell."""
    if item["level"] != "record" or "row" not in item or name.startswith("$"):
        return False
    table = item["table"]
    sheet = worksheet_rows.get(table)
    if not sheet:
        return False
    columns = [column for column, label in sheet.get(1, {}).items() if label == name]
    if len(columns) != 1:
        return False
    column, = columns
    row_number = row_maps[table][item["row"] - 1]
    source = sheet.get(row_number, {}).get(column)
    if type(source) not in (str, Decimal) or not EXCEL_NUMBER.fullmatch(str(source)):
        return False
    declared = sheet.get(3, {}).get(column)
    if declared == "Char" and type(expected) is Decimal and type(actual) is str:
        return actual == str(source) and (
            expected == source if type(source) is Decimal else str(expected) == source
        )
    if declared == "Num" and type(expected) is str and type(actual) in (int, float, Decimal):
        try:
            expected_number = Decimal(expected)
        except InvalidOperation:
            return False
        return expected == str(source) and (
            equal(expected_number, actual)
            or (type(actual) is float and float(expected) == actual)
        )
    if (declared == "Num" and type(expected) is Decimal and type(source) is Decimal
            and type(actual) is float):
        # The worksheet stores the author's decimal text exactly, while the
        # Num column is binary64 once assembled.  Verify the annotation is
        # the source text and independently account for that conversion.
        return expected == source and float(source) == actual
    return False


def matching(expected, observed, *, worksheet_columns=None, source_value_check=None,
             unprojected_value_check=None):
    """Pair findings one-to-one without losing repeated or partially specified findings."""
    def value_agrees(item, name, value, actual):
        if worksheet_columns is not None and value == "[ABSENT]":
            columns = worksheet_columns.get(item.get("table"))
            # This is an authored schema assertion, not a literal cell
            # value. The observed finding must report that absence too.
            return columns is not None and name not in columns and actual == "Not in dataset"
        return equal(value, actual) or (
            source_value_check is not None and source_value_check(item, name, value, actual)
        )

    def agrees(left, right):
        return (
            all(key in right and equal(value, right[key])
                for key, value in left.items() if key not in ("values", "validation_rows"))
            and all(
                value_agrees(left, key, value, right["values"][key])
                if key in right["values"] else
                unprojected_value_check is not None and unprojected_value_check(left, key, value)
                for key, value in left["values"].items()
            )
        )

    options = [[j for j, right in enumerate(observed) if agrees(left, right)] for left in expected]
    owners = assign_one_to_one(options)
    expected_misses = set(range(len(expected))) - set(owners.values())
    actual_misses = set(range(len(observed))) - owners.keys()
    return [expected[i] for i in sorted(expected_misses)], [observed[i] for i in sorted(actual_misses)]


def json_list_agrees(name, annotation, actual):
    if not (name.startswith("$") and isinstance(annotation, str) and isinstance(actual, list)):
        return False
    if not annotation.lstrip().startswith("["):
        return False
    try:
        decoded = json.loads(annotation)
    except (ValueError, RecursionError):
        return False
    return (
        isinstance(decoded, list)
        and all(type(item) is str and item != "..." for item in decoded)
        and equal(decoded, actual)
    )


def unprojected_cell_agrees(item, name, value, worksheet_rows, row_maps, authored_outputs):
    if item["level"] != "record" or "row" not in item or value in ("[ABSENT]", "[PRESENT]", ""):
        return False
    if not re.fullmatch(r"[A-Z][A-Z0-9_]*", name):
        return False
    # Keep aliases and derived output names conservative; never excuse an omitted requested output.
    if any(output == name or (output.startswith("--") and name.endswith(output[2:]))
           or output.rsplit(".", 1)[-1] == name for output in authored_outputs):
        return False
    table = item["table"]
    sheet = worksheet_rows.get(table, {})
    columns = [col for col, label in sheet.get(1, {}).items() if label == name]
    if len(columns) != 1:
        return False
    column, = columns
    raw = sheet.get(row_maps[table][item["row"] - 1], {}).get(column)
    if raw in (None, ""):
        return False
    declared = sheet.get(3, {}).get(column)
    if declared == "Char":
        cell = str(raw)
    elif declared == "Num":
        try:
            cell = Decimal(raw)
        except InvalidOperation:
            return False
    else:
        return False
    return equal(value, cell) or source_number_agrees(
        item, name, value, cell, worksheet_rows, row_maps
    )


def assign_one_to_one(options):
    owners = {}

    def assign(index, seen):
        for value in options[index]:
            if value in seen:
                continue
            seen.add(value)
            if value not in owners or assign(owners[value], seen):
                owners[value] = index
                return True
        return False

    for i in sorted(range(len(options)), key=lambda i: len(options[i])):
        assign(i, set())
    return owners


def counterpart_column(name, domain):
    if "." not in name:
        return name
    prefix, column = name.split(".", 1)
    if domain and prefix == domain:
        return column
    if domain and prefix == "RELREC" and column.startswith(("**", "__")):
        return domain + column[2:]
    return None


def matched_record_annotations_agree(expected, actual, record, validation, worksheet_rows, row_maps,
                                     worksheet_columns):
    """An Excel error group can annotate both physical rows of one finding."""
    origins = record.get("match_origins")
    reports = record["result"].get("reports", [])
    datasets = record.get("datasets", [])
    if not origins or worksheet_rows is None or len(reports) != len(datasets):
        return False
    if any(item["level"] != "record" or "row" not in item for item in expected + actual):
        return False
    group_col = next(col for col, label in validation[1].items() if label == "Error group")
    groups = {}
    for item in expected:
        group = validation[item["validation_rows"][0]][group_col]
        groups.setdefault(group, []).append(item)
    if (len(groups) != len(actual)
            or any(len(group) not in (1, 2) for group in groups.values())
            or not any(len(group) == 2 for group in groups.values())):
        return False
    origin_by_finding = {
        (target, index): (source, row) for target, index, source, row in origins
    }
    pairs = [
        origin_by_finding.get((target, index))
        for target, report in enumerate(reports)
        for index in range(len(report["findings"]))
    ]
    if len(pairs) != len(actual):
        return False

    def compare_target(note, finding, pair):
        if note["row"] != finding["row"]:
            return False
        columns = worksheet_columns
        if pair and columns is not None:
            # A qualified RELREC output annotated [ABSENT] is absent
            # from the actual matched table, not from the target.
            source, _ = pair
            domain = datasets[source].get("domain")
            counterpart = columns.get(reports[source]["file_name"], ())
            target_columns = set(columns.get(note["table"], ()))
            for name, value in note["values"].items():
                if value == "[ABSENT]" and name.startswith("RELREC."):
                    physical = counterpart_column(name, domain)
                    if physical is None or physical in counterpart:
                        target_columns.add(name)
            columns = {**columns, note["table"]: target_columns}
        missing, extra = matching(
            [note], [finding], worksheet_columns=columns,
            source_value_check=lambda item, name, value, observed: source_number_agrees(
                item, name, value, observed, worksheet_rows, row_maps
            ),
        )
        return not missing and not extra

    def compare_source(note, finding, pair):
        if not pair:
            return False
        source_index, source_row = pair
        table = reports[source_index]["file_name"]
        if (note["table"], note["row"]) != (table, source_row):
            return False
        rows = row_maps.get(table, ())
        if not 1 <= source_row <= len(rows):
            return False
        sheet = worksheet_rows.get(table, {})
        domain = datasets[source_index].get("domain")
        cells = sheet.get(rows[source_row - 1], {})
        if not note["values"]:
            # Blank Error value cells are unspecified. Still check that
            # they name a reported column from the actual counterpart row.
            headers = {label: col for col, label in validation[1].items()}
            for index in note["validation_rows"]:
                name = validation[index].get(headers["Variable"])
                if not isinstance(name, str) or name not in finding["values"]:
                    return False
                physical = counterpart_column(name, domain)
                columns = [col for col, label in sheet.get(1, {}).items() if label == physical]
                if len(columns) != 1 or sheet.get(3, {}).get(columns[0]) != "Char":
                    return False
                raw = cells.get(columns[0])
                if raw not in (None, "") or not equal(raw, finding["values"][name]):
                    return False
            return True
        for name, expected in note["values"].items():
            if name.startswith("$") or name not in finding["values"]:
                return False
            physical = counterpart_column(name, domain)
            if not physical:
                return False
            columns = [col for col, label in sheet.get(1, {}).items() if label == physical]
            actual_value = finding["values"][name]
            if expected == "[ABSENT]":
                if columns or actual_value != "Not in dataset":
                    return False
                continue
            if len(columns) != 1:
                return False
            column, = columns
            declared = sheet.get(3, {}).get(column)
            raw = cells.get(column)
            if declared == "Char":
                source_value = None if raw is None else str(raw)
            elif declared == "Num":
                try:
                    source_value = None if raw in (None, "") else Decimal(raw)
                except InvalidOperation:
                    return False
            else:
                return False
            if not equal(source_value, actual_value):
                return False
            if not equal(expected, actual_value) and not source_number_agrees(
                note, physical, expected, actual_value, worksheet_rows, row_maps
            ):
                return False
        return True

    options = []
    for group in groups.values():
        candidates = []
        for index, (finding, pair) in enumerate(zip(actual, pairs, strict=True)):
            target = next((note for note in group if note["table"] == finding["table"]), None)
            if target is None or not compare_target(target, finding, pair):
                continue
            if any(note is not target and not compare_source(note, finding, pair) for note in group):
                continue
            candidates.append(index)
        options.append(candidates)
    return len(assign_one_to_one(options)) == len(actual)


def operation_annotations_agree(expected, actual, record, validation, sheets, row_maps,
                                columns, operations):
    """Verify a cross-table operation output using the authored operation and original rows."""
    supported = {}
    operation_keys = {"id", "operator", "domain", "name"}
    for op in operations:
        if not operation_keys <= op.keys() or not all(isinstance(op[key], str) for key in operation_keys):
            continue
        if op.keys() == operation_keys and op["operator"] == "distinct":
            supported[op["id"]] = op
        elif (op.keys() == operation_keys | {"group"} and op["operator"] in ("min_date", "max_date")
                and isinstance(op["group"], list) and op["group"]
                and all(isinstance(key, str) for key in op["group"])
                and len(set(op["group"])) == len(op["group"])):
            supported[op["id"]] = op
    if not supported:
        return False
    if any("row" not in item for item in expected + actual):
        return False
    group_col = next(col for col, label in validation[1].items() if label == "Error group")
    groups = {}
    for item in expected:
        group = validation[item["validation_rows"][0]][group_col]
        groups.setdefault(group, []).append(item)
    if (len(groups) != len(actual) or any(len(group) not in (1, 2) for group in groups.values())
            or not any(len(group) == 2 for group in groups.values())):
        return False

    def text_columns(table, names):
        sheet = sheets.get(table, {})
        resolved = []
        for name in names:
            ids = [col for col, label in sheet.get(1, {}).items() if label == name]
            if len(ids) != 1 or sheet.get(3, {}).get(ids[0]) != "Char":
                return None
            resolved.append(ids[0])
        return resolved

    def physical_row(item):
        return sheets[item["table"]][row_maps[item["table"]][item["row"] - 1]]

    def date_prefix(text):
        if not isinstance(text, str):
            return None
        prefix = re.split("[T ]", text, maxsplit=1)[0]
        if re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", prefix):
            try:
                return date.fromisoformat(prefix)
            except ValueError:
                pass
        return None

    def agrees(note, target, finding):
        source = note["table"]
        for name, value in note["values"].items():
            op = supported.get(name)
            if op is None or name not in finding["values"]:
                return False
            sources = [d["file"] for d in record.get("datasets", []) if d.get("domain") == op["domain"]]
            if sources != [source]:
                return False
            if op["operator"] == "distinct":
                field = text_columns(source, [op["name"]])
                if field is None or not isinstance(value, str) or not value:
                    return False
                col, = field
                vals = [sheets[source][row].get(col) for row in row_maps[source]]
                if (physical_row(note).get(col) != value
                        or any(cell is not None and not isinstance(cell, str) for cell in vals)
                        or not equal(finding["values"][name], sorted({cell for cell in vals if cell is not None}))):
                    return False
                continue
            source_cols = text_columns(source, [*op["group"], op["name"]])
            target_cols = text_columns(target["table"], op["group"])
            if source_cols is None or target_cols is None:
                return False
            *source_keys, date_col = source_cols
            key = tuple(physical_row(target).get(col) for col in target_cols)
            if any(not isinstance(cell, str) or not cell for cell in key):
                return False
            annotated = physical_row(note)
            if tuple(annotated.get(col) for col in source_keys) != key:
                return False
            selected = (
                date_prefix(row.get(date_col))
                for i in row_maps[source] for row in [sheets[source][i]]
                if tuple(row.get(col) for col in source_keys) == key
            )
            extremum = min if op["operator"] == "min_date" else max
            actual_date = extremum((cell for cell in selected if cell is not None), default=None)
            if (actual_date is None or date_prefix(annotated.get(date_col)) != actual_date
                    or not equal(value, actual_date.isoformat())
                    or not equal(finding["values"][name], value)):
                return False
        return bool(note["values"])

    options = []
    for group in groups.values():
        candidates = []
        annotated_names = {name for item in group for name in item["values"]}
        for index, finding in enumerate(actual):
            target = next((note for note in group if note["table"] == finding["table"]), None)
            if target is None or finding["values"].keys() != annotated_names:
                continue
            if any(matching([target], [finding], worksheet_columns=columns)):
                continue
            if all(note is target or agrees(note, target, finding) for note in group):
                candidates.append(index)
        options.append(candidates)
    return len(assign_one_to_one(options)) == len(actual)


def scalar_text_projection_agrees(item, column, value, observed, worksheet_rows, row_maps):
    """Reconstruct a table-scalar column output from every original record."""
    table = item["table"]
    sheet = worksheet_rows.get(table, {})
    columns = [col for col, label in sheet.get(1, {}).items() if label == column]
    if len(columns) != 1 or sheet.get(3, {}).get(columns[0]) != "Char":
        return False
    column_id, = columns
    by_value = {}
    for row, position in enumerate(row_maps.get(table, ()), 1):
        raw = sheet.get(position, {}).get(column_id)
        if raw not in (None, ""):
            if type(raw) is not str:
                return False
            by_value.setdefault(raw, []).append(row)
    if not isinstance(value, str) or value not in by_value:
        return False
    joined = ", ".join(text.replace("\\", "\\\\").replace(",", "\\,") for text in by_value)
    contributors = [{"value": text, "row_numbers": rows} for text, rows in by_value.items()]
    return equal(observed.get("value"), joined) and equal(observed.get("contributions"), contributors)


def dataset_schema_annotations_agree(expected, result, worksheet_columns, worksheet_rows=None, row_maps=None):
    """Check workbook column highlights without treating them as Variable findings."""
    if result.get("sensitivity") != "dataset" or worksheet_columns is None:
        return False
    reports = [table for table in result["reports"] if table["findings"]]
    by_name = {table["file_name"]: table for table in reports}
    if len(expected) != len(reports) or len(by_name) != len(reports):
        return False
    if {item.get("table") for item in expected} != by_name.keys():
        return False

    for item in expected:
        header_note = item["level"] == "variable" and item.get("variable_position") == 1
        table_note = item["level"] == "dataset" and "variable_position" not in item
        if not (header_note or table_note):
            return False
        name = item["table"]
        report = by_name[name]
        columns = worksheet_columns.get(name)
        if columns is None or report["outcome"] != "fail" or len(report["findings"]) != 1:
            return False
        finding, = report["findings"]
        if finding.get("failing_row_numbers") != []:
            return False
        outputs = finding["values"]
        observed = values_of(outputs)
        if table_note and observed.keys() != item["values"].keys():
            return False
        schema_marker = False
        for column, value in item["values"].items():
            if column not in observed:
                return False
            actual = observed[column]
            if value in ("[PRESENT]", "[ABSENT]"):
                schema_marker = True
            if value == "[PRESENT]":
                agrees = column in columns and actual != "Not in dataset"
            elif value in ("[ABSENT]", "Not in dataset"):
                agrees = column not in columns and actual == "Not in dataset"
            elif table_note and worksheet_rows is not None and column in columns:
                entry = outputs[column]
                agrees = isinstance(entry, dict) and scalar_text_projection_agrees(
                    item, column, value, entry, worksheet_rows, row_maps
                )
            else:
                agrees = equal(value, actual)
            if not agrees:
                return False
        if not schema_marker:
            return False
    return True


def group_record_annotations_agree(expected, result, worksheet_columns):
    """Compare record highlights to group contributors, not to the group count."""
    if result.get("sensitivity") != "group":
        return False
    if any("row" not in item for item in expected):
        return False
    contributors = []
    for report in result["reports"]:
        if report["findings"] and report["outcome"] != "fail":
            return False
        for group in report["findings"]:
            if not group.get("contributors") or group.get("variable_contributors"):
                return False
            keys = values_of(group["key"])
            for record in group["contributors"]:
                values = values_of(record["values"])
                if any(name in values and not equal(value, values[name]) for name, value in keys.items()):
                    return False
                if "variable_name" in record:
                    values = {"variable_name": record["variable_name"], **values}
                contributors.append({
                    "table": report["file_name"], "level": "record",
                    "row": record["row_number"], "values": {**keys, **values},
                })
    notes = [{key: value for key, value in item.items() if key != "error_group"} for item in expected]
    missing, extra = matching(notes, contributors, worksheet_columns=worksheet_columns)
    return not missing and not extra


def assess(record, polarity, validation, row_maps, *, expected_skips=(), worksheet_columns=None,
           worksheet_rows=None, authored_outputs=None, authored_operations=None):
    if record["execution"] != "succeeded":
        return comparison("not_compared", reason="execution did not succeed")
    result = record["result"]
    expected, issues, partial = validation_groups(validation, row_maps, worksheet_rows)
    if issues and result.get("sensitivity") == "group":
        split_notes, split_issues, split_partial = validation_groups(
            validation, row_maps, worksheet_rows, split_record_groups=True,
        )
        if (not split_issues and not split_partial
                and group_record_annotations_agree(split_notes, result, worksheet_columns)):
            expected, issues, partial = split_notes, split_issues, split_partial
    actual = list(findings(result))
    evaluated = {table["file_name"]: table["outcome"] for table in result.get("reports", [])}
    for extension in ("study", "define_presence"):
        if extension in result:
            evaluated[extension] = result[extension]["outcome"]
    skips = {name for name, outcome in evaluated.items() if outcome == "skip"}
    row_skips = {
        table["file_name"] for table in result.get("reports", [])
        if table["outcome"] == "skip" and (table.get("diagnostic") or {}).get("code") == "row_skipped"
    }
    observed_failure = bool(actual) or "fail" in evaluated.values()
    if issues or (expected and polarity == "positive"):
        return comparison("needs_review", reason="; ".join(issues) or "positive case declares findings")
    if polarity not in ("positive", "negative") and not expected and not expected_skips:
        return comparison("no_independent_expectation")
    checked = ["finding_presence"] if polarity in ("positive", "negative") or expected else []
    if expected_skips:
        checked.append("expected_skips")
        if not set(expected_skips) <= row_skips:
            return comparison("different", checked, [
                {"field": "expected_skips", "expected": sorted(expected_skips), "actual": sorted(row_skips)},
            ])
    if evaluated and set(evaluated) == skips and skips != set(expected_skips):
        return comparison("needs_review", reason="all reports skipped without independent applicability evidence")
    if not evaluated:
        return comparison("needs_review", reason="no evaluation outcomes")
    if polarity in ("positive", "negative") and observed_failure != (polarity == "negative"):
        return comparison("different", checked, [
            {"field": "finding_presence", "expected": polarity == "negative", "actual": observed_failure},
        ])
    if not expected:
        return comparison(
            "confirmed" if set(evaluated) == skips == set(expected_skips) else "partial",
            checked, reason=None if set(evaluated) == skips else "only case polarity is known",
        )
    annotated_levels = {item["level"] for item in expected}
    actual_levels = {item["level"] for item in actual}
    scalar_schema_annotations = (
        not partial and annotated_levels == actual_levels == {"dataset"}
        and worksheet_rows is not None and worksheet_columns is not None
        and all("variable_position" not in item and "[ABSENT]" in item["values"].values()
                for item in expected)
        and all(finding.get("failing_row_numbers") == []
                for report in result.get("reports", []) for finding in report["findings"])
    )
    annotation_reason = None
    if (not partial and annotated_levels == {"variable"} and actual_levels == {"dataset"}
            and dataset_schema_annotations_agree(expected, result, worksheet_columns)):
        checked.extend(["finding_table", "finding_count", "schema_annotations", "annotated_values"])
        annotation_reason = "Worksheet column highlights agree with table-level findings"
    elif scalar_schema_annotations:
        if not dataset_schema_annotations_agree(expected, result, worksheet_columns, worksheet_rows, row_maps):
            return comparison("different", checked, [
                {"field": "findings", "expected": expected, "actual": actual},
            ], reason="Worksheet schema annotations or table-scalar projections do not agree")
        checked.extend(["finding_table", "finding_count", "schema_annotations", "scalar_projections"])
        annotation_reason = "Worksheet schema annotations and complete table-scalar projections agree"
    elif (not partial and annotated_levels == {"record"} and actual_levels == {"group"}
            and group_record_annotations_agree(expected, result, worksheet_columns)):
        checked.extend(["group_contributor_rows", "annotated_values"])
        annotation_reason = "Worksheet record annotations agree with group contributors"
    if annotation_reason:
        # These authored annotations cover the failing tables, not applicability elsewhere.
        out_of_scope = {
            table["file_name"] for table in result["reports"]
            if (table.get("diagnostic") or {}).get("code") == "out_of_scope"
        }
        if skips - set(expected_skips) - out_of_scope:
            return comparison("partial", checked, reason="some skip targets are not stated")
        return comparison("confirmed", checked, reason=annotation_reason)
    if annotated_levels != actual_levels and (
        (actual_levels & {"study", "group", "define_dataset"} and "dataset" in annotated_levels)
        or (annotated_levels == {"dataset"} and actual_levels == {"record"}
            and any("variable_position" in item for item in expected))
        or ("group" in actual_levels and "variable" in annotated_levels)
    ):
        return comparison("needs_review", checked, reason=(
            f"Validation granularity {sorted(annotated_levels)} is not directly comparable "
            f"to the engine's {sorted(actual_levels)}"
        ))
    checked.extend(["finding_count", "finding_level", "finding_location", "annotated_values"])
    missing, extra = matching(expected, actual, worksheet_columns=worksheet_columns)
    if (missing or extra) and worksheet_rows is not None:
        unmatched, unexpected = matching(
            expected, actual, worksheet_columns=worksheet_columns,
            source_value_check=lambda item, name, value, observed: source_number_agrees(
                item, name, value, observed, worksheet_rows, row_maps
            ),
        )
        if not unmatched and not unexpected:
            checked.append("source_cell_number_representation")
            missing, extra = [], []
    if (missing or extra) and annotated_levels == actual_levels == {"record"}:
        if matched_record_annotations_agree(
            expected, actual, record, validation, worksheet_rows, row_maps, worksheet_columns,
        ):
            checked.append("matched_record_origins")
            missing, extra = [], []
        elif (not partial and worksheet_rows is not None and authored_operations
              and operation_annotations_agree(expected, actual, record, validation, worksheet_rows,
                                              row_maps, worksheet_columns, authored_operations)):
            checked.append("operation_source_rows")
            missing, extra = [], []
    if missing or extra:
        def compare_value(item, name, value, observed):
            return json_list_agrees(name, value, observed) or (
                worksheet_rows is not None and source_number_agrees(
                    item, name, value, observed, worksheet_rows, row_maps
                )
            )

        unmatched, unexpected = matching(
            expected, actual, worksheet_columns=worksheet_columns, source_value_check=compare_value,
        )
        if not unmatched and not unexpected:
            checked.append("json_operation_list_annotation")
            missing, extra = [], []
        elif worksheet_rows is not None and authored_outputs is not None:
            unmatched, unexpected = matching(
                expected, actual, worksheet_columns=worksheet_columns, source_value_check=compare_value,
                unprojected_value_check=lambda item, name, value: unprojected_cell_agrees(
                    item, name, value, worksheet_rows, row_maps, authored_outputs
                ),
            )
            if not unmatched and not unexpected:
                checked.append("worksheet_evidence_not_projected")
                return comparison("partial", checked, reason=(
                    "Finding locations and worksheet evidence agree, but some annotations "
                    "are not requested in Outcome.Output Variables"
                ))
    if missing or extra:
        return comparison("different", checked, [
            {"field": "findings", "expected": missing, "actual": extra},
        ])
    if "matched_record_origins" in checked or "operation_source_rows" in checked:
        skips -= {
            table["file_name"] for table in result.get("reports", [])
            if (table.get("diagnostic") or {}).get("code") == "out_of_scope"
        }
    if skips - set(expected_skips):
        partial = True
    return comparison("partial" if partial else "confirmed", checked,
                      reason="some finding details or skip targets are not stated" if partial else None)


def upstream_comparison(record, path, *, upstream_invisible_skips=()):
    if not path.is_file():
        return comparison("no_record")
    try:
        upstream = json.loads(path.read_text(encoding="utf-8-sig"))
        tables = upstream["datasets"]
        if not isinstance(tables, list) or any(
            not isinstance(item, dict) or not isinstance(item.get("dataset"), str)
            or not isinstance(item.get("errors"), list) for item in tables
        ):
            raise ValueError("unrecognized datasets, dataset names, or errors")
    except (OSError, ValueError, KeyError, TypeError) as error:
        return comparison("not_comparable", reason=str(error))
    if record["execution"] != "succeeded":
        return comparison("not_compared", reason="execution did not succeed")
    result = record["result"]
    if not tables or len({table["dataset"] for table in tables}) != len(tables):
        return comparison("not_comparable", reason="no upstream tables or repeated table identities")
    if "study" in result or "define_presence" in result or result.get("sensitivity") == "group":
        if any(table.get("execution_status") not in ("success", "skipped") for table in tables):
            return comparison("not_comparable", reason="upstream reports an unknown execution status")
        expected, actual = any(table["errors"] for table in tables), any(findings(result))
        reason = "upstream does not preserve this result granularity"
        if expected != actual:
            return comparison("different", ["finding_presence"], [
                {"field": "finding_presence", "expected": expected, "actual": actual},
            ], reason)
        return comparison("matches", ["finding_presence"], reason=reason)
    reports = {table["file_name"]: table for table in result.get("reports", [])}
    expected, observed = [], list(findings(result))
    levels_by_table = {}
    for item in observed:
        levels_by_table.setdefault(item["table"], set()).add(item["level"])
    differences = []
    invisible = set(upstream_invisible_skips)
    invisible_matches = set()
    for table in tables:
        name = table["dataset"]
        actual = reports.get(name)
        status = table.get("execution_status")
        if status not in ("success", "skipped"):
            return comparison("not_comparable", reason=f"{name}: unsupported upstream status {status!r}")
        outcome = "skip" if status == "skipped" else ("fail" if table["errors"] else "pass")
        actual_outcome = actual["outcome"] if actual else None
        invisible_skip = (
            outcome == "pass" and actual_outcome == "skip" and name in invisible
            and (actual.get("diagnostic") or {}).get("code") == "row_skipped"
        )
        if invisible_skip:
            invisible_matches.add(name)
        elif actual_outcome != outcome:
            differences.append({
                "field": "outcome", "table": name, "expected": outcome, "actual": actual_outcome,
            })
        for finding in table["errors"]:
            if not isinstance(finding, dict) or not isinstance(finding.get("value"), dict):
                return comparison("not_comparable", reason=f"{name}: unrecognized upstream finding")
            item = {"table": name, "values": finding["value"]}
            if result.get("sensitivity") == "record" and type(finding.get("row")) is int:
                # A variable metadata check can declare Record sensitivity, but
                # its upstream row identifies a variable, not an input record.
                position = ("variable_position" if levels_by_table.get(name) == {"variable"}
                            and "variable_name" in item["values"] else "row")
                item[position] = finding["row"]
            expected.append(item)
    missing, extra = matching(expected, observed)
    if missing or extra:
        differences.append({"field": "findings", "expected": missing, "actual": extra})
    checked = ["upstream_table_outcomes", "findings", "comparable_rows_and_values"]
    if invisible_matches:
        checked.append("upstream_invisible_row_skips")
    return comparison("different" if differences else "matches", checked, differences)


def regex_numeric_text(value):
    """The decimal text a numeric cell contributes to a regex scan.

    Mirrors the engine contract: integers use exact decimal notation,
    finite floats use shortest positional decimal notation, zero is
    ``"0"`` in either sign, infinities use ``Infinity`` spellings, and
    null/NaN have no text (``None``).  Booleans are not numeric input.
    """
    if type(value) is int:
        return str(value)
    if type(value) is not float:
        return value if isinstance(value, str) else None
    if value != value:
        return None
    if value == float("inf"):
        return "Infinity"
    if value == float("-inf"):
        return "-Infinity"
    if value == 0.0:
        return "0"
    sign = "-" if value < 0 else ""
    text = repr(abs(value))
    if "e" in text:
        mantissa, _, exponent = text.partition("e")
        exponent = int(exponent)
    else:
        mantissa, exponent = text, 0
    digits = mantissa.replace(".", "")
    point = len(mantissa.split(".")[0]) + exponent
    if point <= 0:
        out = "0." + "0" * (-point) + digits
    elif point >= len(digits):
        out = digits + "0" * (point - len(digits))
    else:
        out = digits[:point] + "." + digits[point:]
    if "." in out:
        out = out.rstrip("0").rstrip(".")
    return sign + out

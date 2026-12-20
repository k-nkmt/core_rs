"""Independent expected projections for ordinary, unjoined Record findings."""

import re
from collections import Counter, defaultdict
from decimal import Decimal
from math import isfinite
from operator import eq, ge, lt, ne

from published_comparison import EXCEL_NUMBER, equal, regex_numeric_text, source_number_agrees, validation_groups
from published_inputs import dataset_rows, dataset_table


def _expand(name, domain):
    return domain + name[2:] if domain and isinstance(name, str) and name.startswith("--") else name


def adjacent_record_expectation(rule, sheets, validation, row_maps, metadata, applicable):
    if (rule.get("Rule Type") != "Record Data" or rule.get("Sensitivity") != "Record"
            or any(rule.get(key) for key in ("Operations", "Match Datasets", "Grouping_Variables"))):
        return None
    check = rule.get("Check")
    if not isinstance(check, dict) or check.keys() != {"all"}:
        return None
    leaves = check["all"]
    if not isinstance(leaves, list) or len(leaves) != 1 or not isinstance(leaves[0], dict):
        return None
    leaf, = leaves
    operands = ("name", "value", "within", "ordering")
    if (leaf.keys() != set(operands) | {"operator"}
            or leaf["operator"] != "does_not_have_next_corresponding_record"
            or any(not isinstance(leaf[key], str) for key in operands)):
        return None
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if not isinstance(outputs, list) or not all(isinstance(key, str) and key for key in outputs):
        return None
    notes, issues, partial = validation_groups(
        validation, row_maps, sheets, split_record_groups=True,
    )
    if issues or partial or not notes or any(
        "error_group" not in note or note["table"] not in applicable for note in notes
    ):
        return None
    groups = defaultdict(list)
    for note in notes:
        groups[note["table"], note["error_group"]].append(note)

    findings = {}
    checked = set()
    for filename in applicable:
        table = dataset_table(sheets, filename, None)
        domain = metadata[filename].get("domain")
        left, right, within, order = (_expand(leaf[key], domain) for key in operands)
        projected = [_expand(key, domain) for key in outputs]
        columns = set(projected) | {left, right, within, order}
        if (not table.num_rows or len(projected) != len(set(projected))
                or any(table.column_names.count(key) != 1 for key in columns)):
            return None
        rows = table.to_pylist()
        if any(row[key] is not None and not isinstance(row[key], str)
               for row in rows for key in (left, right, within, order)):
            return None
        partitions = defaultdict(list)
        for position, row in enumerate(rows, 1):
            partitions[row[within]].append(position)
        failures = {}
        for positions in partitions.values():
            def rank(position):
                value = rows[position - 1][order]
                return value is None, value

            ordered = sorted(positions, key=rank)
            for first, second in zip(ordered, ordered[1:]):
                value, next_value = rows[first - 1][left], rows[second - 1][right]
                if value is None or next_value is None or value != next_value:
                    failures[first] = second
        annotated = set()
        for key, group in groups.items():
            if key[0] != filename:
                continue
            locations = {note["row"] for note in group}
            pairs = [first for first, second in failures.items() if locations == {first, second}]
            if len(pairs) != 1 or pairs[0] in annotated:
                return None
            if any(not note["values"] or any(
                field not in rows[note["row"] - 1] or not equal(value, rows[note["row"] - 1][field])
                for field, value in note["values"].items()
            ) for note in group):
                return None
            annotated.add(pairs[0])
            checked.add(key)
        if annotated != failures.keys():
            return None
        if failures:
            findings[filename] = [{"row_number": pos, "values": {key: rows[pos - 1][key] for key in projected}}
                                  for pos in sorted(failures)]
    return findings if checked == groups.keys() else None


def unannotated_regex_expectation(rule, sheets, validation, row_maps, metadata, applicable):
    """Derive every source position for a simple unannotated ASCII string check."""
    if (rule.get("Rule Type") != "Record Data" or rule.get("Sensitivity") != "Record"
            or any(rule.get(key) for key in ("Operations", "Match Datasets", "Grouping_Variables"))
            or any(value not in (None, "") for row, cells in (validation or {}).items()
                   if row != 1 for value in cells.values())):
        return None
    check = rule.get("Check")
    if not isinstance(check, dict) or len(check) != 1:
        return None
    mode, leaves = next(iter(check.items()))
    if mode not in ("all", "any") or not isinstance(leaves, list) or len(leaves) != 1:
        return None
    leaf, = leaves
    if (not isinstance(leaf, dict) or leaf.keys() != {"name", "operator", "value"}
            or not isinstance(leaf["name"], str) or leaf["operator"] != "not_matches_regex"
            or not isinstance(leaf["value"], str)
            or not re.fullmatch(r"\^\[[A-Za-z0-9_-]+\]\[[A-Za-z0-9_-]+\]\{\d+,\d+\}\$", leaf["value"])
            or rule.get("Outcome", {}).get("Output Variables") != [leaf["name"]]):
        return None
    try:
        pattern = re.compile(leaf["value"], re.ASCII)
    except re.error:
        return None
    findings = {}
    for name in applicable:
        sheet = sheets[name]
        if not {1, 3} <= sheet.keys():
            return None
        columns, rows = dataset_rows(sheet)
        key = _expand(leaf["name"], metadata[name].get("domain"))
        matching = [column for column in columns if sheet[1][column] == key]
        if len(matching) != 1 or not rows or rows != row_maps.get(name):
            return None
        column, = matching
        if sheet[3].get(column) != "Char":
            return None
        for position, row in enumerate(rows, 1):
            value = sheet[row].get(column)
            if value is None:
                continue
            if not isinstance(value, str) or not value.isascii() or "\n" in value:
                return None
            if not pattern.fullmatch(value):
                findings.setdefault(name, []).append({"row_number": position, "values": {key: value}})
    return findings or None


def _has_absence_guard(check, key, domain, table, row):
    if not isinstance(check, dict):
        return False
    if check.get("operator") == "not_exists" and _expand(check.get("name", ""), domain) == key:
        return True
    for combiner in ("all", "any"):
        children = check.get(combiner, [])
        if not isinstance(children, list):
            continue
        if any(_has_absence_guard(child, key, domain, table, row) for child in children):
            return True
        if combiner == "any":
            non_empty = [_expand(leaf.get("name", ""), domain) for leaf in children
                         if isinstance(leaf, dict) and leaf.get("operator") == "non_empty"]
            if key in non_empty and any(
                table.column_names.count(sibling) == 1
                and table[sibling][row - 1].as_py() not in (None, "") for sibling in non_empty
            ):
                return True
    return False


def _aggregate(operation, target, row, domain, tables, metadata):
    # Only text keys and text maxima are needed for this independently
    # supported subset; do not guess how another operation resolves values.
    kind = operation.get("operator")
    group = operation.get("group", [])
    criteria = operation.get("filter", {})
    if (kind not in ("record_count", "max") or not isinstance(group, list)
            or not isinstance(criteria, dict) or any(not isinstance(key, str)
            or not isinstance(v, str) or not v or v.endswith(("%", "&"))
            for key, v in criteria.items())
            or set(operation) - {"operator", "domain", "group", "filter", "id", "name"}):
        return False, None
    source_domain = operation.get("domain", domain)
    sources = [name for name, item in metadata.items() if item.get("domain") == source_domain]
    if len(sources) != 1:
        return False, None
    source = tables[sources[0]]
    fields = [*group, *criteria]
    name = operation.get("name")
    if name:
        fields.append(name)
    if (any(not isinstance(field, str) or field.startswith(("--", "$"))
            or source.column_names.count(field) != 1 for field in fields)
            or any(target.column_names.count(field) != 1 for field in group)):
        return False, None
    key = tuple(target[field][row - 1].as_py() for field in group)
    if any(not isinstance(value, str) or not value for value in key):
        return False, None
    values = {field: source[field].to_pylist() for field in fields}
    rows = [index for index in range(source.num_rows)
            if tuple(values[field][index] for field in group) == key
            and all(values[field][index] == value for field, value in criteria.items())]
    if kind == "record_count":
        return True, len(rows)
    if not name:
        return False, None
    items = [values[name][index] for index in rows if values[name][index] is not None]
    if not all(isinstance(item, str) for item in items):
        return False, None
    return True, max(items, default=None)


def _count_check(check, available):
    if not isinstance(check, dict):
        return None
    for key, combine in (("all", all), ("any", any)):
        if set(check) == {key} and isinstance(check[key], list) and check[key]:
            children = [_count_check(child, available) for child in check[key]]
            if all(child is not None for child in children):
                return lambda row: combine(child(row) for child in children)
    name, op = check.get("name"), check.get("operator")
    if name not in available:
        return None
    if op == "empty" and set(check) == {"name", "operator"}:
        return lambda row: row[name] in (None, "")
    value = check.get("value")
    if (not name.startswith("$") and op in ("equal_to", "not_equal_to")
            and isinstance(value, str) and value
            and set(check) == {"name", "operator", "value", "value_is_literal"}
            and check["value_is_literal"] is True):
        compare = eq if op == "equal_to" else ne
        return lambda row: compare(row[name], value)
    if (name.startswith("$") and op in ("greater_than_or_equal_to", "less_than")
            and type(value) is int and set(check) == {"name", "operator", "value"}):
        compare = ge if op == "greater_than_or_equal_to" else lt
        return lambda row: compare(row[name], value)
    return None


def grouped_count_expectation(rule, sheets, validation, row_maps, metadata, applicable):
    """Resolve mixed target/source notes for local grouped counts with exact filters."""
    operations = rule.get("Operations")
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if (rule.get("Rule Type") != "Record Data" or rule.get("Match Datasets")
            or len(applicable) != 1 or not isinstance(operations, list) or not operations
            or not isinstance(outputs, list) or not all(isinstance(key, str) for key in outputs)):
        return None
    name, = applicable
    table = dataset_table(sheets, name, None)
    if len(set(table.column_names)) != len(table.column_names):
        return None
    records = [dict(zip(table.column_names, record))
               for record in zip(*(table[column].to_pylist() for column in table.column_names))]
    if not records:
        return None
    sources = {}
    for op in operations:
        if (not isinstance(op, dict) or op.keys() != {"operator", "group", "filter", "id"}
                or op["operator"] != "record_count" or not isinstance(op["id"], str)
                or not op["id"].startswith("$") or op["id"] in sources
                or not isinstance(op["group"], list) or not op["group"]
                or not isinstance(op["filter"], dict) or not op["filter"]
                or not all(isinstance(key, str) and key in table.column_names
                           for key in [*op["group"], *op["filter"]])
                or not all(isinstance(value, str) and not value.endswith(("&", "%"))
                           for value in op["filter"].values())):
            return None
        fields = op["group"]
        if any(row[key] is not None and type(row[key]) is not str for row in records for key in fields):
            return None
        keys = [tuple(row[key] for key in fields) for row in records]
        qualifying = {i for i, row in enumerate(records, 1)
                      if all(row[key] == value for key, value in op["filter"].items())}
        counts = Counter(keys[i - 1] for i in qualifying)
        for row, key in zip(records, keys):
            row[op["id"]] = counts[key]
        sources[op["id"]] = (keys, qualifying)
    if len(set(outputs)) != len(outputs) or not set(outputs) <= records[0].keys():
        return None
    predicate = _count_check(rule.get("Check"), records[0].keys())
    if predicate is None or not validation:
        return None
    failing = {i for i, row in enumerate(records, 1) if predicate(row)}
    header = {value: column for column, value in validation[1].items()}
    fields = ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value")
    if not set(fields) <= header.keys():
        return None
    positions = row_maps[name]
    groups = {}
    count_notes = {}
    for i, entry in validation.items():
        if i == 1:
            continue
        group, sheet, level, position, column, value = (entry.get(header[key]) for key in fields)
        if all(item in (None, "") for item in (group, sheet, level, position, column, value)):
            continue
        if group in (None, "") or sheet != name or column not in records[0]:
            return None
        level = str(level).strip().lower()
        if level == "dataset" and position in (None, "", "N/A") and column in sources:
            count_notes.setdefault(group, []).append((column, value))
            continue
        if level != "record" or position not in positions:
            return None
        row = positions.index(position) + 1
        cell = records[row - 1][column]
        note = {"level": "record", "row": row, "table": name}
        if not (equal(value, cell) or source_number_agrees(note, column, value, cell, sheets, row_maps)):
            return None
        groups.setdefault(group, set()).add(row)
    annotated = set()
    for rows in groups.values():
        targets = rows & failing
        if len(targets) != 1 or annotated & targets:
            return None
        target, = targets
        if any(not equal(value, records[target - 1][column])
               for column, value in count_notes.get(group, ())):
            return None
        if any(not any(i in qualifying and keys[i - 1] == keys[target - 1]
                       for keys, qualifying in sources.values()) for i in rows - targets):
            return None
        annotated.add(target)
    if not failing or failing != annotated or count_notes.keys() - groups.keys():
        return None
    return {name: [{"row_number": i, "values": {key: records[i - 1][key] for key in outputs}}
                   for i in sorted(failing)]}


def relationship_columns(names, columns):
    """Resolve the identifier and each comparison column present in the schema."""
    identifier, *comparison = names
    available = [name for name in comparison if name in columns]
    return [identifier, *available] if identifier in columns and available else None


def _unique_positions(check, table, domain):
    if not isinstance(check, dict) or check.keys() != {"all"} or not isinstance(check["all"], list):
        return None
    leaves = check["all"]
    if not all(isinstance(leaf, dict) and isinstance(leaf.get("name"), str) for leaf in leaves):
        return None
    unique = [leaf for leaf in leaves if leaf.get("operator") in ("is_not_unique_set", "is_not_unique_relationship")]
    if len(unique) != 1:
        return None
    leaf, = unique
    if leaf.keys() - {"name", "operator", "value"}:
        return None
    others = [item for item in leaves if item is not leaf]
    if any(item.keys() != {"name", "operator"} or item["operator"] != "not_exists" for item in others):
        return None
    left = _expand(leaf["name"], domain)
    tail = leaf.get("value", [])
    if isinstance(tail, str):
        tail = [tail]
    if not isinstance(tail, list) or any(not isinstance(key, str) or not key for key in tail):
        return None
    relationship = leaf["operator"] == "is_not_unique_relationship"
    if relationship and not tail:
        return None
    columns = [left, *(_expand(key, domain) for key in tail)]
    if relationship:
        columns = relationship_columns(columns, table.column_names)
    if not columns or not table.num_rows or any(table.column_names.count(key) != 1 for key in columns):
        return None
    if any(_expand(item["name"], domain) in table.column_names for item in others):
        return left, set()
    normalized = []
    for row in table.select(list(dict.fromkeys(columns))).to_pylist():
        values = tuple(row[key] for key in columns)
        if any(value is not None and (type(value) not in (str, int, float)
                                      or (type(value) is float and not isfinite(value))) for value in values):
            return None
        normalized.append(tuple(None if value == "" else value for value in values))
    if not relationship:
        counts = Counter(normalized)
        return left, {pos for pos, key in enumerate(normalized, 1) if counts[key] > 1}
    forward, reverse = defaultdict(set), defaultdict(set)
    for first, *rest in normalized:
        forward[first].add(tuple(rest))
        reverse[tuple(rest)].add(first)
    return left, {pos for pos, (first, *rest) in enumerate(normalized, 1)
                  if len(forward[first]) > 1 or len(reverse[tuple(rest)]) > 1}


def _resolve_uniqueness_notes(rule, notes, sheets, row_maps, metadata, applicable):
    """Use a variable note as row evidence only if the whole tuple check confirms it."""
    if not applicable or any(rule.get(key) for key in ("Operations", "Match Datasets", "Grouping_Variables")):
        return None
    expected, field_names = set(), {}
    for name in applicable:
        table = dataset_table(sheets, name, None)
        result = _unique_positions(rule["Check"], table, metadata[name].get("domain"))
        if result is None:
            return None
        field, positions = result
        field_names[name] = (field, table.column_names.index(field) + 1)
        expected.update((name, position) for position in positions)
    resolved = []
    for note in notes:
        name = note["table"]
        if note["level"] == "record" and "row" in note:
            resolved.append(note)
            continue
        if name not in field_names or note["level"] != "variable":
            return None
        field, column_position = field_names[name]
        position = note.get("variable_position")
        if (note["values"].keys() != {field} or position == column_position
                or position not in row_maps[name]):
            return None
        resolved.append({**note, "level": "record", "row": row_maps[name].index(position) + 1})
    return resolved if expected == {(note["table"], note["row"]) for note in resolved} else None


def _numeric_blank_annotation(annotated, original, note, key, sheets, row_maps):
    if annotated != "" or original is not None:
        return False
    sheet = sheets[note["table"]]
    column, = (column for column, value in sheet[1].items() if value == key)
    return (sheet[3].get(column) == "Num"
            and sheet[row_maps[note["table"]][note["row"] - 1]].get(column) in (None, ""))


def _excel_numeric_annotation(annotated, original, note, key, sheets, row_maps):
    if (type(annotated) is not Decimal or not annotated.is_finite()
            or annotated == annotated.to_integral_value() or not isinstance(original, str)
            or not EXCEL_NUMBER.fullmatch(original)):
        return False
    sheet = sheets[note["table"]]
    column, = (column for column, value in sheet[1].items() if value == key)
    raw = sheet[row_maps[note["table"]][note["row"] - 1]].get(column)
    numeric = float(annotated)
    return (type(raw) is str and raw == original and sheet[3].get(column) == "Char"
            and isfinite(numeric) and str(numeric) == raw)


def record_expectation(rule, sheets, validation, row_maps, metadata, *, record_schema=False,
                       applicable=None, split_record_groups=False):
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    operations = rule.get("Operations", [])
    if (rule.get("Rule Type") != "Record Data" or rule.get("Sensitivity") != "Record"
            or "Match Datasets" in rule
            or not isinstance(outputs, list)
            or not all(isinstance(name, str) and name for name in outputs)
            or not isinstance(operations, list) or not all(
                isinstance(op, dict) and op.get("operator") in (
                    "distinct", "study_domains", "get_countries", "record_count", "max"
                ) and isinstance(op.get("id"), str) for op in operations
            )):
        return None
    by_id = {op["id"]: op for op in operations}
    notes, issues, _ = validation_groups(
        validation, row_maps, sheets, record_schema=record_schema, split_record_groups=split_record_groups,
    )
    if issues or not notes:
        return None
    if any(note["level"] != "record" or "row" not in note for note in notes):
        notes = _resolve_uniqueness_notes(rule, notes, sheets, row_maps, metadata, applicable) if record_schema else None
        if not notes:
            return None
    if record_schema and any("[PRESENT]" in note["values"].values() for note in notes):
        if applicable is None:
            return None
        independent = record_check_outcomes(rule, sheets, row_maps, metadata, applicable)
        if independent is None or {
            (name, row) for name, rows in independent[1].items() for row in rows
        } != {(note["table"], note["row"]) for note in notes}:
            return None
    tables, findings, locations = {}, {}, set()
    if any(name.startswith("$") for name in outputs):
        tables = {name: dataset_table(sheets, name, None) for name in metadata}
    for note in notes:
        name, row = note["table"], note["row"]
        if name not in metadata or name not in sheets or (name, row) in locations:
            return None
        locations.add((name, row))
        if name not in tables:
            tables[name] = dataset_table(sheets, name, None)
        table = tables[name]
        domain = metadata[name].get("domain")
        expanded = [_expand(key, domain) for key in outputs]
        if len(set(expanded)) != len(expanded):
            return None
        absence_markers = ("[ABSENT]", "Not in dataset") if record_schema else ("[ABSENT]",)
        absent = {key for key, value in note["values"].items()
                  if value in absence_markers and key not in table.column_names}
        values = {}
        for key in expanded:
            if key in by_id:
                verified, value = _aggregate(by_id[key], table, row, domain, tables, metadata)
                if not verified:
                    return None
                values[key] = value
            elif table.column_names.count(key) == 1:
                values[key] = table[key][row - 1].as_py()
            elif not key.startswith("$"):
                values[key] = "Not in dataset"
            else:
                return None
        for key, annotated in note["values"].items():
            if key in absent:
                continue
            if key in by_id:
                if key not in values or not equal(annotated, values[key]):
                    return None
                continue
            if table.column_names.count(key) != 1:
                return None
            original = table[key][row - 1].as_py()
            if record_schema and annotated == "[PRESENT]":
                continue
            if record_schema and (annotated in (None, "[ABSENT]") or _numeric_blank_annotation(
                annotated, original, note, key, sheets, row_maps,
            )):
                # A coordinate and the actual worksheet cell establish the
                # typed empty value; the marker does not replace that value.
                if original not in (None, ""):
                    return None
                continue
            if not (equal(annotated, original)
                    or source_number_agrees(note, key, annotated, original, sheets, row_maps)
                    or (record_schema and _excel_numeric_annotation(
                        annotated, original, note, key, sheets, row_maps,
                    ))):
                return None
        findings.setdefault(name, []).append({"row_number": row, "values": values})
    return findings


def _record_predicate(check, domain, cells, guards=frozenset()):
    if not isinstance(check, dict):
        return None
    if len(check) == 1:
        mode, children = next(iter(check.items()))
        if mode not in ("all", "any") or not isinstance(children, list) or not children:
            return None
        guard = "exists" if mode == "all" else "not_exists"
        local_guards = {
            _expand(leaf["name"], domain)
            for leaf in children if isinstance(leaf, dict) and set(leaf) == {"name", "operator"}
            and leaf["operator"] == guard and isinstance(leaf["name"], str)
        } - cells.keys()
        alternative_guards = {}
        if mode == "any" and all(
                isinstance(child, dict) and set(child) == {"all"}
                and isinstance(child["all"], list) for child in children):
            # A typed `any` of `all` alternatives can explicitly handle an
            # absent column with `not_exists` in a sibling conjunction:
            # within an alternative of direct comparisons and presence
            # tests whose missing inputs are all handled that way, leaves
            # reading those columns cannot contribute a violation — they
            # fold to pass through the same guard mechanism instead of
            # skipping.  Unhandled missing inputs still skip.
            handled = {
                _expand(leaf["name"], domain)
                for child in children for leaf in child["all"]
                if isinstance(leaf, dict) and set(leaf) == {"name", "operator"}
                and leaf["operator"] == "not_exists" and isinstance(leaf.get("name"), str)
            } - cells.keys()
            if handled:
                for index, child in enumerate(children):
                    leaves = child["all"]
                    if not leaves or not all(
                            isinstance(leaf, dict) and isinstance(leaf.get("name"), str)
                            and isinstance(leaf.get("operator"), str)
                            and set(leaf) <= {"name", "operator", "value", "value_is_literal", "prefix"}
                            for leaf in leaves):
                        continue
                    missing = set()
                    for leaf in leaves:
                        column = _expand(leaf["name"], domain)
                        if column not in cells:
                            missing.add(column)
                        value = leaf.get("value")
                        if (isinstance(value, str) and value and not value.startswith("$")
                                and leaf.get("value_is_literal") is not True
                                and _expand(value, domain) not in cells):
                            missing.add(_expand(value, domain))
                    if missing and missing <= handled:
                        alternative_guards[index] = missing
        predicates = [
            _record_predicate(leaf, domain, cells,
                              guards | local_guards | alternative_guards.get(index, frozenset()))
            for index, leaf in enumerate(children)
        ]
        if any(predicate is None for predicate in predicates):
            return None

        def decide(row):
            outcomes = [predicate(row) for predicate in predicates]
            if mode == "any" and True in outcomes:
                return True
            if None in outcomes:
                return None
            return mode == "all" and all(outcomes)

        return decide
    if not isinstance(check.get("name"), str) or not isinstance(check.get("operator"), str):
        return None
    column, operator = _expand(check["name"], domain), check["operator"]
    if (check.keys() == {"name", "operator", "value", "value_is_literal"}
            and operator in ("equal_to", "not_equal_to")
            and check["value_is_literal"] is True and type(check["value"]) is str
            and check["value"]):
        if column not in cells:
            # A compared column absent from the dataset cannot decide its
            # rows — they are indeterminate unless a direct presence guard
            # already decided this group.
            return (lambda row: False) if column in guards else (lambda row: None)
        if all(value is None or type(value) is str for value in cells[column]):
            return lambda row: (cells[column][row] == check["value"]) == (operator == "equal_to")
        return None
    if (check.keys() == {"name", "operator", "value"}
            and operator in ("equal_to", "not_equal_to")
            and type(check["value"]) is str and check["value"]
            and not check["value"].startswith("$")):
        # A column-valued comparison operand: the reference column's own
        # cells compare per row, and an absent reference reads as absent
        # cells.  Absent or empty either side never holds for equal_to and
        # holds for not_equal_to unless both sides are absent.
        if column not in cells:
            return (lambda row: False) if column in guards else (lambda row: None)
        reference = cells.get(_expand(check["value"], domain))
        positive = operator == "equal_to"

        def column_compare(row):
            left = cells[column][row]
            right = reference[row] if reference is not None else None
            left_absent = left is None or left == ""
            right_absent = right is None or right == ""
            if left_absent or right_absent:
                return not positive and not (left_absent and right_absent)
            if isinstance(left, str) and isinstance(right, str):
                same = left == right
            elif (type(left) in (int, float) and not isinstance(left, bool)
                    and type(right) in (int, float) and not isinstance(right, bool)):
                same = left == right
            else:
                same = type(left) is type(right) and left == right
            return same if positive else not same

        return column_compare
    if (check.keys() - {"name", "operator", "value", "value_is_literal"} == set()
            and operator in ("is_contained_by", "is_not_contained_by")
            and isinstance(check.get("value"), list) and check["value"]
            and all(isinstance(item, str) for item in check["value"])):
        members = frozenset(check["value"])
        positive = operator == "is_contained_by"
        if column not in cells:
            return (lambda row: False) if column in guards else (lambda row: None)
        # Null, empty, and NaN cells pass positive membership and fail
        # negative membership; any other non-text cell beside string
        # members has no independently supported reading.
        for value in cells[column]:
            if value is None or isinstance(value, str):
                continue
            if type(value) in (int, float) and not isinstance(value, bool) and value != value:
                continue
            return None

        def membership_state(row):
            cell = cells[column][row]
            if cell is None or cell == "" or cell != cell:
                return not positive
            inside = cell in members
            return inside if positive else not inside

        return membership_state
    if (check.keys() == {"name", "operator", "value"}
            and operator in ("matches_regex", "not_matches_regex")
            and type(check["value"]) is str):
        if column not in cells:
            return lambda row: None
        try:
            pattern = re.compile(check["value"])
        except re.error:
            return None

        def regex_state(row):
            cell = regex_numeric_text(cells[column][row])
            if not isinstance(cell, str) or cell == "":
                return False
            matched = pattern.search(cell) is not None
            return matched if operator == "matches_regex" else not matched

        return regex_state
    if check.keys() != {"name", "operator"}:
        return None
    if column.startswith(("--", "$")) or operator not in ("exists", "not_exists", "empty", "non_empty"):
        return None
    if operator in ("exists", "not_exists"):
        return lambda row: (column in cells) == (operator == "exists")
    if column not in cells:
        # The matching direct presence guard already decides this group.
        return (lambda row: False) if column in guards else (lambda row: None)
    return lambda row: (cells[column][row] in (None, "")) == (operator == "empty")


def record_check_outcomes(rule, sheets, row_maps, metadata, applicable):
    """Derive outcomes for independently supported unmatched Record predicates."""
    if (rule.get("Rule Type") != "Record Data" or rule.get("Sensitivity") not in ("Record", "Dataset")
            or any(rule.get(key) for key in ("Operations", "Match Datasets", "Grouping_Variables"))):
        return None
    check = rule.get("Check")
    if not isinstance(check, dict) or not ({"all", "any"} & check.keys()):
        return None
    outcomes, positions = {}, {}
    for name in applicable:
        sheet = sheets[name]
        if name not in row_maps or not {1, 2, 3} <= sheet.keys():
            return None
        table = dataset_table(sheets, name, None)
        if not table.num_rows or len(set(table.column_names)) != len(table.column_names):
            continue  # this dataset abstains; the others still produce evidence
        cells = {field: table[field].to_pylist() for field in table.column_names}
        predicate = _record_predicate(check, metadata[name].get("domain"), cells)
        if predicate is None:
            continue  # an unsupported predicate abstains for this dataset alone
        states = [predicate(row) for row in range(table.num_rows)]
        failing = [row for row, state in enumerate(states, 1) if state is True]
        if failing:
            positions[name] = failing
        outcomes[name] = "fail" if failing else "skip" if None in states else "pass"
    return outcomes, positions

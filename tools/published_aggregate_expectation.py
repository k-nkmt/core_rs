"""Reconstruct aggregate reports from declared checks and workbook cells."""

import json
import operator
import re
from collections import defaultdict
from decimal import Decimal
from pathlib import Path
from xml.etree import ElementTree

from published_comparison import equal, source_number_agrees, validation_groups
from published_inputs import dataset_rows, dataset_table, declarations
from published_record_expectation import _expand, record_expectation
from published_row_eval import (
    _CT_PACKAGE_ID, _ct_selection, _library_documents, _rust_f64_display, check_rowspace_states,
    evaluate_operations, table_rowspace,
)


def _group_predicates(check):
    if not isinstance(check, dict) or len(check) != 1:
        return None
    for combiner in ("all", "any"):
        leaves = check.get(combiner)
        if isinstance(leaves, list) and leaves and all(isinstance(leaf, dict) for leaf in leaves):
            operators = [leaf.get("operator") for leaf in leaves]
            if operators in (["is_contained_by_case_insensitive"], ["has_not_equal_length"]) or (
                operators.count("is_inconsistent_across_dataset") == 1
                and all(op in ("non_empty", "is_inconsistent_across_dataset") for op in operators)
                and (combiner == "all" or len(leaves) == 1)
            ):
                return leaves
    return None


def _group_rows(leaves, table, domain):
    eligible = set(range(1, table.num_rows + 1))
    cells = {name: table[name].to_pylist() for name in table.column_names}
    if len(cells) != len(table.column_names):
        return None
    for leaf in leaves:
        name, op = _expand(leaf.get("name"), domain), leaf["operator"]
        if name not in cells:
            return None
        if op == "non_empty" and set(leaf) == {"name", "operator"}:
            eligible &= {row for row, cell in enumerate(cells[name], 1) if cell not in (None, "")}
        elif op == "is_contained_by_case_insensitive":
            values = leaf.get("value")
            if (set(leaf) != {"name", "operator", "value", "value_is_literal"}
                    or leaf["value_is_literal"] is not True or not isinstance(values, list)
                    or not all(isinstance(value, str) and value.isascii() for value in values)
                    or not all(cell is None or isinstance(cell, str) and cell.isascii()
                               for cell in cells[name])):
                return None
            choices = {value.lower() for value in values}
            eligible &= {row for row, cell in enumerate(cells[name], 1)
                         if cell is not None and cell.lower() in choices}
        elif op == "has_not_equal_length":
            value = leaf.get("value")
            if (set(leaf) != {"name", "operator", "value"} or type(value) is not int or value < 0
                    or not all(cell is None or isinstance(cell, str) for cell in cells[name])):
                return None
            eligible &= {row for row, cell in enumerate(cells[name], 1)
                         if cell is not None and len(cell) != value}
        elif op == "is_inconsistent_across_dataset":
            if set(leaf) - {"name", "operator", "value", "where_populated_columns"}:
                return None
            keys = leaf.get("value")
            if isinstance(keys, str):
                keys = [keys]
            required = leaf.get("where_populated_columns", [])
            if (not isinstance(keys, list) or not keys or not isinstance(required, list)
                    or not all(isinstance(field, str) for field in [*keys, *required])):
                return None
            keys = [_expand(field, domain) for field in keys]
            required = [_expand(field, domain) for field in required]
            keys = [field for field in keys if field in cells]
            if not keys or not all(field in cells for field in required):
                return None
            by_group = {}
            for index, value in enumerate(cells[name]):
                if any(cells[field][index] in (None, "") for field in required):
                    continue
                key = tuple(cells[field][index] for field in keys)
                by_group.setdefault(key, []).append((index + 1, value))
            eligible &= {row for group in by_group.values() if len({value for _, value in group}) > 1
                         for row, _ in group}
        else:
            return None
    return sorted(eligible)


def _length_check(check, allowed):
    if not isinstance(check, dict):
        raise ValueError("unsupported length check")
    if len(check) == 1:
        mode, children = next(iter(check.items()))
        if mode in ("all", "any") and isinstance(children, list) and children:
            combine = all if mode == "all" else any
            predicates = [_length_check(child, allowed) for child in children]
            return lambda cells: combine(predicate(cells) for predicate in predicates)
    name, op = check.get("name"), check.get("operator")
    if name in allowed:
        if op == "empty" and check.keys() == {"name", "operator"}:
            return lambda cells: cells[name] is None
        compare = {"equal_to": operator.eq, "not_equal_to": operator.ne,
                   "greater_than": operator.gt}.get(op)
        value = check.get("value")
        if compare is not None and check.keys() == {"name", "operator", "value"}:
            if type(value) is int:
                return lambda cells: cells[name] is not None and compare(cells[name], value)
            if isinstance(value, str) and value in allowed:
                return lambda cells: (cells[name] is not None and cells[value] is not None
                                      and compare(cells[name], cells[value]))
        if (name == "variable_data_type" and op == "equal_to" and value in ("Char", "Num")
                and check.keys() == {"name", "operator", "value", "value_is_literal"}
                and check["value_is_literal"] is True):
            return lambda cells: cells[name] == value
    raise ValueError("unsupported length check")


def _variable_group_expectation(rule, sheets, validation, row_maps, metadata, applicable):
    if rule.get("Match Datasets"):
        return None
    global_ = rule["Rule Type"] == "Global Value Check with Variable Metadata"
    grouping = rule.get("Grouping_Variables")
    operations = rule.get("Operations")
    if not isinstance(grouping, list) or not isinstance(operations, list):
        return None
    if global_:
        if len(grouping) != 3 or set(grouping) != {"variable_name", "dataset_name", "filter_by_dataset"}:
            return None
        measures = {"max_variable_value_length": ("measured", max),
                    "global_max_variable_length": ("declared", max),
                    "global_min_variable_length": ("declared", min)}
        measures_used = {}
        for op in operations:
            if not isinstance(op, dict) or op.keys() != {"id", "operator", "name"}:
                return None
            kind, name, identifier = op["operator"], op["name"], op["id"]
            if not isinstance(identifier, str) or not identifier.startswith("$"):
                return None
            if kind in measures_used or identifier in measures_used.values():
                return None
            if (kind, name) != ("domain_label", "domain_label") and (kind not in measures or name != "variable_name"):
                return None
            measures_used[kind] = identifier
        if not measures.keys() <= measures_used.keys():
            return None
        ids = {kind: measures_used[kind] for kind in measures}
    else:
        if grouping != ["variable_name"] or len(operations) != 1 or not isinstance(operations[0], dict):
            return None
        identifier = operations[0].get("id")
        if (not isinstance(identifier, str) or not identifier.startswith("$")
                or operations[0] != {"id": identifier, "operator": "max", "name": "variable_value_length",
                                     "group": grouping, "use_rule_type_table": True}
                or operations[0]["use_rule_type_table"] is not True):
            return None
        ids = {"local": identifier}
    allowed = {"variable_name", "variable_length", "variable_data_type", *ids.values()}
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if (not isinstance(outputs, list) or not all(isinstance(output, str) for output in outputs)
            or len(set(outputs)) != len(outputs) or not set(outputs) <= allowed):
        return None
    try:
        predicate = _length_check(rule.get("Check"), allowed)
    except ValueError:
        return None
    sources = {}
    by_variable = defaultdict(list)
    for filename in applicable:
        sheet = sheets[filename]
        if not {1, 3, 4} <= sheet.keys():
            return None
        columns, rows = dataset_rows(sheet)
        if not rows or not columns or [*row_maps.get(filename, [])] != rows:
            return None
        variables = {}
        for column in columns:
            name, dtype = sheet[1][column], sheet[3].get(column)
            raw = sheet[4].get(column)
            if (not isinstance(name, str) or name in variables or dtype not in ("Char", "Num")
                    or (raw is not None and not re.fullmatch(r"\d+", str(raw)))):
                return None
            values = (sheet[row].get(column) for row in rows)
            measured = max((len(str(value)) for value in values if value is not None), default=None) if dtype == "Char" else None
            cells = {"variable_name": name, "variable_data_type": dtype,
                     "variable_length": int(raw) if raw is not None else None}
            variables[name] = (cells, measured)
            by_variable[name].append({"declared": cells["variable_length"], "measured": measured})
        sources[filename] = (variables, len(rows))
    global_values = {}
    if global_:
        global_values = {name: {
            ids[kind]: fold((entry[field] for entry in entries if entry[field] is not None), default=None)
            for kind, (field, fold) in measures.items()
        } for name, entries in by_variable.items()}
    expected, violations = {}, {}
    for input_index, filename in enumerate(metadata):
        if filename not in sources:
            continue
        variables, row_count = sources[filename]
        for position, (name, (variable, measured)) in enumerate(variables.items(), 1):
            cells = {**variable, **(global_values[name] if global_ else {identifier: measured})}
            if not predicate(cells):
                continue
            if not global_ and variable["variable_data_type"] != "Char":
                return None
            violations[filename, name] = (position, cells)
            values = {key: cells[key] for key in outputs}
            keys = {"variable_name": name}
            if global_:
                keys.update(dataset_name=filename.removesuffix(".xpt").upper(),
                            filter_by_dataset=str(input_index))
                finding = {"key": keys, "contributors": [], "variable_contributors": [{
                    "variable_name": name, "variable_order_number": position, "values": values,
                }]}
            else:
                finding = {"key": keys, "contributors": [
                    {"row_number": row, "variable_name": name, "values": values}
                    for row in range(1, row_count + 1)
                ]}
            expected.setdefault(filename, []).append(finding)
    notes, issues, _ = validation_groups(validation, row_maps, sheets)
    if issues or not notes or not violations:
        return None
    seen = set()
    for note in notes:
        values = note["values"]
        key = (note["table"], values.get("variable_name"))
        if note["level"] != "variable" or key not in violations or key in seen:
            return None
        seen.add(key)
        position, cells = violations[key]
        if (note.get("variable_position", position) != position
                or any(field not in cells or not equal(value, cells[field]) for field, value in values.items())):
            return None
    return expected if seen == violations.keys() else None


def _canonical_group_notes(validation, row_maps):
    """Validation rows grouped by error group for Group-sensitivity checks."""
    if not validation or 1 not in validation:
        return None
    headers = {text: column for column, text in validation[1].items()}
    labels = ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value")
    if not set(labels) <= headers.keys():
        return None
    groups = {}
    order = []
    for number, row in sorted(validation.items()):
        if number == 1:
            continue
        raw = [row.get(headers[label]) for label in labels]
        if all(value in (None, "") for value in raw):
            continue
        group, table, level, position, variable, value = raw
        if (group in (None, "") or not isinstance(table, str) or table not in row_maps
                or not isinstance(variable, str) or not variable):
            return None
        level = str(level).strip().lower() if level not in (None, "") else ""
        if level not in ("record", "dataset"):
            return None
        if isinstance(position, Decimal) and position == int(position):
            position = int(position)
        data_row = None
        if level == "record":
            if type(position) is not int or position not in row_maps[table]:
                return None
            data_row = row_maps[table].index(position) + 1
        key = (table, group)
        if key not in groups:
            groups[key] = {"table": table, "rows": {}, "values": {}}
            order.append(key)
        item = groups[key]
        if data_row is not None:
            item["rows"].setdefault(data_row, {})[variable] = value
        elif variable.startswith("$"):
            if variable in item["values"] and item["values"][variable] != value:
                return None
            item["values"][variable] = value
        else:
            return None
    return [groups[key] for key in order]


def _group_note_value_agrees(raw, actual):
    if raw in (None, ""):
        return actual in (None, "")
    if (isinstance(raw, (Decimal, int, float)) and not isinstance(raw, bool)
            and isinstance(actual, str)):
        # A numeric spreadsheet cell in a Char column enters the engine as
        # its source decimal spelling, which is also the spelling a numeric
        # Validation annotation carries.
        return str(raw) == actual
    return equal(raw, actual)


def _operation_group_expectation(rule, sheets, validation, row_maps, metadata, applicable):
    """Independent findings for a row-scan Record Data Group rule with operations.

    Group sensitivity does not alter the check semantics: the ordinary
    row scan fails rows, then those rows fold under their declared key in
    first-failing-row order.  Grouped operations are bound through each
    row's key, scalar operations repeat across rows, and contributors
    carry the declared outputs evaluated on their own row.
    """
    names = rule.get("Grouping_Variables")
    operations = rule.get("Operations") or []
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    check = rule.get("Check")
    if (rule.get("Rule Type") != "Record Data" or rule.get("Sensitivity") != "Group"
            or not isinstance(names, list) or not names
            or not all(isinstance(name, str) and name for name in names)
            or len(set(names)) != len(names) or not isinstance(operations, list) or not operations
            or not isinstance(outputs, list) or not outputs
            or not all(isinstance(output, str) and output for output in outputs)
            or len(set(outputs)) != len(outputs) or not isinstance(check, dict)
            or rule.get("Match Datasets")):
        return None
    try:
        tables = {name: dataset_table(sheets, name, None) for name in applicable if name in sheets}
    except (KeyError, TypeError):
        return None
    if any(name not in tables for name in applicable):
        return None
    findings = {}
    for filename in applicable:
        table = tables[filename]
        domain = metadata[filename].get("domain")
        key_columns = [_expand(name, domain) for name in names]
        if (len(set(table.column_names)) != len(table.column_names)
                or len(set(key_columns)) != len(key_columns)
                or any(table.column_names.count(column) != 1 for column in key_columns)):
            return None
        bindings = evaluate_operations(operations, filename, tables, metadata, row_scan=True)
        if bindings is None:
            return None
        rowspace = table_rowspace(table, bindings)
        if rowspace is None:
            return None
        states = check_rowspace_states(check, domain, rowspace)
        if states is None or any(state is None for state in states):
            return None
        groups = {}
        key_values = {column: table[column].to_pylist() for column in key_columns}
        for row_index, state in enumerate(states):
            if state is not True:
                continue
            key_tuple = tuple(key_values[column][row_index] for column in key_columns)
            if any(value is not None and type(value) not in (str, int, float) for value in key_tuple):
                return None
            values = {}
            for output in outputs:
                if output.startswith("$"):
                    if output not in rowspace.columns:
                        return None
                    values[output] = rowspace.columns[output].values[row_index]
                    continue
                column = _expand(output, domain)
                if table.column_names.count(column) != 1:
                    return None
                values[output] = table[column][row_index].as_py()
            contributor = {"row_number": row_index + 1, "values": values}
            group = groups.setdefault(key_tuple, {
                "key": dict(zip(key_columns, key_tuple)), "contributors": [],
            })
            group["contributors"].append(contributor)
        if groups:
            findings[filename] = list(groups.values())
    if not findings:
        return None

    notes = _canonical_group_notes(validation, row_maps)
    if notes is None:
        return None
    remaining = {(filename, index) for filename, rows in findings.items() for index in range(len(rows))}
    for note in notes:
        table = note["table"]
        candidates = []
        for filename, index in sorted(remaining):
            if filename != table:
                continue
            group = findings[filename][index]
            contributor_rows = {item["row_number"] for item in group["contributors"]}
            if set(note["rows"]) != contributor_rows:
                continue
            agrees = True
            for row_number, annotated in note["rows"].items():
                contributor = next(item for item in group["contributors"] if item["row_number"] == row_number)
                for variable, raw in annotated.items():
                    if variable.startswith("$"):
                        continue
                    if variable not in contributor["values"] or not _group_note_value_agrees(
                            raw, contributor["values"][variable]):
                        agrees = False
                        break
                if not agrees:
                    break
            if agrees:
                for variable, raw in note["values"].items():
                    for contributor in group["contributors"]:
                        if variable not in contributor["values"] or not _group_note_value_agrees(
                                raw, contributor["values"][variable]):
                            agrees = False
                            break
                    if not agrees:
                        break
            if agrees:
                candidates.append((filename, index))
        if len(candidates) != 1:
            return None
        remaining.remove(candidates[0])
    if remaining:
        return None
    return findings


def group_expectation(rule, sheets, validation, row_maps, metadata, applicable):
    if rule.get("Rule Type") in ("Global Value Check with Variable Metadata", "Value Check with Variable Metadata"):
        return _variable_group_expectation(rule, sheets, validation, row_maps, metadata, applicable)
    if rule.get("Rule Type") == "Record Data" and rule.get("Operations"):
        return _operation_group_expectation(rule, sheets, validation, row_maps, metadata, applicable)
    names = rule.get("Grouping_Variables")
    if not isinstance(names, list) or not names or not all(isinstance(n, str) for n in names):
        return None
    records = record_expectation({**rule, "Sensitivity": "Record"}, sheets, validation,
                                 row_maps, metadata, split_record_groups=True)
    if not records:
        return None
    leaves = _group_predicates(rule.get("Check")) if not rule.get("Operations") else None
    if leaves is not None:
        complete = {}
        outputs = rule["Outcome"].get("Output Variables", [])
        for name in applicable:
            table = dataset_table(sheets, name, None)
            domain = metadata[name].get("domain")
            columns = [_expand(output, domain) for output in outputs]
            if len(set(columns)) != len(columns) or any(table.column_names.count(column) > 1 for column in columns):
                return None
            rows = _group_rows(leaves, table, domain)
            annotations = [item["row_number"] for item in records.get(name, [])]
            if rows is None or bool(rows) != bool(annotations) or not set(annotations) <= set(rows):
                return None
            if rows:
                complete[name] = [{"row_number": row, "values": {
                    column: table[column][row - 1].as_py() if column in table.column_names else "Not in dataset"
                    for column in columns
                }} for row in rows]
        if records.keys() != complete.keys():
            return None
        records = complete
    findings = {}
    for name, contributors in records.items():
        table = dataset_table(sheets, name, None)
        keys = [_expand(key, metadata[name].get("domain")) for key in names]
        if len(set(keys)) != len(keys) or any(table.column_names.count(key) > 1 for key in keys):
            return None
        keys = [key for key in keys if key in table.column_names]
        if not keys:
            return None
        groups = {}
        for contributor in sorted(contributors, key=lambda item: item["row_number"]):
            key = tuple(table[field][contributor["row_number"] - 1].as_py() for field in keys)
            if any(value is not None and type(value) not in (str, int, float) for value in key):
                return None
            group = groups.setdefault(key, {"key": dict(zip(keys, key)), "contributors": []})
            group["contributors"].append(contributor)
        findings[name] = list(groups.values())
    return findings


def study_expectation(rule, validation, sheets, row_maps, metadata, references):
    kind = rule.get("Rule Type")
    scope = rule.get("Scope", {})
    outcome = rule.get("Outcome", {})
    outputs, message = outcome.get("Output Variables", []), outcome.get("Message")
    check = rule.get("Check", {})
    if (rule.get("Sensitivity") != "Study" or scope.get("Classes") != {"Include": ["ALL"]}
            or scope.get("Domains") != {"Include": ["ALL"]} or set(scope) - {"Classes", "Domains", "Use Case"}
            or rule.get("Match Datasets") or rule.get("Grouping_Variables")
            or not isinstance(message, str) or not isinstance(outputs, list) or not isinstance(check, dict)):
        return None
    if rule.get("Operations"):
        if kind != "Record Data" or set(scope) != {"Classes", "Domains"}:
            return None
        projected = _duplicate_extended_terms(rule["Operations"], check, outputs, validation,
                                              sheets, references)
        if projected is None:
            notes, issues, _ = validation_groups(validation, row_maps, sheets)
            if issues or len(notes) != 1 or notes[0]["level"] != "dataset":
                return None
            annotated = notes[0]["values"]
            projected = _missing_trial_design(rule["Operations"], check, outputs, annotated,
                                              sheets, metadata, references)
        if projected is None:
            return None
        reason, values = projected
        return {"message": message, "reason": reason, "values": values}
    notes, issues, _ = validation_groups(validation, row_maps, sheets)
    if issues or len(notes) != 1 or notes[0]["level"] != "dataset":
        return None
    annotated = notes[0]["values"]
    if kind in ("Domain Presence Check", "Record Data"):
        leaves = check.get("all")
        if (set(check) != {"all"} or not isinstance(leaves, list) or len(leaves) != 1
                or not isinstance(leaves[0], dict) or set(leaves[0]) != {"name", "operator"}
                or leaves[0]["operator"] != "not_exists"):
            return None
        name = leaves[0]["name"]
        if kind == "Domain Presence Check":
            domains = {item.get("domain") for item in metadata.values()}
            if (not isinstance(name, str) or name in domains or None in domains
                    or annotated.get(name) not in ("[ABSENT]", "Not in dataset")
                    or annotated.keys() != {name}):
                return None
            reason = {"code": "missing_domain", "domain": name}
            values = {}
            for output in outputs:
                candidates = [(i, filename) for i, (filename, attrs) in enumerate(metadata.items())
                              if attrs.get("domain") == output]
                if len(candidates) > 1:
                    return None
                index, filename = candidates[0] if candidates else (None, None)
                values[output] = {"value": filename, "source_input_index": index}
        else:
            if (name != "define.xml" or outputs or annotated != {"N/A": "N/A"}
                    or any(ref["id"] == "define" for ref in references)):
                return None
            reason, values = {"code": "missing_define_xml"}, {}
    elif kind == "STF Metadata Check":
        leaves = check.get("any")
        if (set(check) != {"any"} or not isinstance(leaves, list) or len(leaves) != 2
                or outputs not in ([], ["study_id"])):
            return None
        required = []
        for leaf in leaves:
            if (not isinstance(leaf, dict) or set(leaf) != {"name", "operator", "value", "value_is_literal"}
                    or leaf["name"] != "file_tag_name" or leaf["operator"] != "not_contains_all"
                    or leaf["value_is_literal"] is not True or not isinstance(leaf["value"], list)
                    or len(leaf["value"]) != 1 or not isinstance(leaf["value"][0], str)):
                return None
            required.extend(leaf["value"])
        paths = [path for ref in references if ref["id"] == "stf" for path in ref.get("files", [])]
        if len(paths) != 1 or len(set(required)) != 2:
            return None
        try:
            document = ElementTree.parse(Path(paths[0])).getroot()
        except (OSError, ElementTree.ParseError):
            return None
        def tag(element):
            return element.tag.rsplit("}", 1)[-1]
        ids = [node.text for node in document.iter() if tag(node) == "study-id"]
        tags = {node.get("name") for parent in document.iter() if tag(parent) == "doc-content"
                for node in parent if tag(node) == "file-tag"}
        missing = [tag for tag in required if tag not in tags]
        if not missing or len(ids) != 1 or not ids[0] or annotated != {"study_id": ids[0]}:
            return None
        reason = {"code": "missing_stf_file_tags", "tags": missing}
        values = {"study_id": {"value": ids[0], "source_input_index": None}} if outputs else {}
    else:
        return None
    return {"message": message, "reason": reason, "values": values}


def _ct_term_entries(path):
    """One CT package as ``{codelist C-code: [(submission value, synonyms)]}``.

    Unlike the lighter attribute-scan parser, this form preserves synonyms
    because `define_extended_terms_in_ct` matches them.  Malformed package
    structure is unreadable evidence, so the independent expectation
    abstains rather than guessing at the engine's reference input.
    """
    try:
        document = json.loads(Path(path).read_text())
    except (OSError, ValueError):
        return None
    if not isinstance(document, dict) or not isinstance(document.get("codelists"), list):
        return None
    result = {}
    for codelist in document["codelists"]:
        if not isinstance(codelist, dict):
            return None
        code = codelist.get("conceptId")
        list_submission = codelist.get("submissionValue")
        terms = codelist.get("terms", [])
        if (not isinstance(code, str) or not code.strip() or code in result
                or not isinstance(list_submission, str) or not list_submission.strip()
                or not isinstance(terms, list)):
            return None
        entries = []
        for term in terms:
            if not isinstance(term, dict):
                return None
            concept = term.get("conceptId")
            submission = term.get("submissionValue")
            synonyms = term.get("synonyms", [])
            if (not isinstance(concept, str) or not concept.strip()
                    or not isinstance(submission, str) or not submission.strip()
                    or not isinstance(synonyms, list)
                    or not all(isinstance(synonym, str) for synonym in synonyms)):
                return None
            entries.append((submission, synonyms))
        result[code] = entries
    return result


def _study_ct_packages(sheets, references):
    """The CT package bodies a whole-submission check reads, or None."""
    root = Path(__file__).resolve().parent.parent
    bodies = {}
    for reference in references or []:
        if not isinstance(reference, dict) or not isinstance(reference.get("id"), str):
            continue
        package = reference["id"]
        if not _CT_PACKAGE_ID.fullmatch(package):
            continue
        files = reference.get("files")
        if not isinstance(files, list) or len(files) != 1 or not isinstance(files[0], str) or package in bodies:
            return None
        resolved = next((candidate for candidate in (Path(files[0]), root / files[0]) if candidate.is_file()), None)
        entries = _ct_term_entries(resolved) if resolved is not None else None
        if entries is None:
            return None
        bodies[package] = entries
    selection = _ct_selection(sheets)
    if selection:
        if any(package not in bodies for package in selection):
            return None
        return [bodies[package] for package in selection]
    if not bodies:
        return None
    return list(bodies.values())


def _local_name(name):
    return name.rsplit("}", 1)[-1]


def _extended_define_codelists(path):
    """Extended Define terms as ``(list name, list C-code, extension)`` rows."""
    try:
        root = ElementTree.parse(Path(path)).getroot()
    except (OSError, ElementTree.ParseError):
        return None
    rows = []
    for codelist in root.iter():
        if _local_name(codelist.tag) != "CodeList":
            continue
        name = codelist.get("Name")
        aliases = [child.get("Name") for child in codelist
                   if _local_name(child.tag) == "Alias" and child.get("Context") == "nci:ExtCodeID"]
        if not name or len(aliases) != 1 or not aliases[0]:
            continue
        code = aliases[0]
        for item in codelist:
            if _local_name(item.tag) not in ("EnumeratedItem", "CodeListItem"):
                continue
            extension = item.get("CodedValue")
            extended = any(_local_name(key) == "ExtendedValue" and value == "Yes"
                           for key, value in item.attrib.items())
            if extended and extension:
                rows.append((name, code, extension))
    return rows


def _same_ct_text(left, right, case_sensitive):
    if case_sensitive:
        return left == right
    return left.upper() == right.upper()


def _matches_ct_extension(term, extension, case_sensitive):
    submission, synonyms = term
    same = lambda left, right: _same_ct_text(left, right, case_sensitive)
    if same(submission, extension):
        return True
    if any(same(part.strip(" "), extension)
           for synonym in synonyms for part in synonym.split(";")):
        return True
    return ";" in submission and all(
        any(same(part.strip(" "), candidate.strip(" ")) for candidate in submission.split(";"))
        for part in extension.split(";")
    )


def _single_study_annotation(validation, output):
    """The one Study output annotation, independent of its worksheet table.

    Upstream writes the `define_extended_terms_in_ct` evidence as a
    variable-level row whose Sheet cell names an arbitrary workbook sheet.
    A Study finding has no table coordinate, so only the output name and
    JSON list value are evidence here.
    """
    if validation is None:
        return None
    header = validation.get(1, {})
    columns = {label: column for column, label in header.items()}
    required = ("Error level", "Variable", "Error value")
    if any(name not in columns for name in required):
        return None
    rows = [row for number, row in sorted(validation.items()) if number != 1
            and any(value not in (None, "") for value in row.values())]
    if len(rows) != 1:
        return None
    row = rows[0]
    if (str(row.get(columns["Error level"])).strip().lower() not in ("variable", "dataset")
            or row.get(columns["Variable"]) != output):
        return None
    raw = row.get(columns["Error value"])
    if not isinstance(raw, str):
        return None
    try:
        values = json.loads(raw)
    except ValueError:
        return None
    if not isinstance(values, list) or not all(isinstance(value, str) for value in values):
        return None
    return values


def _duplicate_extended_terms(operations, check, outputs, validation, sheets, references):
    """Independent `define_extended_terms_in_ct` Study expectation.

    The adopted shape is the published closed form: one operation, a
    non-empty test of its result, and optional projection of that same
    result.  The matcher mirrors the engine: exact submission value,
    semicolon-split synonym part, or the whole-subpart form of a combined
    submission value.
    """
    if not isinstance(operations, list) or len(operations) != 1 or not isinstance(operations[0], dict):
        return None
    operation = operations[0]
    output = operation.get("id")
    if (operation.get("operator") != "define_extended_terms_in_ct" or not isinstance(output, str)
            or not output.startswith("$") or set(operation) - {"operator", "id", "case_sensitive"}):
        return None
    case_sensitive = operation.get("case_sensitive", True)
    if type(case_sensitive) is not bool:
        return None
    if (check != {"all": [{"name": output, "operator": "non_empty"}]}
            or outputs not in ([], [output])):
        return None
    defines = [path for ref in references or [] if ref.get("id") == "define"
               for path in ref.get("files", [])]
    if len(defines) != 1:
        return None
    define_rows = _extended_define_codelists(defines[0])
    packages = _study_ct_packages(sheets, references)
    if define_rows is None or packages is None:
        return None
    terms = []
    for name, code, extension in define_rows:
        matched = any(_matches_ct_extension(term, extension, case_sensitive)
                      for package in packages for term in package.get(code, []))
        if matched:
            terms.append(f"{name} ({code}): {extension}")
    terms = sorted(set(terms))
    annotated = _single_study_annotation(validation, output)
    if not terms or annotated != terms:
        return None
    return {"code": "duplicate_extended_terms", "terms": terms}, {
        key: {"value": terms, "source_input_index": None} for key in outputs
    }


def _missing_trial_design(operations, check, outputs, annotated, sheets, metadata, references):
    if not isinstance(operations, list) or len(operations) != 3 or not all(
        isinstance(op, dict) and isinstance(op.get("operator"), str)
        and isinstance(op.get("id"), str) and op["id"].startswith("$")
        for op in operations
    ):
        return None
    by_operator = {op.get("operator"): op for op in operations}
    if set(by_operator) != {"standard_domains", "dataset_names", "minus"} or operations[-1] != by_operator["minus"]:
        return None
    standard, inventory, minus = (by_operator[key] for key in ("standard_domains", "dataset_names", "minus"))
    if (len({op["id"] for op in operations}) != len(operations)
            or standard.keys() != {"operator", "id", "domain_class"}
            or standard["domain_class"] != "TRIAL DESIGN" or inventory.keys() != {"operator", "id"}
            or minus != {"operator": "minus", "id": minus["id"], "name": standard["id"],
                         "subtract": inventory["id"], "case_sensitive": False}
            or minus["case_sensitive"] is not False
            or check != {"all": [{"name": minus["id"], "operator": "non_empty"}]}
            or outputs not in ([], [minus["id"]])):
        return None
    library = sheets.get("Library", {})
    headers = {text: key for key, text in library.get(1, {}).items()}
    product = str(library.get(2, {}).get(headers.get("Product"), "")).strip().lower()
    version = str(library.get(2, {}).get(headers.get("Version"), "")).strip().replace(".", "-")
    if product != "sdtmig" or not re.fullmatch(r"\d+(?:-\d+)+", version):
        return None
    reference_id = f"{product}-{version}"
    paths = [Path(path) for ref in references if ref["id"] == reference_id
             for path in ref.get("files", []) if Path(path).name == f"{reference_id}.json"]
    if len(paths) != 1 or not all(name.endswith(".xpt") and name.isascii() for name in metadata):
        return None
    try:
        data = json.loads(paths[0].read_text(encoding="utf-8-sig"))
        trial, = [item for item in data["classes"] if item["name"] == "Trial Design"]
        domains = [(int(item["ordinal"]), item["name"]) for item in trial["datasets"]]
    except (OSError, KeyError, TypeError, ValueError):
        return None
    if (len({ordinal for ordinal, _ in domains}) != len(domains)
            or not all(isinstance(name, str) and re.fullmatch("[A-Z][A-Z0-9]", name) for _, name in domains)
            or len({name for _, name in domains}) != len(domains)):
        return None
    submitted = {name.removesuffix(".xpt").upper() for name in metadata}
    missing = [name for _, name in sorted(domains) if name not in submitted]
    note = annotated.get(minus["id"])
    if not missing or annotated.keys() != {minus["id"]} or not isinstance(note, str):
        return None
    try:
        # The worksheet enumerates the missing names, not their report order.
        expected_names = json.loads(f"[{note}]")
    except ValueError:
        return None
    if (not all(isinstance(name, str) for name in expected_names)
            or sorted(expected_names) != sorted(missing)):
        return None
    return {"code": "missing_trial_design_datasets", "domains": missing}, {
        key: {"value": missing, "source_input_index": None} for key in outputs
    }


def _presence(check, names, domain=None):
    if not isinstance(check, dict):
        return None
    if len(check) == 1:
        for combiner in ("all", "any"):
            children = check.get(combiner)
            if isinstance(children, list) and children:
                decisions = [_presence(child, names, domain) for child in children]
                if None not in decisions:
                    return all(decisions) if combiner == "all" else any(decisions)
    if set(check) != {"name", "operator"} or not isinstance(check["name"], str):
        return None
    name = _expand(check["name"], domain)
    if check["operator"] == "exists":
        return name in names
    if check["operator"] == "not_exists":
        return name not in names
    return None


def _mentions_absence(check, column, domain):
    if not isinstance(check, dict):
        return False
    if (check.get("operator") == "not_exists"
            and _expand(check.get("name"), domain) == column):
        return True
    return any(_mentions_absence(child, column, domain)
               for combiner in ("all", "any") if isinstance(check.get(combiner), list)
               for child in check[combiner])


def _column_projection(cells, rows):
    """The Dataset row-output projection over every original row.

    Text cells project verbatim. Numeric cells first render through the
    engine's positional decimal text contract; null and NaN never
    contribute. A Boolean or an infinite float is outside the adopted
    output contract, so the independent expectation abstains.
    """
    if any(cell is not None and (isinstance(cell, bool) or not isinstance(cell, (str, int, float)))
           for cell in cells):
        return None
    by_value = {}
    for row in rows:
        value = cells[row - 1]
        if value is None or value == "" or (type(value) is float and value != value):
            continue
        if type(value) is float:
            if value in (float("inf"), float("-inf")):
                return None
            value = _rust_f64_display(value)
        elif type(value) is int:
            value = str(value)
        by_value.setdefault(value, []).append(row)
    return {
        "value": ", ".join(text.replace("\\", "\\\\").replace(",", "\\,") for text in by_value),
        "contributions": [{"value": text, "row_numbers": rows} for text, rows in by_value.items()],
    }


def _row_positions(check, cells, ops, submitted):
    if not isinstance(check, dict) or set(check) != {"all"} or not isinstance(check["all"], list):
        return None
    leaves = check["all"]
    if not leaves or not all(isinstance(leaf, dict) and leaf.keys() >= {"name", "operator"}
                             for leaf in leaves):
        return None
    row_count, predicates = len(next(iter(cells.values()), [])), []
    for leaf in leaves:
        name, op = leaf["name"], leaf["operator"]
        if set(leaf) == {"name", "operator"} and op == "not_exists":
            predicates.append([name not in cells] * row_count)
        elif set(leaf) == {"name", "operator"} and op in ("non_empty", "has_same_values") and name in cells:
            values = cells[name]
            if op == "non_empty":
                predicates.append([value not in (None, "") for value in values])
            else:
                if not all(value is None or isinstance(value, str) for value in values):
                    return None
                predicates.append([len(set(values)) == 1] * row_count)
        elif (set(leaf) == {"name", "operator", "value"} and op == "is_not_contained_by"
              and name in cells and ops == [{"id": leaf["value"], "operator": "study_domains"}]
              and None not in submitted):
            predicates.append([value not in submitted for value in cells[name]])
        else:
            return None
    return [row for row, flags in enumerate(zip(*predicates), 1) if all(flags)]


def _dataset_metadata_predicate(leaf, identifier, operation):
    if not isinstance(leaf, dict):
        return None
    key, op, value = leaf.get("name"), leaf.get("operator"), leaf.get("value")
    fields = {"name", "operator", "value"}
    if key == "dataset_name":
        length_comparisons = {
            "longer_than": operator.gt, "shorter_than": operator.lt,
            "shorter_than_or_equal_to": operator.le,
        }
        if leaf.keys() == fields and op in length_comparisons and type(value) is int and value >= 0:
            return lambda cells: length_comparisons[op](len(cells[key]), value)
        if (leaf.keys() == fields and op in ("matches_regex", "matches_regex_case_insensitive")
                and isinstance(value, str) and value.isascii()):
            pattern = re.compile(value, re.ASCII | (re.IGNORECASE if op.endswith("_case_insensitive") else 0))
            return lambda cells: pattern.search(cells[key]) is not None
        if (op == "not_prefix_matches_regex_case_insensitive" and leaf.keys() == fields | {"prefix"}
                and type(leaf["prefix"]) is int and leaf["prefix"] > 0 and isinstance(value, str)
                and value.isascii()):
            pattern = re.compile(value, re.ASCII | re.IGNORECASE)
            return lambda cells: pattern.match(cells[key][:leaf["prefix"]]) is None
        for affix in ("prefix", "suffix"):
            if (op == f"{affix}_is_not_contained_by_case_insensitive" and operation == "dataset_names"
                    and value == identifier and leaf.keys() == fields | {affix}
                    and type(leaf[affix]) is int and leaf[affix] > 0):
                width = leaf[affix]
                return lambda cells: (cells[key][:width] if affix == "prefix" else cells[key][-width:]) not in cells[value]
    if (key and key == identifier and operation in ("record_count", "extract_metadata")
            and type(value) is int and (leaf.keys() == fields or
            (leaf.keys() == fields | {"value_is_literal"} and leaf["value_is_literal"] is True))):
        compare = {"equal_to": operator.eq, "greater_than": operator.gt}.get(op)
        if compare is not None:
            return lambda cells: compare(cells[key], value)
    return None


def _dataset_metadata_note(annotated, expected):
    if isinstance(expected, list) and isinstance(annotated, str):
        try:
            text = annotated.strip()
            actual = json.loads(text if text.startswith("[") else f"[{text}]")
        except ValueError:
            return False
        return (isinstance(actual, list)
                and all(isinstance(item, str) and re.fullmatch(r"[A-Za-z0-9]+", item) for item in actual)
                and [item.upper() for item in actual] == expected)
    if type(expected) is int and isinstance(annotated, str) and re.fullmatch(r"\d+", annotated):
        return annotated == str(expected)
    return equal(annotated, expected)


def dataset_metadata_expectation(rule, sheets, validation, row_maps, metadata, applicable):
    if rule.get("Match Datasets") or rule.get("Grouping_Variables"):
        return None
    operations = rule.get("Operations", [])
    identifier = operation = None
    if operations:
        if not isinstance(operations, list) or len(operations) != 1 or not isinstance(operations[0], dict):
            return None
        item = operations[0]
        identifier, operation = item.get("id"), item.get("operator")
        if not isinstance(identifier, str) or not identifier.startswith("$"):
            return None
        if operation in ("dataset_names", "record_count"):
            if item.keys() != {"id", "operator"}:
                return None
        elif item != {"id": identifier, "operator": "extract_metadata", "name": "dataset_size"}:
            return None
    if rule.get("Sensitivity") not in ("Record", "Dataset") or (
        rule["Sensitivity"] == "Record" and operation != "dataset_names"
    ):
        return None
    check = rule.get("Check")
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    fields = {"dataset_name"} | ({identifier} if identifier else set())
    if (not isinstance(check, dict) or len(check) != 1 or not isinstance(outputs, list)
            or any(not isinstance(key, str) or key not in fields for key in outputs)
            or len(outputs) != len(set(outputs))):
        return None
    mode, leaves = next(iter(check.items()))
    if mode not in ("all", "any") or not isinstance(leaves, list) or not leaves:
        return None
    try:
        predicates = [_dataset_metadata_predicate(leaf, identifier, operation) for leaf in leaves]
    except re.error:
        return None
    if any(predicate is None for predicate in predicates):
        return None
    if identifier and not outputs and any(identifier in (leaf["name"], leaf["value"]) for leaf in leaves):
        outputs = [identifier]
    entries = dict(declarations(sheets))
    if any(not re.fullmatch(r"[a-z0-9]+\.xpt", name) for name in entries):
        return None
    submitted = {name: name.removesuffix(".xpt").upper() for name in entries}
    all_names = list(dict.fromkeys(submitted.values()))
    notes, issues, partial = validation_groups(validation, row_maps, sheets)
    if issues or partial or not notes or any(
        note["level"] != "dataset" or "variable_position" in note or note["table"] not in applicable
        for note in notes
    ):
        return None
    annotated = {}
    for note in notes:
        name = note["table"]
        if name in annotated or not note["values"] or not note["values"].keys() <= fields:
            return None
        annotated[name] = note["values"]
    findings = {}
    combine = all if mode == "all" else any
    for index, name in enumerate(entries):
        if name not in applicable:
            continue
        cells = {"dataset_name": submitted[name]}
        if operation == "dataset_names":
            cells[identifier] = all_names
        elif operation == "record_count":
            if 1 not in sheets[name]:
                return None
            columns, rows = dataset_rows(sheets[name])
            if not columns or rows != row_maps.get(name):
                return None
            cells[identifier] = len(rows)
        elif operation == "extract_metadata":
            size = entries[name].get("File Size")
            if not re.fullmatch(r"\d+", str(size)) or int(size) >= 2**63:
                return None
            cells[identifier] = int(size)
        if combine(predicate(cells) for predicate in predicates):
            if name not in annotated or any(
                not _dataset_metadata_note(value, cells[key]) for key, value in annotated[name].items()
            ):
                return None
            findings[name] = [{"failing_row_numbers": [], "values": {
                key: {"value": cells[key], "source_input_index": index} for key in outputs
            }}]
    return findings if findings.keys() == annotated.keys() else None


def _scalar_dataset_counts(rule, sheets, row_maps, metadata, applicable, notes):
    entries = dict(declarations(sheets))
    names = {}
    for filename in entries:
        sheet = sheets[filename]
        if 1 not in sheet or not re.fullmatch(r"[a-z0-9]+\.xpt", filename):
            return None
        names[filename] = {name for name in sheet[1].values() if isinstance(name, str) and name}
    check, operations = rule["Check"], rule["Operations"]
    if (not isinstance(operations, list) or not operations or check.keys() != {"all"}
            or not isinstance(check["all"], list) or not check["all"]):
        return None
    by_id = {}
    for op in operations:
        if not isinstance(op, dict):
            return None
        identifier, kind = op.get("id"), op.get("operator")
        if not isinstance(identifier, str) or not identifier.startswith("$") or identifier in by_id:
            return None
        col = op.get("name")
        if kind == "variable_count":
            if op.keys() != {"id", "operator", "name"} or not isinstance(col, str) or not col:
                return None
        elif kind == "record_count":
            filters = op.get("filter", {})
            if (op.keys() - {"id", "operator", "name", "filter"}
                    or ("name" in op and (not isinstance(col, str) or not col))
                    or not isinstance(filters, dict) or any(
                        not isinstance(key, str) or not isinstance(text, str) or text in ("", "&")
                        for key, text in filters.items()
                    )):
                return None
        else:
            return None
        by_id[identifier] = op
    compares = {"equal_to": operator.eq, "less_than": operator.lt}
    leaves = check["all"]
    if not all(isinstance(leaf, dict) and isinstance(leaf.get("name"), str) and (
        (leaf.keys() == {"name", "operator"} and leaf["operator"] == "exists" and not leaf["name"].startswith("$"))
        or (leaf.keys() == {"name", "operator", "value"} and leaf["name"] in by_id
            and leaf["operator"] in compares and type(leaf["value"]) is int)
    ) for leaf in leaves) or not any(leaf["name"] in by_id for leaf in leaves):
        return None

    expected = {}
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    for index, filename in enumerate(entries):
        if filename not in applicable:
            continue
        if not {2, 3} <= sheets[filename].keys():
            return None
        _, rows = dataset_rows(sheets[filename])
        if rows != row_maps.get(filename):
            return None
        table = dataset_table(sheets, filename, None)
        if len(table.column_names) != len(set(table.column_names)):
            return None
        domain = metadata[filename].get("domain")
        cells = {name: table[name].to_pylist() for name in table.column_names}
        counts = {}
        for identifier, op in by_id.items():
            if op["operator"] == "variable_count":
                col = op["name"]
                suffix = (col[2:] if col.startswith("--") else
                          col[len(domain):] if domain and col.upper().startswith(domain.upper()) and len(col) > len(domain)
                          else None)
                total = sum((other.removesuffix(".xpt").upper() + suffix if suffix is not None else col)
                            in columns for other, columns in names.items())
                counts[identifier] = {"value": total, "source_input_index": None}
                continue
            filters = {_expand(key, domain): value for key, value in op.get("filter", {}).items()}
            if (len(filters) != len(op.get("filter", {})) or filters.keys() - cells.keys()
                    or any(value is not None and type(value) is not str
                           for key in filters for value in cells[key])):
                return None
            def matches(value, text):
                return value is not None and (value.startswith(text[:-1]) if text.endswith("&") else value == text)

            total = sum(all(matches(cells[key][row], text) for key, text in filters.items())
                        for row in range(table.num_rows))
            counts[identifier] = {"value": total, "source_input_index": index}
        does_fail = all(
            _expand(leaf["name"], domain) in cells if leaf["operator"] == "exists"
            else compares[leaf["operator"]](counts[leaf["name"]]["value"], leaf["value"])
            for leaf in leaves
        )
        annotations = [note for note in notes if note["table"] == filename]
        if does_fail != bool(annotations):
            return None
        if not does_fail:
            continue
        resolved_outputs = [_expand(output, domain) for output in outputs]
        for note in annotations:
            position = note.get("row")
            variable_position = note.get("variable_position")
            header_note = note["level"] == "variable" and variable_position == 1
            if ((variable_position is not None and not header_note)
                    or note["level"] not in ("record", "variable", "dataset")):
                return None
            if note["level"] == "record" and position is None:
                return None
            saw_header = False
            for label, annotated in note["values"].items():
                key = _expand(label, domain)
                if key in counts:
                    if not equal(annotated, counts[key]["value"]):
                        return None
                elif header_note:
                    if annotated != "[PRESENT]" or key not in cells or key not in resolved_outputs:
                        return None
                    saw_header = True
                elif (position is None or key not in cells or not equal(annotated, cells[key][position - 1])):
                    return None
            if header_note and not saw_header:
                return None
        values = {}
        for key in resolved_outputs:
            if key in values or (key not in counts and key not in cells):
                return None
            projection = counts[key] if key in counts else _column_projection(cells[key], range(1, table.num_rows + 1))
            if projection is None:
                return None
            values[key] = projection
        expected[filename] = [{"failing_row_numbers": [], "values": values}]
    return expected or None


def _boolean_note_agrees(annotated, expected):
    if type(annotated) is bool:
        return annotated is expected
    if isinstance(annotated, (int, float, Decimal)) and type(annotated) is not bool:
        return annotated in (0, 1) and bool(annotated) is expected
    return isinstance(annotated, str) and annotated.strip().lower() in ("true", "1", "false", "0") and (
        annotated.strip().lower() in ("true", "1")
    ) is expected


def _domain_output_value(domain, metadata):
    matches = [(index, filename) for index, (filename, item) in enumerate(metadata.items())
               if item.get("domain") == domain]
    if len(matches) > 1:
        return None
    index, filename = matches[0] if matches else (None, None)
    return {"value": filename, "source_input_index": index}


def _schema_level_annotations(validation):
    if not validation:
        return None
    headers = {text: col for col, text in validation.get(1, {}).items()}
    if not {"Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"} <= headers.keys():
        return None
    annotations = []
    for number, row in sorted(validation.items()):
        if number == 1:
            continue
        values = [row.get(headers[label]) for label in
                  ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value")]
        if all(value in (None, "") for value in values):
            continue
        group, table, level, position, variable, value = values
        if (group in (None, "") or not isinstance(table, str) or not table
                or str(level).strip().lower() not in ("dataset", "variable")
                or not isinstance(variable, str) or not variable or value is None):
            return None
        annotations.append({"table": table, "level": str(level).strip().lower(),
                            "values": {variable: value}})
    return annotations


def _variable_exists_dataset_expectation(rule, sheets, validation, metadata, applicable):
    operations = rule.get("Operations")
    if not isinstance(operations, list) or len(operations) != 1 or not isinstance(operations[0], dict):
        return None
    operation = operations[0]
    identifier = operation.get("id")
    variable = operation.get("name")
    operation_domain = operation.get("domain")
    if (operation.get("operator") != "variable_exists" or not isinstance(identifier, str)
            or not identifier.startswith("$") or not isinstance(variable, str) or not variable
            or operation.keys() - {"id", "name", "operator", "domain"}
            or (operation_domain is not None and not isinstance(operation_domain, str))):
        return None
    check = rule.get("Check")
    leaves = check.get("all") if isinstance(check, dict) else None
    if set(check or {}) != {"all"} or not isinstance(leaves, list) or len(leaves) != 2:
        return None
    boolean_leaf = {"name": identifier, "operator": "equal_to", "value": True}
    if boolean_leaf not in leaves:
        return None
    domain_leaf = leaves[1 - leaves.index(boolean_leaf)]
    if (not isinstance(domain_leaf, dict) or set(domain_leaf) != {"name", "operator"}
            or not isinstance(domain_leaf.get("name"), str)
            or domain_leaf["operator"] not in ("exists", "not_exists")):
        return None
    domain_name = domain_leaf["name"]
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if (not isinstance(outputs, list) or not outputs or len(set(outputs)) != len(outputs)
            or not set(outputs) <= {identifier, domain_name}):
        return None
    annotations = _schema_level_annotations(validation)
    if annotations is None:
        return None
    files = list(metadata)
    domains = {item.get("domain") for item in metadata.values()}
    if None in domains:
        return None
    operation_source = None
    if operation_domain is not None:
        matches = [(index, filename) for index, (filename, item) in enumerate(metadata.items())
                   if item.get("domain") == operation_domain]
        if len(matches) != 1:
            return None
        operation_source = matches[0]
    findings = {}
    for index, filename in enumerate(files):
        if filename not in applicable:
            continue
        source_index, source_file = operation_source or (index, filename)
        headers = sheets[source_file].get(1, {})
        names = [name for name in headers.values() if isinstance(name, str) and name]
        if len(names) != len(set(names)):
            return None
        source_domain = metadata[source_file].get("domain")
        exists = _expand(variable, source_domain) in names
        domain_present = domain_name in domains
        domain_leaf_result = domain_present if domain_leaf["operator"] == "exists" else not domain_present
        violation = exists is True and domain_leaf_result
        notes_here = [note for note in annotations if note["table"] == filename]
        if violation != bool(notes_here):
            return None
        if not violation:
            continue
        for note in notes_here:
            for label, annotated in note["values"].items():
                if label == identifier:
                    agrees = _boolean_note_agrees(annotated, exists)
                elif label == domain_name:
                    matches = [name for name, item in metadata.items() if item.get("domain") == domain_name]
                    agrees = (len(matches) == 1 and annotated == matches[0]) if matches else (
                        annotated in ("[ABSENT]", "Not in dataset")
                    )
                else:
                    return None
                if not agrees:
                    return None
        values = {}
        for output in outputs:
            if output == identifier:
                values[output] = {"value": exists, "source_input_index": source_index}
            else:
                value = _domain_output_value(domain_name, metadata)
                if value is None:
                    return None
                values[output] = value
        findings[filename] = [{"failing_row_numbers": [], "values": values}]
    return findings or None


def domain_presence_record_expectation(rule, validation, row_maps, metadata, applicable):
    """Independent Record findings of an inventory-only Domain Presence Check.

    The inventory projection is one row.  When the presence condition
    holds, every in-scope target reports that single row; bare outputs
    resolve domain codes to submitted file names, or null for an absent
    domain.  This independent subset adopts the metadata-only shape: no
    operations and no match datasets.
    """
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    check = rule.get("Check")
    if (rule.get("Rule Type") != "Domain Presence Check" or rule.get("Sensitivity") != "Record"
            or rule.get("Operations") or rule.get("Match Datasets") or rule.get("Grouping_Variables")
            or not isinstance(outputs, list)
            or not all(isinstance(output, str) and output and not output.startswith("$") for output in outputs)
            or len(set(outputs)) != len(outputs) or not isinstance(check, dict)):
        return None
    domains = {item.get("domain") for item in metadata.values()}
    if None in domains:
        return None
    violation = _presence(check, domains)
    if violation is not True:
        return None
    notes = _dataset_validation_rows(validation)
    if notes is None or not notes:
        return None
    by_table = {}
    for note in notes:
        if note["level"] != "dataset" or note["position"] not in (None, "", "N/A", 1):
            return None
        by_table.setdefault(note["table"], []).append(note)
    if set(by_table) != set(applicable):
        return None
    findings = {}
    for filename in applicable:
        values = {}
        for output in outputs:
            matches = [submitted for submitted, item in metadata.items() if item.get("domain") == output]
            if len(matches) > 1:
                return None
            values[output] = matches[0] if matches else None
        rows = by_table.get(filename, [])
        annotated = {}
        for note in rows:
            if note["variable"] in annotated:
                return None
            annotated[note["variable"]] = note["value"]
        for output in outputs:
            if output not in annotated:
                return None
            expected = annotated[output]
            actual = values[output]
            agrees = ((actual is None and expected in ("[ABSENT]", "Not in dataset"))
                      or (actual is not None and equal(expected, actual)))
            if not agrees:
                return None
        findings[filename] = [{"row_number": 1, "values": values}]
    return findings


def dataset_expectation(rule, sheets, validation, row_maps, metadata, applicable, *, logical=None):
    kind = rule.get("Rule Type")
    if kind == "Dataset Metadata Check":
        return dataset_metadata_expectation(rule, sheets, validation, row_maps, metadata, applicable)
    check, ops = rule.get("Check"), rule.get("Operations", [])
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if (kind not in ("Record Data", "Domain Presence Check") or rule.get("Match Datasets")
            or not isinstance(check, dict) or not isinstance(outputs, list)
            or not all(isinstance(key, str) and key for key in outputs)):
        return None
    if kind == "Domain Presence Check" and ops:
        variable_exists = _variable_exists_dataset_expectation(
            rule, sheets, validation, metadata, applicable,
        )
        if variable_exists is not None:
            return variable_exists
    notes, issues, _ = validation_groups(validation, row_maps, sheets)
    logical = logical or {}
    if logical and (ops or kind != "Record Data"):
        return None
    physical_names = {member for name in applicable for member in logical.get(name, (name,))}
    if issues or (not notes and not logical) or any(
        note["table"] not in physical_names or not note["values"] for note in notes
    ):
        return None
    if kind == "Record Data" and ops and not rule.get("Grouping_Variables"):
        counts = _scalar_dataset_counts(rule, sheets, row_maps, metadata, applicable, notes)
        if counts is not None:
            return counts
    submitted = {item.get("domain") for item in metadata.values()}
    if kind == "Domain Presence Check" and (ops or None in submitted):
        return None
    tables = {name: dataset_table(sheets, name, None) for name in physical_names}
    input_indices = {name: index for index, name in enumerate(metadata)}
    findings = {}
    for name in applicable:
        members = logical.get(name, (name,))
        domain = metadata[members[0]].get("domain")
        if any(len(set(tables[member].column_names)) != len(tables[member].column_names) for member in members):
            return None
        columns = dict.fromkeys(key for member in members for key in tables[member].column_names)
        cells = {key: [] for key in columns}
        offsets, origins = {}, []
        for member in members:
            table = tables[member]
            offsets[member] = len(origins)
            origins.extend([input_indices[member], row] for row in range(1, table.num_rows + 1))
            for key, values in cells.items():
                values.extend(table[key].to_pylist() if key in table.column_names else [None] * table.num_rows)
        notes_here = [note for note in notes if note["table"] in members]
        expected_rows = []
        if kind == "Domain Presence Check":
            decision = _presence(check, submitted)
        else:
            decision = _presence(check, cells, domain) if not ops else None
            if decision is None:
                # Expand direct row predicates; unsupported trees stay pending.
                children = check.get("all")
                if set(check) != {"all"} or not isinstance(children, list) or not all(
                    isinstance(leaf, dict) and isinstance(leaf.get("name"), str) for leaf in children
                ):
                    return None
                expanded = {"all": [{**leaf, "name": _expand(leaf["name"], domain)} for leaf in children]}
                expected_rows = _row_positions(expanded, cells, ops, submitted)
                if expected_rows is None:
                    return None
                decision = bool(expected_rows)
        if decision is None or decision != bool(notes_here):
            return None
        if not decision:
            continue
        if any(note["level"] not in ("record", "variable", "dataset")
               or note.get("variable_position", 1) != 1 for note in notes_here):
            return None
        output_columns = {_expand(output, domain) for output in outputs}
        for note in notes_here:
            row = note.get("row")
            if row is not None:
                row += offsets[note["table"]]
            if note["level"] == "record" and (row is None or row not in expected_rows):
                return None
            for column, expected in note["values"].items():
                if kind == "Domain Presence Check":
                    matches = [key for key, item in metadata.items() if item.get("domain") == column]
                    agrees = (expected in ("[ABSENT]", "Not in dataset") if not matches else
                              len(matches) == 1 and expected == matches[0])
                elif (expected in ("[PRESENT]", "[ABSENT]", "Not in dataset")
                      and (expected != "Not in dataset" or column not in cells)):
                    header_note = not expected_rows and note["level"] in ("variable", "dataset")
                    row_absence = note["level"] == "record" and expected != "[PRESENT]"
                    agrees = (
                        (header_note or row_absence) and column in output_columns
                        and ((expected == "[PRESENT]" and column in cells)
                             or (expected != "[PRESENT]" and column not in cells
                                 and _mentions_absence(check, column, domain)))
                    )
                elif column not in cells:
                    return None
                elif row is not None:
                    value = cells[column][row - 1]
                    agrees = equal(expected, value) or source_number_agrees(
                        note, column, expected, value, sheets, row_maps,
                    )
                else:
                    agrees = isinstance(expected, str) and expected != "" and expected in cells[column]
                if not agrees:
                    return None
        values = {}
        for output in outputs:
            key = _expand(output, domain)
            if key in values:
                return None
            if kind == "Domain Presence Check":
                matches = [(i, filename) for i, (filename, item) in enumerate(metadata.items())
                           if item.get("domain") == key]
                if len(matches) > 1:
                    return None
                index, filename = matches[0] if matches else (None, None)
                value = {"value": filename, "source_input_index": index}
            elif key in cells:
                value = _column_projection(cells[key], range(1, len(origins) + 1))
            elif _mentions_absence(check, key, domain):
                value = {"value": "Not in dataset",
                         "contributions": [{"value": "Not in dataset", "row_numbers": []}]}
            else:
                return None
            if value is None:
                return None
            values[key] = value
        finding = {"failing_row_numbers": expected_rows, "values": values}
        if name in logical:
            if expected_rows:
                finding["failing_sources"] = [origins[row - 1] for row in expected_rows]
            for value in values.values():
                for contribution in value.get("contributions", ()):
                    if contribution["row_numbers"]:
                        contribution["source_rows"] = [origins[row - 1] for row in contribution["row_numbers"]]
        findings[name] = [finding]
    return findings


# ---------------------------------------------------------------------------
# Orthogonal Dataset-sensitivity evaluation
# ---------------------------------------------------------------------------

def _constant_operation(binding):
    return binding is not None and binding["kind"] in ("scalar", "set", "list")


def _leaf_reads_rows(leaf, domain, bindings):
    """Whether one leaf reads row values of the target — the grain rule.

    Presence existence tests and leaves whose every input is a constant
    (a literal or a scalar/whole-table operation result) evaluate once
    per target.  Everything else — row cells, grouped or row-aligned
    results, uniqueness and whole-table structure — scans rows.  The
    conservative default is row-scanning.
    """
    if not isinstance(leaf, dict):
        return True
    operator = leaf.get("operator")
    name = leaf.get("name")
    if set(leaf) == {"name", "operator"} and operator in ("exists", "not_exists"):
        return False
    if operator in ("empty", "non_empty") and set(leaf) == {"name", "operator"}:
        if isinstance(name, str) and name.startswith("$"):
            return not _constant_operation(bindings.get(name))
        return True
    if not isinstance(name, str):
        return True
    name_constant = name.startswith("$") and _constant_operation(bindings.get(name))
    value = leaf.get("value")
    literal = leaf.get("value_is_literal") is True
    if operator in ("contains", "does_not_contain") and literal:
        binding = bindings.get(name) if isinstance(name, str) and name.startswith("$") else None
        if name_constant or (binding is not None and binding.get("kind") == "grouped"
                             and isinstance(binding.get("missing"), list)):
            return False
    if operator in ("equal_to", "not_equal_to", "greater_than", "greater_than_or_equal_to",
                    "less_than", "less_than_or_equal_to", "is_contained_by", "is_not_contained_by"):
        if name_constant:
            if literal or not isinstance(value, str):
                return False
            if value.startswith("$") and _constant_operation(bindings.get(value)):
                return False
        return True
    return True


def _tree_reads_rows(node, domain, bindings):
    if isinstance(node, dict) and len(node) == 1 and next(iter(node)) in ("all", "any", "not"):
        mode, children = next(iter(node.items()))
        if mode == "not":
            return _tree_reads_rows(children, domain, bindings)
        return any(_tree_reads_rows(child, domain, bindings) for child in children)
    return _leaf_reads_rows(node, domain, bindings)


def _absence_leaf_covers(node, domain, key):
    """Whether the tree carries a `not_exists` leaf for the expanded name."""
    if isinstance(node, dict) and len(node) == 1 and next(iter(node)) in ("all", "any", "not"):
        mode, children = next(iter(node.items()))
        if mode == "not":
            return _absence_leaf_covers(children, domain, key)
        return any(_absence_leaf_covers(child, domain, key) for child in children)
    return (isinstance(node, dict) and set(node) == {"name", "operator"}
            and node["operator"] == "not_exists" and isinstance(node.get("name"), str)
            and _expand(node["name"], domain) == key)


def _existence_leaf_covers(node, domain, key, wanted):
    """Whether the tree carries an existence leaf for the expanded name."""
    if isinstance(node, dict) and len(node) == 1 and next(iter(node)) in ("all", "any", "not"):
        mode, children = next(iter(node.items()))
        if mode == "not":
            return _existence_leaf_covers(children, domain, key, wanted)
        return any(_existence_leaf_covers(child, domain, key, wanted) for child in children)
    return (isinstance(node, dict) and set(node) == {"name", "operator"}
            and node["operator"] == wanted and isinstance(node.get("name"), str)
            and _expand(node["name"], domain) == key)


def _schema_annotation_agrees(label, raw, columns, domain, check, outputs):
    """Whether a row-1 Variable annotation is strict schema evidence.

    Presence markers are not projected cell values.  They corroborate the
    submitted schema: an output or `exists` leaf may be `[PRESENT]`, and a
    `not_exists` leaf may be `[ABSENT]`.  Upstream sometimes writes the
    suffix alone for a `--SUFFIX` absence; that spelling is evidence only
    when both the suffix and the expanded domain-prefixed column are absent
    and the Check carries the corresponding `not_exists` leaf.
    """
    if raw not in ("[PRESENT]", "[ABSENT]", "Not in dataset") or not isinstance(label, str):
        return False
    present = raw == "[PRESENT]"
    expanded = _expand(label, domain)
    names = {label, expanded}
    canonical = expanded
    if domain and not label.startswith("--") and not label.startswith(domain):
        prefixed = domain + label
        if (_existence_leaf_covers(check, domain, prefixed, "not_exists")
                or _existence_leaf_covers(check, domain, prefixed, "exists")):
            names.add(prefixed)
            canonical = prefixed
    physical = set(columns)
    if present:
        if not names & physical:
            return False
        return (expanded in outputs
                or _existence_leaf_covers(check, domain, expanded, "exists")
                or _existence_leaf_covers(check, domain, canonical, "exists"))
    if names & physical:
        return False
    return (_existence_leaf_covers(check, domain, expanded, "not_exists")
            or _existence_leaf_covers(check, domain, canonical, "not_exists"))


def _dataset_column_projection(cells, row_numbers=None):
    """The Dataset output projection of one present column.

    Mirrors the engine: non-empty cells project in first-occurrence order,
    numeric cells render as decimal text, null/empty/NaN never contribute,
    and the joined value escapes backslashes and commas.  `row_numbers`
    supplies the original row number for each cell when the projected row
    space is not the dataset itself.  Boolean or non-finite cells are
    outside the adopted contract and abstain.
    """
    if any(cell is not None and (isinstance(cell, bool) or not isinstance(cell, (str, int, float)))
           for cell in cells):
        return None
    if row_numbers is not None and len(row_numbers) != len(cells):
        return None
    by_value = {}
    for position, cell in enumerate(cells):
        row = row_numbers[position] if row_numbers is not None else position + 1
        if cell is None or cell == "" or (type(cell) is float and cell != cell):
            continue
        if type(cell) is float:
            if cell in (float("inf"), float("-inf")):
                return None
            cell = _rust_f64_display(cell)
        elif type(cell) is int:
            cell = str(cell)
        by_value.setdefault(cell, []).append(row)
    return {
        "value": ", ".join(text.replace("\\", "\\\\").replace(",", "\\,") for text in by_value),
        "contributions": [{"value": text, "row_numbers": rows} for text, rows in by_value.items()],
    }


_ABSENT_SENTINEL = {"value": "Not in dataset",
                    "contributions": [{"value": "Not in dataset", "row_numbers": []}]}


def _dataset_note_value(raw):
    return None if raw in (None, "") else raw


def _dataset_validation_rows(rows):
    """Validation sheet rows as per-row dataset-level annotations.

    Unlike the record-path group merging, this keeps every row's own
    position: Dataset-sensitivity annotations cite individual failing
    rows inside one error group, which the merged form cannot represent.
    Returns None when the sheet shape is not the canonical annotation
    form.
    """
    if not rows:
        return []
    headers = {text: col for col, text in rows.get(1, {}).items()}
    if not {"Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"} <= headers.keys():
        return None
    notes = []
    for number, row in sorted(rows.items()):
        if number == 1:
            continue
        group, table, level, position, variable, value = (
            row.get(headers[label])
            for label in ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value")
        )
        if all(item in (None, "") for item in (group, table, level, position, variable, value)):
            continue
        if group in (None, "") or not isinstance(table, str) or not table:
            return None
        level = str(level).strip().lower() if level not in (None, "") else ""
        if level not in ("variable", "dataset"):
            return None
        if not isinstance(variable, str) or not variable:
            return None
        if isinstance(position, Decimal) and position == int(position):
            position = int(position)
        if isinstance(group, Decimal) and group == int(group):
            group = int(group)
        notes.append({"group": group, "table": table, "level": level,
                      "position": position, "variable": variable, "value": value})
    return notes


def _projection_text_agrees(raw, text):
    """Whether an annotated value agrees with a projected output text.

    Projected cells are decimal text; annotations are raw workbook values
    (strings or Decimals).  Text compares verbatim, numerics compare by
    decimal value so `-7` the number and `-7` the text both agree.
    """
    if not isinstance(text, str):
        return False
    if isinstance(raw, str):
        return raw == text or _decimal_text(raw) == _decimal_text(text)
    if isinstance(raw, (Decimal, int, float)) and not isinstance(raw, bool):
        return _decimal_text(text) == Decimal(str(raw))
    return False


def _decimal_text(value):
    try:
        return Decimal(str(value))
    except Exception:
        return None


def orthogonal_dataset_expectation(rule, sheets, validation, row_maps, metadata, applicable,
                                   references=None):
    """Independent findings for a plain Dataset-sensitivity Record Data rule.

    The evaluation reuses the orthogonal row space: operations bind per
    dataset, the Check evaluates per row with the engine's three-valued
    algebra, and the dataset fails when any row violates.  The finding
    reproduces the engine output exactly — failing rows only for the
    row-scan grain, outputs projected over the whole table in declaration
    order, absence sentinels for `not_exists`-covered missing columns,
    scalar operation values tagged with the source input index.  Workbook
    annotations cross-check the result: every annotated value must agree
    with the projection or the failing-row cells, every output must be
    annotated, and row-level annotations must sit on failing rows.
    """
    if (rule.get("Rule Type") != "Record Data" or rule.get("Sensitivity") != "Dataset"
            or rule.get("Match Datasets") or rule.get("Grouping_Variables")):
        return None
    check = rule.get("Check")
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if (not isinstance(check, dict) or not isinstance(outputs, list)
            or not all(isinstance(key, str) and key for key in outputs)
            or len(set(outputs)) != len(outputs)):
        return None
    operations = rule.get("Operations") or []
    if not isinstance(operations, list):
        return None
    if any(isinstance(operation, dict) and operation.get("operator") not in (
            "record_count", "distinct", "max", "min_date", "max_date", "variable_count",
            "minus", "intersect", "domain_is_custom")
           for operation in operations):
        return None
    # Tables build only for applicable datasets: an out-of-scope sheet is
    # never an evaluation input, and a malformed one must not abort the
    # comparison.  Cross-dataset operations referencing a sheet outside
    # this map abstain through the operation evaluation itself.
    try:
        tables = {name: dataset_table(sheets, name, None) for name in applicable if name in sheets}
    except (KeyError, TypeError):
        return None
    if any(name not in tables for name in applicable):
        return None
    ig = model = None
    if any(isinstance(operation, dict) and operation.get("operator") == "domain_is_custom"
           for operation in operations):
        documents = _library_documents(references)
        if documents is None:
            return None
        ig, model = documents
    notes = _dataset_validation_rows(validation)
    if notes is None:
        return None
    groups = {}
    for note in notes:
        groups.setdefault((note["table"], note["group"]), []).append(note)
    if len(groups) != len(set(note["table"] for note in notes)):
        return None  # one error group per annotated dataset
    findings = {}
    files = list(metadata)
    for name in applicable:
        table = tables[name]
        if len(set(table.column_names)) != len(table.column_names) or table.num_rows == 0:
            return None
        domain = metadata[name].get("domain")
        bindings = evaluate_operations(operations, name, tables, metadata, ig=ig, model=model,
                                       row_scan=True)
        if bindings is None:
            return None
        rowspace = table_rowspace(table, bindings)
        if rowspace is None:
            return None
        states = check_rowspace_states(check, domain, rowspace)
        if states is None:
            return None
        failing = [row for row, state in enumerate(states, 1) if state is True]
        if not failing:
            if any(state is None for state in states):
                return None  # an indeterminate dataset outcome is not a clean pass
            continue
        reads_rows = _tree_reads_rows(check, domain, bindings)
        index = files.index(name)
        values = {}
        for output in outputs:
            if output.startswith("$"):
                binding = bindings.get(output)
                if not _constant_operation(binding):
                    return None
                if output in values:
                    return None
                scalar_or_list = binding["value"] if binding["kind"] == "scalar" else list(binding["values"])
                operation = next((item for item in operations
                                  if isinstance(item, dict) and item.get("id") == output), {})
                source_index = None if operation.get("operator") == "domain_is_custom" else index
                values[output] = {"value": scalar_or_list, "source_input_index": source_index}
                continue
            if output == "dataset_name":
                values[output] = {"value": name.removesuffix(".xpt").upper(), "source_input_index": index}
                continue
            key = _expand(output, domain)
            if key in values:
                return None
            if key in rowspace.columns:
                projection = _dataset_column_projection(rowspace.columns[key].values)
                if projection is None:
                    return None
                values[key] = projection
            elif _absence_leaf_covers(check, domain, key):
                values[key] = {"value": "Not in dataset",
                               "contributions": [{"value": "Not in dataset", "row_numbers": []}]}
            else:
                return None
        findings[name] = [{"failing_row_numbers": failing if reads_rows else [], "values": values}]
    if not findings:
        return None
    # Annotation cross-check.  Every annotated dataset must have failed,
    # every output of the finding must be annotated, each annotation must
    # agree with the projection it cites, and row-level citations must
    # cover every failing row.
    if set(note["table"] for note in notes) != set(findings):
        return None
    for (table, _group), rows in groups.items():
        finding = findings[table][0]
        domain = metadata[table].get("domain")
        failing = set(finding["failing_row_numbers"])
        projected = finding["values"]
        annotated_outputs = set()
        cited_rows = set()
        physical = row_maps.get(table) or []
        for note in rows:
            raw = note["value"]
            label = note["variable"]
            output = label if label.startswith("$") else _expand(label, domain)
            position = note.get("position")
            data_row = physical.index(position) + 1 if position in physical else None
            header_level = data_row is None
            if (raw in ("[PRESENT]", "[ABSENT]", "Not in dataset")
                    and note["level"] == "variable" and position == 1
                    and _schema_annotation_agrees(
                        label, raw, tables[table].column_names, domain, check,
                        {_expand(item, domain) for item in outputs},
                    )):
                if output in projected:
                    annotated_outputs.add(output)
                continue
            if output not in projected:
                return None
            annotated_outputs.add(output)
            projection = projected[output]
            if raw == "[ABSENT]":
                if projection.get("value") != "Not in dataset" or not header_level:
                    return None
                continue
            if "source_input_index" in projection:
                expected_value = projection["value"]
                if isinstance(expected_value, list):
                    if isinstance(raw, str):
                        try:
                            annotated_value = json.loads(raw)
                        except ValueError:
                            annotated_value = [] if raw.strip().lower() == "null" else None
                        if annotated_value is None and raw.strip().lower() == "null":
                            annotated_value = []
                    else:
                        annotated_value = raw
                    agrees = (isinstance(annotated_value, list)
                              and all(isinstance(item, str) for item in annotated_value)
                              and annotated_value == expected_value)
                else:
                    agrees = (_boolean_note_agrees(raw, expected_value)
                              if isinstance(expected_value, bool) else equal(raw, expected_value))
                if not header_level or not agrees:
                    return None
                continue
            # A present-column output.
            contributions = projection.get("contributions", [])
            if raw in (None, ""):
                if contributions:
                    return None
                continue
            if header_level:
                if position not in (None, "", "N/A", 1):
                    return None
                if _projection_text_agrees(raw, projection.get("value")):
                    continue
                if not any(_projection_text_agrees(raw, item["value"]) for item in contributions):
                    return None
                continue
            # A row-level citation: the annotated row must be a failing row
            # whose cell carries the annotated value.
            if failing and data_row not in failing:
                return None
            if not any(_projection_text_agrees(raw, item["value"]) and data_row in item["row_numbers"]
                       for item in contributions):
                return None
            cited_rows.add(data_row)
        if annotated_outputs != set(projected):
            return None
        # Row-level citations are optional evidence — upstream documents
        # Dataset findings without row attribution, so many groups carry
        # only schema-level rows — but when the author does cite rows,
        # the citations must account for every failing row.
        if cited_rows and cited_rows != failing:
            return None
    return findings

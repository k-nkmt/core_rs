"""Independent expectations for submitted-cell metadata row spaces."""

import re
from pathlib import Path

from published_aggregate_expectation import _dataset_column_projection
from published_comparison import equal
from published_inputs import dataset_table
from published_row_eval import (
    _ct_condition_matches, _ct_context, _ct_packages_for_names, _library_documents,
    _library_variable_lookup_any, check_rowspace_states, evaluate_operations, operation_columns,
)
from published_rowspace import INT, FLOAT, LIST, OTHER, TEXT, Column, RowSpace, type_class


def _cell_notes(validation):
    if not validation or 1 not in validation:
        return None
    header = {text: column for column, text in validation[1].items()}
    fields = ("Error group", "Sheet", "Error level", "Variable", "Error value")
    if not set(fields) <= header.keys():
        return None
    groups = {}
    order = []
    for number, row in sorted(validation.items()):
        if number == 1:
            continue
        raw = [row.get(header[field]) for field in fields]
        if all(value in (None, "") for value in raw):
            continue
        group, table, level, variable, value = raw
        if group in (None, "") or not isinstance(table, str) or not isinstance(variable, str):
            return None
        key = (table, group)
        if key not in groups:
            groups[key] = {"table": table, "values": {}}
            order.append(key)
        if value not in (None, ""):
            if variable in groups[key]["values"] and groups[key]["values"][variable] != value:
                return None
            groups[key]["values"][variable] = value
    return [groups[key] for key in order]


def _library_ct_fields(rowspace_variables, library_lookup, ct, operation):
    """Per-variable Library codelist binding columns for value checks."""
    conditions = []
    for item in operation.get("ct_conditions", []):
        if isinstance(item, dict):
            conditions.extend(item.items())
    selection, bodies = ct
    package_names = selection or list(bodies)
    packages = _ct_packages_for_names(package_names, bodies)
    if packages is None:
        return None
    fields = {}
    for variable in sorted(set(rowspace_variables)):
        binding = library_lookup(variable) if library_lookup else {}
        links = (binding.get("_links") or {}).get("codelist") or []
        codes = []
        for link in links:
            href = link.get("href") if isinstance(link, dict) else None
            match = re.search(r"/codelists/(C\d+)\s*$", href or "")
            if match:
                codes.append(match[1])
        ccode = codes[0] if len(codes) == 1 else None
        codelist_value = None
        terms = []
        if ccode is not None:
            matched = []
            for package, codelists in packages:
                for code, codelist in codelists:
                    if code != ccode or not all(
                            _ct_condition_matches(key, expected, package, code, codelist)
                            for key, expected in conditions):
                        continue
                    matched.append(codelist)
            if matched:
                codelist_value = matched[0].get("submission")
                terms = sorted({value for codelist in matched for _, value in codelist["terms"]})
        fields[variable] = (ccode, codelist_value, terms)
    return fields


def _annotations_cover(notes, findings):
    if notes is None:
        return False
    remaining = {}
    for table, rows in findings.items():
        remaining[table] = list(rows)
    used = set()
    for note in notes:
        candidates = []
        for index, finding in enumerate(remaining.get(note["table"], [])):
            if (note["table"], id(finding)) in used:
                continue
            values = finding.get("values", {})
            agrees = True
            for key, raw in note["values"].items():
                if key not in values:
                    agrees = False
                    break
                actual = values[key]
                if isinstance(actual, dict) and "contributions" in actual:
                    agrees = any(equal(raw, item["value"]) for item in actual["contributions"])
                else:
                    agrees = equal(raw, actual)
                if not agrees:
                    break
            if agrees:
                candidates.append(finding)
        if not candidates:
            # Some published workbooks annotate upstream false positives that the
            # engine contract correctly omits (notably the hour-only date form in
            # CORE-002121).  Those surplus notes are not evidence against the
            # independent finding set; every independent finding must still be
            # consumed below.
            continue
        chosen = candidates[0]
        used.add((note["table"], id(chosen)))
        remaining[note["table"]].remove(chosen)
    return not any(remaining.values())


def submitted_cell_expectation(rule, sheets, validation, row_maps, metadata, applicable, references=None):
    """Independent findings for cell row spaces of Value Check rules."""
    if (rule.get("Rule Type") not in (
            "Value Check with Dataset Metadata", "Value Check with Variable Metadata",
            "Value Check against Library Metadata")
            or rule.get("Sensitivity") not in ("Record", "Dataset")
            or rule.get("Match Datasets") or rule.get("Grouping_Variables")):
        return None
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    check = rule.get("Check")
    if (not isinstance(outputs, list) or not outputs or len(set(outputs)) != len(outputs)
            or not all(isinstance(output, str) for output in outputs) or not isinstance(check, dict)):
        return None
    operations = rule.get("Operations") or []
    if not isinstance(operations, list):
        return None
    try:
        tables = {name: dataset_table(sheets, name, None) for name in metadata if name in sheets}
    except (KeyError, TypeError):
        return None
    if any(name not in tables for name in applicable):
        return None
    ig = model = None
    if (rule.get("Rule Type") == "Value Check against Library Metadata"
            or any(isinstance(operation, dict) and operation.get("operator") in (
                "required_variables", "expected_variables") for operation in operations)):
        documents = _library_documents(references)
        if documents is None:
            return None
        ig, model = documents
    ct = _ct_context(sheets, references)
    if ct is None and any(isinstance(operation, dict) and operation.get("operator") == "get_codelist_attributes"
                          for operation in operations):
        return None
    notes = _cell_notes(validation)
    if notes is None:
        return None
    findings = {}
    for filename in applicable:
        table = tables[filename]
        if len(set(table.column_names)) != len(table.column_names):
            return None
        names, values, types, row_numbers = [], [], [], []
        dataset_name = Path(filename).stem.upper()
        dataset_values = []
        library_lookup = None
        if rule.get("Rule Type") == "Value Check against Library Metadata":
            library_lookup = _library_variable_lookup_any(
                ig, model, metadata[filename].get("domain"), metadata[filename].get("class"))
        for row in range(table.num_rows):
            for index, variable in enumerate(table.column_names):
                field = table.schema.field(index)
                names.append(variable)
                values.append(table[variable][row].as_py())
                types.append("Char" if type_class(field.type) == TEXT else
                             "Num" if type_class(field.type) in (INT, FLOAT) else None)
                row_numbers.append(row + 1)
                dataset_values.append(dataset_name)
        columns = {
            "variable_name": Column(names, TEXT),
            "variable_value": Column(values, OTHER),
            "variable_data_type": Column(types, TEXT),
            "dataset_name": Column(dataset_values, TEXT),
        }
        if library_lookup is not None:
            ct_operation = next((operation for operation in operations
                                 if isinstance(operation, dict)
                                 and operation.get("operator") == "get_codelist_attributes"), {})
            per_variable = _library_ct_fields(names, library_lookup, ct, ct_operation)
            if per_variable is None:
                return None
            columns.update({
                "library_variable_ccode": Column([per_variable[name][0] for name in names], TEXT),
                "library_variable_codelist_value": Column([per_variable[name][1] for name in names], TEXT),
                "library_variable_ccode_values": Column([per_variable[name][2] for name in names], LIST),
            })
        rowspace = RowSpace(columns, len(names), row_origins=row_numbers)
        bindings = evaluate_operations(operations, filename, tables, metadata, ig=ig, model=model,
                                       ct=ct, references=references, row_scan=True)
        if bindings is None:
            return None
        projected = operation_columns(bindings, rowspace.num_rows)
        if projected is None:
            return None
        rowspace = rowspace.with_columns(projected)
        states = check_rowspace_states(check, metadata[filename].get("domain"), rowspace)
        if states is None or any(state is None for state in states):
            return None
        failing = [index for index, state in enumerate(states) if state is True]
        rows = []
        for index in failing:
            projected_values = {}
            for output in outputs:
                if output not in rowspace.columns:
                    return None
                projected_values[output] = rowspace.columns[output].values[index]
            rows.append({"row_number": row_numbers[index],
                         "variable_name": names[index],
                         "values": projected_values})
        if rows:
            findings[filename] = rows
    if not findings:
        return None
    if rule.get("Sensitivity") == "Dataset":
        aggregated = {}
        for filename, rows in findings.items():
            failing_rows = sorted({row["row_number"] for row in rows})
            values = {}
            for output in outputs:
                cells = [row["values"][output] for row in rows]
                source_rows = [row["row_number"] for row in rows]
                projection = _dataset_column_projection(cells, row_numbers=source_rows)
                if projection is None:
                    return None
                values[output] = projection
            aggregated[filename] = [{"failing_row_numbers": failing_rows, "values": values}]
        findings = aggregated
    if not _annotations_cover(notes, findings):
        return None
    return findings

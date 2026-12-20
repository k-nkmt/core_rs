"""Independent expectations derived from Define-XML declarations."""

import json
import re
from decimal import Decimal
from pathlib import Path
from xml.etree import ElementTree

from published_comparison import validation_groups
from published_inputs import dataset_table


_ODM = "{http://www.cdisc.org/ns/odm/v1.3}"
_DEFINE_TYPES = (
    ("{http://www.cdisc.org/ns/def/v2.0}", "CRF"),
    ("{http://www.cdisc.org/ns/def/v2.1}", "Collected"),
)
_VARIABLE_FIELDS = {
    "define_variable_name", "define_variable_has_no_data", "define_variable_is_collected",
    "library_variable_core", "library_variable_role", "variable_name", "variable_is_empty",
}

_DEFINE_ONLY_FIELDS = {
    "define_variable_label", "define_variable_name", "define_variable_origin_type",
    "define_variable_source_type", "variable_name",
}


def _unique_index(items, key):
    index = {}
    for item in items:
        name = key(item)
        if not name or name in index:
            raise ValueError("missing or ambiguous variable metadata identity")
        index[name] = item
    return index


def _library_variables(library, domain):
    return [
        (cls["name"].replace("-", " ").upper(),
         _unique_index(dataset["datasetVariables"], lambda item: item["name"]))
        for cls in library["classes"] for dataset in cls.get("datasets", [])
        if dataset["name"] == domain
    ]


def _variable_library_lookup(ig, model, domain):
    (cls, variables), = _library_variables(ig, domain)
    domains = _library_variables(model, domain) if model else []
    if len(domains) > 1:
        raise ValueError("ambiguous model domain")
    sources = [(domains[0][1], False, False)] if domains else []
    if model and cls in ("EVENTS", "INTERVENTIONS", "FINDINGS", "FINDINGS ABOUT"):
        classes = _unique_index(model["classes"], lambda item: item["name"].replace("-", " ").upper())
        for name in dict.fromkeys((cls, "FINDINGS" if cls == "FINDINGS ABOUT" else cls,
                                   "GENERAL OBSERVATIONS")):
            if name in classes:
                sources.append((
                    _unique_index(classes[name].get("classVariables", []), lambda item: item["name"]),
                    True, name == "GENERAL OBSERVATIONS",
                ))

    def lookup(name):
        if name in variables:
            return variables[name]
        for source, wildcard, generic in sources:
            value = source.get(name)
            if value is None and wildcard and name.startswith(domain) and name != domain:
                value = source.get("--" + name[len(domain):])
            if value is not None and (not generic or value.get("role") in ("Identifier", "Timing")):
                return value
        return {}

    return lookup


def _variable_check(check):
    if not isinstance(check, dict):
        raise ValueError("unsupported variable Check")
    if len(check) == 1:
        mode, children = next(iter(check.items()))
        if mode in ("all", "any") and isinstance(children, list) and children:
            combine = all if mode == "all" else any
            predicates = [_variable_check(child) for child in children]
            return lambda cells: combine(predicate(cells) for predicate in predicates)
    name, op = check.get("name"), check.get("operator")
    if name in _VARIABLE_FIELDS and set(check) == {"name", "operator"}:
        if op in ("empty", "non_empty"):
            return lambda cells: (cells[name] in (None, "")) == (op == "empty")
        if name == "variable_name" and op in ("exists", "not_exists"):
            return lambda cells: (cells[name] is not None) == (op == "exists")
    if op == "equal_to":
        value = check.get("value")
        if (name in ("variable_is_empty", "define_variable_is_collected") and type(value) is bool
                and check.keys() == {"name", "operator", "value"}):
            return lambda cells: cells[name] is value
        if (name in ("library_variable_core", "library_variable_role") and type(value) is str
                and check.keys() == {"name", "operator", "value", "value_is_literal"}
                and check["value_is_literal"] is True):
            return lambda cells: cells[name] == value
    raise ValueError("unsupported variable Check")


def _variable_note_value(name, value):
    if value == "null":
        return None
    if name in ("variable_is_empty", "define_variable_is_collected"):
        return {"1": True, "true": True, "0": False, "false": False}.get(str(value), value)
    return value


def combined_variable_expectation(rule, sheets, validation, row_maps, metadata, applicable, references):
    if (rule.get("Sensitivity") != "Record"
            or any(rule.get(key) for key in ("Match Datasets", "Operations", "Grouping_Variables"))):
        return None
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if (not isinstance(outputs, list) or not all(isinstance(key, str) for key in outputs)
            or not set(outputs) <= _VARIABLE_FIELDS or len(set(outputs)) != len(outputs)):
        return None
    defines = [p for ref in references if ref["id"] == "define" for p in ref["files"]]
    libraries = [ref for ref in references if re.fullmatch(r"sdtmig-\d+-\d+", ref["id"])]
    if len(defines) != 1 or len(libraries) != 1:
        return None
    try:
        predicate = _variable_check(rule.get("Check"))
        paths = [Path(path) for path in libraries[0]["files"]]
        ig = json.loads(paths[0].read_bytes())
        model = None
        link = ig.get("_links", {}).get("model", {}).get("href")
        if link:
            model_name = "-".join(link.rstrip("/").split("/")[-2:]) + ".json"
            if len(paths) == 2 and paths[1].name == model_name:
                model = json.loads(paths[1].read_bytes())
            else:
                return None
        root = ElementTree.parse(defines[0]).getroot()
        mds, = root.findall(f".//{_ODM}MetaDataVersion")
        used = {ns for node in root.iter() for ns, _ in _DEFINE_TYPES if node.tag.startswith(ns)}
        if len(used) > 1:
            return None
        ns, collected_type = next((pair for pair in _DEFINE_TYPES if pair[0] in used), _DEFINE_TYPES[1])
        definitions = _unique_index(mds.findall(f"{_ODM}ItemDef"), lambda item: item.get("OID"))
        groups = _unique_index(mds.findall(f"{_ODM}ItemGroupDef"), lambda item: item.get("Name", "").upper())
        findings, observed_variables = {}, {}
        for filename in applicable:
            name = filename.removesuffix(".xpt").upper()
            if filename != f"{name.lower()}.xpt" or metadata[filename].get("domain") != name:
                return None
            group = groups[name]
            declarations = {}
            for ref in group.findall(f"{_ODM}ItemRef"):
                item = definitions[ref.attrib["ItemOID"]]
                variable = item.attrib["Name"]
                if variable in declarations:
                    return None
                declarations[variable] = (item, ref)
            table = dataset_table(sheets, filename, None)
            names = table.column_names
            if len(names) != len(set(names)):
                return None
            lookup = _variable_library_lookup(ig, model, name)
            ordered = dict.fromkeys([*names, *declarations])
            for position, variable in enumerate(ordered, 1):
                item_ref = declarations.get(variable)
                submitted = variable in names
                is_empty = all(value in (None, "") for value in table[variable].to_pylist()) if submitted else None
                library = lookup(variable)
                cells = {
                    "define_variable_name": None, "define_variable_has_no_data": None,
                    "define_variable_is_collected": None, "variable_name": variable if submitted else None,
                    "variable_is_empty": is_empty, "library_variable_core": library.get("core"),
                    "library_variable_role": library.get("role"),
                }
                if item_ref is not None:
                    item, ref = item_ref
                    origin = item.find(ns + "Origin")
                    origin_type = origin.get("Type") if origin is not None else None
                    cells.update(define_variable_name=variable,
                                 define_variable_has_no_data=ref.get(ns + "HasNoData"),
                                 define_variable_is_collected=(origin_type == collected_type
                                                               if origin_type is not None else None))
                if predicate(cells):
                    observed_variables[filename, variable] = (position, cells)
                    findings.setdefault(filename, []).append({
                        "variable_name": variable, "variable_order_number": position,
                        "values": {key: cells[key] for key in outputs},
                    })
    except (OSError, ValueError, KeyError, TypeError, IndexError, ElementTree.ParseError):
        return None
    notes, issues, _ = validation_groups(validation, row_maps, sheets)
    if issues or not notes or not findings:
        return None
    seen = set()
    conflicts = []
    for note in notes:
        filename, values = note["table"], note["values"]
        identity = (filename, values.get("define_variable_name"))
        if note["level"] != "variable" or identity not in observed_variables or identity in seen:
            return None
        seen.add(identity)
        position, cells = observed_variables[identity]
        if "variable_position" in note and note["variable_position"] != position:
            return None
        for key, raw in values.items():
            if key not in cells:
                return None
            expected, annotated = cells[key], _variable_note_value(key, raw)
            if type(expected) is not type(annotated) or expected != annotated:
                conflicts.append(f"{filename}:{identity[1]}:{key} expected {expected!r}, annotated {raw!r}")
    if seen != observed_variables.keys():
        return None
    return findings, "; ".join(conflicts)



def _define_check(check):
    """Two-valued predicate over the Define-joined variable row space.

    Only literal equality leaves on the supported fields; nulls compare
    by identity so an absent Define counterpart never equals a literal.
    """
    if not isinstance(check, dict):
        raise ValueError("unsupported variable Check")
    if len(check) == 1:
        mode, children = next(iter(check.items()))
        if mode in ("all", "any") and isinstance(children, list) and children:
            combine = all if mode == "all" else any
            predicates = [_define_check(child) for child in children]
            return lambda cells: combine(predicate(cells) for predicate in predicates)
    name, op = check.get("name"), check.get("operator")
    if name in _DEFINE_ONLY_FIELDS and op in ("empty", "non_empty") and set(check) == {"name", "operator"}:
        return lambda cells: (cells[name] in (None, "")) == (op == "empty")
    if (name in _DEFINE_ONLY_FIELDS and op in ("equal_to", "not_equal_to")
            and type(check.get("value")) is str
            and check.keys() == {"name", "operator", "value", "value_is_literal"}
            and check["value_is_literal"] is True):
        value = check["value"]
        if op == "equal_to":
            return lambda cells: cells[name] == value
        return lambda cells: cells[name] != value
    raise ValueError("unsupported variable Check")


def _define_variable_origins(define_path):
    """Parse ItemGroup variables with verbatim origin/source types.

    Returns {DOMAIN: {variable: (origin_type, source_type)}} using the
    document's Define-XML namespace; the first namespaced Origin decides,
    later Origin elements are ignored.
    """
    root = ElementTree.parse(define_path).getroot()
    mds, = root.findall(f".//{_ODM}MetaDataVersion")
    used = [ns for ns, _ in _DEFINE_TYPES if any(node.tag.startswith(ns) for node in root.iter())]
    if len(used) != 1:
        raise ValueError("ambiguous define namespace")
    ns = used[0]
    definitions = _unique_index(mds.findall(f"{_ODM}ItemDef"), lambda item: item.get("OID"))
    result = {}
    for group in mds.findall(f"{_ODM}ItemGroupDef"):
        domain = group.get("Name", "").upper()
        if domain in result:
            raise ValueError("ambiguous item group")
        variables = {}
        for ref in group.findall(f"{_ODM}ItemRef"):
            item = definitions[ref.attrib["ItemOID"]]
            variable = item.attrib["Name"]
            if variable in variables:
                raise ValueError("duplicate variable in item group")
            origin = item.find(ns + "Origin")
            origin_type = origin.get("Type") if origin is not None else None
            source_type = origin.get("Source") if origin is not None else None
            variables[variable] = (origin_type, source_type)
        result[domain] = variables
    return result


def define_variable_expectation(rule, sheets, validation, row_maps, metadata, applicable, references):
    """Independent expectation for `Variable Metadata Check against Define XML`.

    The row space is the submitted schema's variables in column order,
    left-joined to Define ItemDef metadata by exact name; variables
    present only in Define have no rows.  Record sensitivity reports
    flat per-variable findings, Dataset sensitivity one nested finding
    per dataset.
    """
    sensitivity = rule.get("Sensitivity")
    if (sensitivity not in ("Record", "Dataset")
            or any(rule.get(key) for key in ("Match Datasets", "Operations", "Grouping_Variables"))):
        return None
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if (not isinstance(outputs, list) or not all(isinstance(key, str) for key in outputs)
            or not set(outputs) <= _DEFINE_ONLY_FIELDS or len(set(outputs)) != len(outputs)):
        return None
    defines = [p for ref in references if ref["id"] == "define" for p in ref["files"]]
    if len(defines) != 1:
        return None
    try:
        predicate = _define_check(rule.get("Check"))
        origins = _define_variable_origins(defines[0])
        findings, observed = {}, {}
        for filename in applicable:
            domain = filename.removesuffix(".xpt").upper()
            if filename != f"{domain.lower()}.xpt" or metadata[filename].get("domain") != domain:
                return None
            define_variables = origins.get(domain)
            if define_variables is None:
                return None
            table = dataset_table(sheets, filename, None)
            names = table.column_names
            if len(names) != len(set(names)):
                return None
            rows = []
            for position, variable in enumerate(names, 1):
                origin_type, source_type = define_variables.get(variable, (None, None))
                cells = {
                    "variable_name": variable,
                    "define_variable_name": variable if variable in define_variables else None,
                    "define_variable_origin_type": origin_type,
                    "define_variable_source_type": source_type,
                    "define_variable_label": None,
                }
                if predicate(cells):
                    observed[filename, variable] = (position, cells)
                    rows.append({
                        "variable_name": variable, "variable_order_number": position,
                        "values": {key: cells[key] for key in outputs},
                    })
            if rows:
                if sensitivity == "Dataset":
                    findings[filename] = [{
                        "failing_row_numbers": [], "values": {}, "variable_findings": rows,
                    }]
                else:
                    findings[filename] = rows
    except (OSError, ValueError, KeyError, TypeError, IndexError, ElementTree.ParseError):
        return None
    if not findings:
        return None
    # Annotation verification: each error group cites exactly one
    # violating variable, and every cited field value matches verbatim.
    groups = {}
    header = validation.get(1, {})
    columns = {label: key for key, label in header.items() if isinstance(label, str)}
    required = ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value")
    if not all(name in columns for name in required):
        return None
    for row in sorted(r for r in validation if r != 1):
        cells = validation[row]
        if not any(cells.get(columns[name]) not in (None, "") for name in required):
            continue
        key = (cells.get(columns["Sheet"]), cells.get(columns["Error group"]))
        groups.setdefault(key, []).append({
            "level": cells.get(columns["Error level"]),
            "position": cells.get(columns["Row num"]),
            "variable": cells.get(columns["Variable"]),
            "value": cells.get(columns["Error value"]),
        })
    if not groups:
        return None
    expected_level = "Dataset" if sensitivity == "Dataset" else "Variable"
    seen = set()
    conflicts = []
    for (filename, _), rows in sorted(groups.items(), key=lambda item: str(item[0])):
        values = {row["variable"]: row["value"] for row in rows}
        if len(values) != len(rows):
            return None
        variable = values.get("variable_name")
        identity = (filename, variable if isinstance(variable, str) else None)
        if identity not in observed or identity in seen:
            return None
        for row in rows:
            if row["level"] != expected_level or row["position"] not in (None, "", "N/A"):
                return None
        seen.add(identity)
        _, cells = observed[identity]
        for key, raw in values.items():
            if key not in cells:
                return None
            annotated = None if raw in (None, "") else raw
            expected = cells[key]
            if type(expected) is not type(annotated) or expected != annotated:
                conflicts.append(f"{filename}:{variable}:{key} expected {expected!r}, annotated {raw!r}")
    if seen != observed.keys():
        return None
    return findings, "; ".join(conflicts)



def _nci_ext_code(node):
    """The first direct nci:ExtCodeID Alias name of a Define node."""
    for child in node:
        if _local_name(child.tag) == "Alias" and child.get("Context") == "nci:ExtCodeID":
            return child.get("Name")
    return None


def _define_item_rows(path):
    """One row per ItemGroupDef ItemRef, with codelist coded values joined by commas."""
    root = ElementTree.parse(Path(path)).getroot()
    itemdefs = {}
    codelists = {}
    groups = []
    for node in root.iter():
        local = _local_name(node.tag)
        if local == "ItemDef" and node.get("OID"):
            itemdefs[node.get("OID")] = node
        elif local == "CodeList" and node.get("OID"):
            codelists[node.get("OID")] = node
        elif local == "ItemGroupDef":
            groups.append(node)
    result = {}
    for group in groups:
        name = group.get("Name")
        if not name or name in result:
            raise ValueError("missing or ambiguous ItemGroupDef")
        rows = []
        for ref in group.findall(f"{_ODM}ItemRef"):
            item = itemdefs.get(ref.get("ItemOID"))
            if item is None or not item.get("Name"):
                continue
            joined = None
            codelist_oid = None
            for child in item:
                if _local_name(child.tag) == "CodeListRef":
                    codelist_oid = child.get("CodeListOID")
                    break
            codelist = codelists.get(codelist_oid) if codelist_oid else None
            coded_codes = None
            ccode = None
            if codelist is not None:
                values = []
                coded_codes = []
                for term in codelist:
                    if _local_name(term.tag) in ("CodeListItem", "EnumeratedItem"):
                        values.append(term.get("CodedValue", ""))
                        coded_codes.append(_nci_ext_code(term))
                joined = ",".join(values)
                ccode = _nci_ext_code(codelist)
            rows.append({
                "define_variable_name": item.get("Name"),
                "define_variable_role": ref.get("Role"),
                "define_variable_codelist_coded_values": joined,
                "define_variable_codelist_coded_codes": coded_codes,
                "define_variable_ccode": ccode,
                "define_origin": {"item_group_oid": group.get("OID"), "item_oid": item.get("OID")},
            })
        result[name.upper()] = rows
    return result



def define_variable_value_expectation(rule, sheets, validation, row_maps, metadata, applicable, references):
    """Independent expectation for the adopted Define-variable value-check shape."""
    if (rule.get("Rule Type") != "Value Check against Define XML Variable"
            or rule.get("Sensitivity") != "Record" or rule.get("Match Datasets")
            or rule.get("Grouping_Variables")):
        return None
    operations = rule.get("Operations")
    if not isinstance(operations, list) or len(operations) != 1:
        return None
    operation = operations[0]
    identifier = operation.get("id")
    if (not isinstance(operation, dict) or operation.get("operator") != "define_variable_metadata"
            or operation.get("attribute_name") != "define_variable_is_collected"
            or not isinstance(identifier, str) or not identifier.startswith("$")
            or not isinstance(operation.get("name"), str)):
        return None
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if outputs != ["variable_name", "variable_value", "define_variable_is_collected"]:
        return None
    paths = [p for ref in references if ref["id"] == "define" for p in ref.get("files", [])]
    if len(paths) != 1:
        return None
    try:
        root = ElementTree.parse(Path(paths[0])).getroot()
        itemdefs = {node.get("OID"): node for node in root.iter()
                    if _local_name(node.tag) == "ItemDef" and node.get("OID")}
        groups = {node.get("Name", "").upper(): node for node in root.iter()
                  if _local_name(node.tag) == "ItemGroupDef"}

        used = {ns for node in root.iter() for ns, _label in _DEFINE_TYPES if node.tag.startswith(ns)}
        if len(used) > 1:
            return None
        namespace, collected_type = next((pair for pair in _DEFINE_TYPES if pair[0] in used), _DEFINE_TYPES[1])

        def collected(dataset, variable):
            group = groups.get(dataset.upper())
            if group is None:
                return None
            for ref in group.findall(f"{_ODM}ItemRef"):
                item = itemdefs.get(ref.get("ItemOID"))
                if item is None or item.get("Name") != variable:
                    continue
                origin = next((child for child in item
                               if child.tag.startswith(namespace) and _local_name(child.tag) == "Origin"), None)
                origin_type = origin.get("Type") if origin is not None else None
                return origin_type == collected_type if origin_type is not None else None
            return None

        check = rule.get("Check", {})
        leaves = check.get("all") if isinstance(check, dict) else None
        if not isinstance(leaves, list):
            return None
        suffix_leaf = next((leaf for leaf in leaves if leaf.get("name") == "variable_name"
                            and leaf.get("operator") == "suffix_equal_to"), None)
        value_leaf = next((leaf for leaf in leaves if leaf.get("name") == "variable_value"
                           and leaf.get("operator") == "non_empty"), None)
        flag_leaf = next((leaf for leaf in leaves if leaf.get("name") == identifier
                          and leaf.get("operator") == "equal_to"), None)
        if (suffix_leaf is None or value_leaf is None or flag_leaf is None
                or str(flag_leaf.get("value")).lower() != "false"
                or type(suffix_leaf.get("suffix")) is not int
                or not isinstance(suffix_leaf.get("value"), str)):
            return None
        width, suffix = suffix_leaf["suffix"], suffix_leaf["value"]
        findings = {}
        for filename in applicable:
            table = dataset_table(sheets, filename, None)
            domain = metadata[filename].get("domain")
            wanted = operation["name"]
            variable = domain + wanted[2:] if wanted.startswith("--") and domain else wanted
            if (variable not in table.column_names or len(variable) < width
                    or variable[-width:] != suffix):
                continue
            flag = collected(filename.removesuffix(".xpt"), variable)
            if flag is not False:
                continue
            cells = table[variable].to_pylist()
            rows = []
            for index, cell in enumerate(cells, 1):
                if cell not in (None, ""):
                    rows.append({"row_number": index, "variable_name": variable, "values": {
                        "variable_name": variable,
                        "variable_value": cell,
                        "define_variable_is_collected": False,
                    }})
            if rows:
                findings[filename] = rows
    except (OSError, ValueError, KeyError, TypeError, ElementTree.ParseError):
        return None
    if not findings:
        return None
    # Cross-check annotated values.  This published shape annotates the
    # variable-cell evidence at Dataset level; its Row num is the worksheet
    # column ordinal, not a data row, so location is corroborated by the
    # variable name and values rather than converted through row_maps.
    header = {value: column for column, value in validation.get(1, {}).items()}
    fields = ("Error group", "Sheet", "Row num", "Variable", "Error value")
    if not validation or not set(fields) <= header.keys():
        return None
    notes = {}
    for number, row in sorted(validation.items()):
        if number == 1:
            continue
        group, table, position, key, value = (row.get(header[field]) for field in
                                              ("Error group", "Sheet", "Row num", "Variable", "Error value"))
        if all(item in (None, "") for item in (group, table, position, key, value)):
            continue
        if table not in findings or key not in outputs:
            return None
        notes.setdefault((table, group), {})[key] = value
    expected_groups = {}
    for table, rows in findings.items():
        variable = rows[0]["variable_name"]
        if any(item["variable_name"] != variable or item["values"] != rows[0]["values"] for item in rows):
            return None  # repeated-row attribution needs row-level annotations this shape does not carry
        expected_groups[table] = rows[0]["values"]
    if {table for table, _ in notes} != set(expected_groups):
        return None
    for (table, _), values in notes.items():
        expected = expected_groups[table]
        for name, raw in values.items():
            actual = expected[name]
            agrees = (str(raw).lower() == str(actual).lower() if type(actual) is bool else raw == actual)
            if not agrees:
                return None
    return findings

def define_item_expectation(rule, sheets, validation, row_maps, metadata, applicable, references):
    """Independent Record expectation for Define Item Metadata Check row spaces."""
    if (rule.get("Rule Type") not in ("Define Item Metadata Check", "Define Item Metadata Check against Library Metadata")
            or rule.get("Sensitivity") != "Record"
            or rule.get("Match Datasets") or rule.get("Grouping_Variables")):
        return None
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if (not isinstance(outputs, list) or not outputs
            or not set(outputs) <= {"define_variable_name", "define_variable_role", "library_variable_role",
                                    "define_variable_codelist_coded_values", "define_variable_codelist_coded_codes"}
            or len(set(outputs)) != len(outputs) or not isinstance(rule.get("Check"), dict)):
        return None
    paths = [p for ref in references if ref["id"] == "define" for p in ref.get("files", [])]
    if len(paths) != 1:
        return None
    try:
        from published_row_eval import (
            _ct_context, _library_documents, _library_variable_lookup_any,
            check_rowspace_states, evaluate_operations, operation_columns,
        )
        from published_rowspace import LIST, TEXT, Column, RowSpace
        by_dataset = _define_item_rows(paths[0])
    except (OSError, ValueError, KeyError, TypeError, ElementTree.ParseError):
        return None
    findings = {}
    observed = {}
    role_library = _library_documents(references) if "library_variable_role" in outputs else None
    if "library_variable_role" in outputs and role_library is None:
        return None
    for filename in applicable:
        dataset = filename.removesuffix(".xpt").upper()
        rows = by_dataset.get(dataset)
        if rows is None:
            return None
        rowspace = RowSpace({
            "define_variable_name": Column([row["define_variable_name"] for row in rows], TEXT),
            "define_variable_role": Column([row["define_variable_role"] for row in rows], TEXT),
            "define_variable_codelist_coded_values": Column(
                [row["define_variable_codelist_coded_values"] for row in rows], TEXT),
            "define_variable_codelist_coded_codes": Column(
                [row["define_variable_codelist_coded_codes"] for row in rows], LIST),
            "define_variable_ccode": Column([row["define_variable_ccode"] for row in rows], TEXT),
        }, len(rows))
        if role_library is not None:
            lookup = _library_variable_lookup_any(*role_library, dataset, metadata[filename].get("class"))
            roles = [lookup(row["define_variable_name"]).get("role") for row in rows]
            for row, role in zip(rows, roles, strict=True):
                row["library_variable_role"] = role
            rowspace = rowspace.with_columns({"library_variable_role": Column(roles, TEXT)})
        operations = rule.get("Operations") or []
        if operations:
            tables = {name: dataset_table(sheets, name, None) for name in metadata if name in sheets}
            documents = _library_documents(references)
            ct = _ct_context(sheets, references)
            if documents is None or ct is None or any(name not in tables for name in applicable):
                return None
            ig, model = documents
            bindings = evaluate_operations(operations, filename, tables, metadata,
                                           ig=ig, model=model, ct=ct, references=references)
            if bindings is None:
                return None
            projected = operation_columns(bindings, rowspace.num_rows)
            if projected is None:
                return None
            rowspace = rowspace.with_columns(projected)
        states = check_rowspace_states(rule["Check"], metadata[filename].get("domain"), rowspace)
        if states is None or any(state is None for state in states):
            return None
        found = []
        for position, state in enumerate(states, 1):
            if state is not True:
                continue
            row = rows[position - 1]
            item = {"variable_name": row["define_variable_name"], "variable_order_number": position,
                    "values": {key: row[key] for key in outputs},
                    "define_origin": dict(row["define_origin"])}
            found.append(item)
            observed[filename, row["define_variable_name"]] = item
        if found:
            findings[filename] = found
    if not findings:
        return None
    # Verify the nonblank annotation values against the independently
    # failing item rows; Row num is not meaningful in this metadata row space.
    header = {value: column for column, value in validation.get(1, {}).items()}
    fields = ("Error group", "Sheet", "Error level", "Variable", "Error value")
    if not validation or not set(fields) <= header.keys():
        return None
    groups = {}
    for number, row in sorted(validation.items()):
        if number == 1:
            continue
        values = [row.get(header[field]) for field in fields]
        if all(value in (None, "") for value in values):
            continue
        group, table, level, variable, value = values
        if group in (None, "") or str(level).strip().lower() != "variable":
            return None
        groups.setdefault((table, group), {})[variable] = value
    seen = set()
    conflicts = []
    for (table, _), values in groups.items():
        name = values.get("define_variable_name")

        def value_agrees(key, raw, actual):
            agrees = raw == actual
            if (not agrees and isinstance(actual, list) and len(actual) == 1
                    and raw == actual[0]):
                agrees = True
            if (not agrees and key == "define_variable_codelist_coded_values"
                    and isinstance(raw, str) and isinstance(actual, str)
                    and not raw.startswith('"') and raw.endswith('"') and raw.count('"') == 1):
                agrees = raw[:-1] == actual
            return agrees

        if name is not None:
            identity = (table, name)
            if identity not in observed:
                return None
            candidates = [identity]
        else:
            candidates = []
            for identity, item in observed.items():
                if identity[0] != table:
                    continue
                expected = item["values"]
                if all(key in expected and value_agrees(key, raw, expected[key])
                       for key, raw in values.items() if raw not in (None, "")):
                    candidates.append(identity)
            if len(candidates) != 1:
                return None
        identity = candidates[0]
        seen.add(identity)
        expected = observed[identity]["values"]
        for key, raw in values.items():
            if key not in expected or raw in (None, ""):
                continue
            if not value_agrees(key, raw, expected[key]):
                conflicts.append(f"{table}:{identity[1]}:{key} expected {expected[key]!r}, annotated {raw!r}")
    if seen != set(observed):
        return None
    return findings, "; ".join(conflicts)

def define_presence_expectation(rule, validation, metadata, references):
    if (rule.get("Rule Type") != "Domain Presence Check against Define XML"
            or rule.get("Sensitivity") != "Record"
            or rule.get("Scope") != {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}}
            or rule.get("Match Datasets") or rule.get("Operations") or rule.get("Grouping_Variables")):
        return None
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    check = rule.get("Check", {})
    if not isinstance(check, dict) or set(check) != {"all"} or not isinstance(check["all"], list):
        return None
    leaves = check["all"]
    if len(leaves) != 3 or not all(isinstance(leaf, dict) and isinstance(leaf.get("name"), str)
                                  for leaf in leaves):
        return None
    by_name = {leaf["name"]: leaf for leaf in leaves}
    subject = by_name.get("define_dataset_name", {})
    dataset = subject.get("value")
    source_values = {"define_dataset_name": dataset, "define_dataset_has_no_data": False, "filename": None}
    if (not isinstance(dataset, str) or not dataset or not dataset.isascii()
            or subject != {"name": "define_dataset_name", "operator": "equal_to",
                           "value": dataset, "value_is_literal": True}
            or subject["value_is_literal"] is not True
            or set(by_name) != source_values.keys()
            or by_name["filename"] != {"name": "filename", "operator": "empty"}
            or by_name["define_dataset_has_no_data"] != {
                "name": "define_dataset_has_no_data", "operator": "equal_to", "value": False,
            }
            or by_name["define_dataset_has_no_data"]["value"] is not False
            or not isinstance(outputs, list) or not all(isinstance(key, str) for key in outputs)
            or not set(outputs) <= source_values.keys() or len(set(outputs)) != len(outputs)):
        return None
    paths = [p for ref in references if ref["id"] == "define" for p in ref.get("files", [])]
    if len(paths) != 1 or not all(name.endswith(".xpt") for name in metadata):
        return None
    if dataset.upper() in {name.removesuffix(".xpt").upper() for name in metadata}:
        return None
    try:
        root = ElementTree.parse(Path(paths[0])).getroot()
    except (OSError, ElementTree.ParseError):
        return None
    groups = root.findall(".//{http://www.cdisc.org/ns/odm/v1.3}ItemGroupDef")
    matches = [group for group in groups if group.get("Name", "").upper() == dataset.upper()]
    if len(matches) != 1:
        return None
    match, = matches
    oid = match.get("OID")
    if (match.get("Name") != dataset or not oid or sum(group.get("OID") == oid for group in groups) != 1
            or any(key.endswith("}HasNoData") and value == "Yes" for key, value in match.attrib.items())):
        return None
    if not _annotations_agree(validation, dataset, metadata):
        return None
    return [{"item_group_oid": oid, "dataset_name": dataset, "source_input_index": None,
             "values": {key: source_values[key] for key in outputs}}]


def _annotations_agree(validation, dataset, metadata):
    if not validation:
        return False
    header = {value: column for column, value in validation.get(1, {}).items()}
    fields = ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value")
    if not set(fields) <= header.keys():
        return False
    expected = {"define_dataset_name": dataset, "define_dataset_has_no_data": "false", "filename": None}
    notes = {}
    for index, row in validation.items():
        if index == 1:
            continue
        group, name, level, position, key, value = (row.get(header[field]) for field in fields)
        if all(item in (None, "") for item in (group, name, level, position, key, value)):
            continue
        if (name not in metadata or group in (None, "") or str(level).lower() != "dataset"
                or position not in (None, "", "N/A") or key not in expected or value != expected[key]):
            return False
        note_group, values = notes.setdefault(name, (group, set()))
        if group != note_group or key in values:
            return False
        values.add(key)
    # Each worksheet repeats the same ItemGroupDef annotation. The
    # submission-level finding is identified by the Define OID, not the sheet.
    return notes.keys() == metadata.keys() and all(values == expected.keys() for _, values in notes.values())


def _local_name(tag):
    return tag.rsplit("}", 1)[-1]


def _local_attribute(node, name):
    for key, value in node.attrib.items():
        if _local_name(key) == name:
            return value
    return None


def _define_document(path):
    """Parse the Define declarations needed by dataset-contents evaluation."""
    root = ElementTree.parse(Path(path)).getroot()
    itemdefs = {}
    groups = []
    value_lists = {}
    for node in root.iter():
        local = _local_name(node.tag)
        if local == "ItemDef" and node.get("OID"):
            itemdefs[node.get("OID")] = node
        elif local == "ItemGroupDef":
            groups.append(node)
        elif local == "ValueListDef" and node.get("OID"):
            value_lists[node.get("OID")] = node
    parsed_groups = {}
    for group in groups:
        name = group.get("Name")
        if not name or name in parsed_groups:
            raise ValueError("missing or ambiguous ItemGroupDef name")
        keyed = []
        for ref in group.findall(f"{_ODM}ItemRef"):
            text = ref.get("KeySequence")
            if text is None:
                continue
            if not text.isascii() or not text.isdigit() or int(text) < 1:
                raise ValueError("invalid KeySequence")
            item = itemdefs.get(ref.get("ItemOID"))
            if item is None or not item.get("Name"):
                continue
            keyed.append((int(text), item.get("Name")))
        keyed.sort()
        if any(left[0] == right[0] for left, right in zip(keyed, keyed[1:])):
            raise ValueError("duplicate KeySequence")
        class_name = None
        for child in group:
            if _local_name(child.tag) == "Class":
                class_name = child.get("Name")
                break
        value_list_oid = None
        qval_oid = None
        for ref in group.findall(f"{_ODM}ItemRef"):
            item = itemdefs.get(ref.get("ItemOID"))
            if item is not None and item.get("Name") == "QVAL":
                qval_oid = item.get("OID")
                for child in item:
                    if _local_name(child.tag) == "ValueListRef":
                        value_list_oid = child.get("ValueListOID")
                        break
                break
        parsed_groups[name] = {
            "oid": group.get("OID"), "class": class_name,
            "is_non_standard": _local_attribute(group, "IsNonStandard"),
            "keys": [name for _, name in keyed], "key_pairs": list(keyed), "qval_oid": qval_oid,
            "value_list_oid": value_list_oid,
        }
    parsed_lists = {}
    for oid, value_list in value_lists.items():
        items = []
        for ref in value_list.findall(f"{_ODM}ItemRef"):
            item = itemdefs.get(ref.get("ItemOID"))
            items.append({
                "key_sequence": ref.get("KeySequence"),
                "exists": item is not None,
                "name": item.get("Name") if item is not None else None,
            })
        parsed_lists[oid] = items
    return parsed_groups, parsed_lists


def _canonical_library_class(name):
    upper = name.upper()
    return "SPECIAL PURPOSE" if upper in ("SPECIAL-PURPOSE", "SPECIAL-PURPOSE DATASETS") else upper


def _library_domain_names(ig, domain_class=None):
    selected = None
    if domain_class is not None:
        wanted = _canonical_library_class(domain_class)
        for cls in ig.get("classes") or []:
            if _canonical_library_class(str(cls.get("name", "")).replace("-", " ")) == wanted:
                selected = str(cls.get("name", "")).replace("-", " ").upper()
                break
        if selected is None:
            return []
    names = []
    for cls in ig.get("classes") or []:
        class_name = str(cls.get("name", "")).replace("-", " ").upper()
        for dataset in cls.get("datasets") or []:
            if selected is None or class_name == selected:
                name = dataset.get("name")
                if isinstance(name, str):
                    names.append(name.upper())
    return names


def _contents_expand(name, domain):
    return domain + name[2:] if isinstance(name, str) and name.startswith("--") and domain else name


def _contents_dataset_leaf(leaf, domain, row, columns, derived, operations):
    if not isinstance(leaf, dict):
        return None
    if len(leaf) == 1:
        mode, children = next(iter(leaf.items()))
        if mode in ("all", "any") and isinstance(children, list) and children:
            states = [_contents_dataset_leaf(child, domain, row, columns, derived, operations)
                      for child in children]
            if None in states:
                return None
            return all(states) if mode == "all" else any(states)
        if mode == "not":
            state = _contents_dataset_leaf(children, domain, row, columns, derived, operations)
            return None if state is None else not state
    name, operator = leaf.get("name"), leaf.get("operator")
    if not isinstance(name, str):
        return None
    expanded = _contents_expand(name, domain)
    if operator == "not_exists" and set(leaf) == {"name", "operator"}:
        return expanded not in columns
    if operator == "exists" and set(leaf) == {"name", "operator"}:
        return expanded in columns
    if operator == "equal_to" and set(leaf) in (
            {"name", "operator", "value"}, {"name", "operator", "value", "value_is_literal"}):
        if name in operations:
            actual = operations[name]
        elif name in derived:
            actual = derived[name]
        elif expanded in columns:
            actual = columns[expanded][row]
        else:
            return None
        return type(actual) is type(leaf.get("value")) and actual == leaf.get("value")
    if operator == "is_contained_by" and isinstance(leaf.get("value"), str):
        members = operations.get(leaf["value"])
        if not isinstance(members, list) or expanded not in columns:
            return None
        cell = columns[expanded][row]
        return cell is not None and cell in members
    return None


def _dataset_output_value(values):
    """The engine's nested Dataset output value for one projected column."""
    cells = [(value, row) for row, value in enumerate(values, 1) if value not in (None, "")]
    groups = {}
    for value, row in cells:
        groups.setdefault(str(value), []).append(row)
    ordered = list(groups.items())
    contributions = [{"value": value, "row_numbers": rows} for value, rows in ordered]
    joined = ", ".join(value.replace("\\", "\\\\").replace(",", "\\,") for value, _ in ordered)
    return {"value": joined, "contributions": contributions}


def _contents_bool_text(value):
    if value in (False, "0", "false", "False"):
        return False
    if value in (True, "1", "true", "True"):
        return True
    return value


def _contents_annotations_agree(validation, row_maps, findings, sensitivity):
    """Verify authored contents annotations against independently built findings."""
    if not validation or 1 not in validation:
        return False
    header = {text: column for column, text in validation[1].items()}
    required = ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value")
    if not all(name in header for name in required):
        return False
    groups = {}
    for number, row in validation.items():
        if number == 1 or all(value in (None, "") for value in row.values()):
            continue
        key = (row.get(header["Sheet"]), row.get(header["Error group"]))
        variable = row.get(header["Variable"])
        if not isinstance(variable, str) or not variable:
            return False
        groups.setdefault(key, {})[variable] = row
    expected_count = sum(len(rows) for rows in findings.values()) if sensitivity == "Record" else len([
        rows for rows in findings.values() if rows])
    if len(groups) != expected_count:
        return False
    seen = set()
    for (filename, _), rows in groups.items():
        first = next(iter(rows.values()))
        level = str(first.get(header["Error level"])).strip().lower()
        position = first.get(header["Row num"])
        values = {name: row.get(header["Error value"]) for name, row in rows.items()}
        values = {name: _contents_bool_text(value) for name, value in values.items()}
        if sensitivity == "Record":
            if level != "variable" or not isinstance(position, (int, float, Decimal)) \
                    or int(position) != position:
                return False
            try:
                row_number = row_maps[filename].index(int(position)) + 1
            except (KeyError, ValueError):
                return False
            finding = next((item for item in findings.get(filename, [])
                            if item["row_number"] == row_number), None)
            if finding is None or (filename, row_number) in seen:
                return False
            expected = finding["values"]
            seen.add((filename, row_number))
        else:
            if level not in ("dataset", "variable") or position not in (None, "", "N/A"):
                return False
            finding = next(iter(findings.get(filename, [])), None)
            if finding is None or filename in seen:
                return False
            expected = {name: nested["value"] for name, nested in finding["values"].items()}
            seen.add(filename)
        if set(values) != set(expected):
            return False
        for name, annotated in values.items():
            actual = expected[name]
            if annotated in ("[ABSENT]", "Not in dataset"):
                annotated = "Not in dataset"
            if annotated != actual:
                return False
    return True


def define_contents_expectation(rule, sheets, validation, row_maps, metadata, applicable, references):
    """Independent `Dataset Contents Check against Define XML` expectation.

    Supports the adopted Define contents shapes: Dataset-sensitivity
    custom-domain/topic-variable and non-standard-domain checks, and
    Record-sensitivity key-sequence uniqueness, including supplemental
    `QVAL` value-list keys projected onto their parent rows.
    """
    sensitivity = rule.get("Sensitivity")
    if (rule.get("Rule Type") != "Dataset Contents Check against Define XML"
            or sensitivity not in ("Dataset", "Record") or rule.get("Match Datasets")
            or rule.get("Grouping_Variables")):
        return None
    defines = [path for ref in references if ref.get("id") == "define" for path in ref.get("files", [])]
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if (len(defines) != 1 or not isinstance(outputs, list)
            or not all(isinstance(output, str) and output for output in outputs)
            or len(outputs) != len(set(outputs)) or not applicable):
        return None
    try:
        define_groups, value_lists = _define_document(defines[0])
    except (OSError, ValueError, ElementTree.ParseError):
        return None

    if sensitivity == "Record":
        if rule.get("Operations"):
            return None
        check = rule.get("Check")
        leaves = check.get("all") if isinstance(check, dict) and set(check) == {"all"} else None
        if (not isinstance(leaves, list) or len(leaves) != 1 or leaves[0] != {
            "name": "define_key_sequence_is_unique", "operator": "equal_to", "value": False,
        } or outputs != ["define_dataset_key_sequence", "define_key_sequence_is_unique"]):
            return None
        try:
            from published_join_expectation import _bind_supplemental, _project_supp_qualifier
            findings = {}
            for filename in applicable:
                table = dataset_table(sheets, filename, None)
                domain = metadata[filename].get("domain")
                group = define_groups.get(domain)
                if not isinstance(domain, str) or group is None:
                    return None
                key_names = list(group["keys"])
                virtual_names = []
                projected = {}
                kind = metadata[filename].get("derived_attributes", {}).get(
                    "dataset_kind", {}).get("value")
                if kind != "supplemental":
                    contributors = []
                    for other, item in metadata.items():
                        attrs = item.get("derived_attributes", {})
                        if (other == filename or attrs.get("dataset_kind", {}).get("value") != "supplemental"
                                or attrs.get("parent_domain", {}).get("value") != domain):
                            continue
                        supp_group = define_groups.get(item.get("domain"))
                        list_oid = supp_group and supp_group.get("value_list_oid")
                        items = value_lists.get(list_oid, []) if list_oid else []
                        keyed = []
                        for entry in items:
                            text = entry.get("key_sequence")
                            if not entry.get("exists") or text is None:
                                continue
                            if not text.isascii() or not text.isdigit() or int(text) < 1 \
                                    or not isinstance(entry.get("name"), str):
                                raise ValueError("invalid virtual KeySequence")
                            keyed.append((int(text), entry["name"]))
                        if keyed:
                            contributors.append((other, keyed))
                    if len(contributors) > 1:
                        return None
                    if contributors:
                        other, keyed = contributors[0]
                        supp = dataset_table(sheets, other, None)
                        binding = _bind_supplemental(table, supp, domain)
                        if binding is None:
                            return None
                        existing = set(key_names)
                        merged = list(group["key_pairs"])
                        for ordinal, name in keyed:
                            if name in existing:
                                continue
                            virtual_names.append(name)
                            merged.append((ordinal, name))
                        merged.sort()
                        key_names = [name for _, name in merged]
                        for name in virtual_names:
                            if name in table.column_names:
                                continue
                            projection = _project_supp_qualifier(table, binding, domain, name)
                            if projection is None:
                                return None
                            projected[name] = projection[0]
                columns = {name: table[name].to_pylist() for name in table.column_names}
                columns.update(projected)
                if any(name not in columns for name in key_names):
                    return None
                tuples = [tuple(columns[name][row] for name in key_names)
                          for row in range(table.num_rows)]
                from collections import Counter
                counts = Counter(tuples)
                key_text = ",".join(key_names) if key_names else None
                rows = []
                for row, key in enumerate(tuples, 1):
                    unique = counts[key] == 1 if key_names else True
                    if unique is False:
                        rows.append({"row_number": row, "values": {
                            "define_dataset_key_sequence": key_text,
                            "define_key_sequence_is_unique": False,
                        }})
                if rows:
                    findings[filename] = rows
        except (KeyError, TypeError, ValueError, IndexError):
            return None
        if not findings or not _contents_annotations_agree(
                validation, row_maps, findings, sensitivity):
            return None
        return findings

    operations = rule.get("Operations") or []
    if not isinstance(operations, list):
        return None
    libraries = [ref for ref in references if re.fullmatch(r"sdtmig-\d+-\d+", ref.get("id", ""))]
    if len(libraries) != 1 or not libraries[0].get("files"):
        return None
    try:
        ig = json.loads(Path(libraries[0]["files"][0]).read_bytes())
    except (OSError, ValueError, IndexError):
        return None
    try:
        findings = {}
        library_domains = set(_library_domain_names(ig))
        for filename in applicable:
            table = dataset_table(sheets, filename, None)
            domain = metadata[filename].get("domain")
            group = define_groups.get(domain)
            if not isinstance(domain, str) or group is None:
                return None
            bound = {}
            for operation in operations:
                if not isinstance(operation, dict) or not isinstance(operation.get("id"), str):
                    return None
                opid = operation["id"]
                if operation.get("operator") == "domain_is_custom" \
                        and set(operation) == {"operator", "id"}:
                    bound[opid] = domain.upper() not in library_domains
                elif operation.get("operator") == "standard_domains" \
                        and set(operation) <= {"operator", "id", "domain_class"}:
                    bound[opid] = _library_domain_names(ig, operation.get("domain_class"))
                else:
                    return None
            columns = {name: table[name].to_pylist() for name in table.column_names}
            derived = {
                "define_dataset_class": group["class"],
                "define_dataset_is_non_standard": group["is_non_standard"],
            }
            states = []
            for row in range(table.num_rows):
                domain_value = columns.get("DOMAIN", [None] * table.num_rows)[row]
                derived["domain"] = domain_value if domain_value is not None else domain
                state = _contents_dataset_leaf(
                    rule.get("Check"), domain, row, columns, derived, bound)
                if state is None:
                    return None
                states.append(state)
            failing = [row + 1 for row, state in enumerate(states) if state is True]
            if not failing:
                continue
            values = {}
            for output in outputs:
                expanded = _contents_expand(output, domain)
                if output == "domain":
                    output_values = [columns["DOMAIN"][row] if "DOMAIN" in columns else domain
                                     for row in range(table.num_rows)]
                elif output in derived:
                    output_values = [derived[output]] * table.num_rows
                elif expanded in columns:
                    output_values = columns[expanded]
                elif any(isinstance(leaf, dict) and leaf.get("name") == output
                         and leaf.get("operator") == "not_exists"
                         for leaf in (rule.get("Check", {}).get("all") or [])):
                    output_values = ["Not in dataset"] * table.num_rows
                else:
                    return None
                values[expanded if output.startswith("--") else output] = _dataset_output_value(output_values)
            findings[filename] = [{
                "failing_row_numbers": failing,
                "values": values,
            }]
    except (KeyError, TypeError, ValueError, IndexError):
        return None
    if not findings or not _contents_annotations_agree(validation, row_maps, findings, sensitivity):
        return None
    return findings

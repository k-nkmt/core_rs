"""Expected Record findings for an independently resolvable Basic join."""

import re
from collections import Counter
from decimal import Decimal, InvalidOperation
from math import isnan
from pathlib import Path

import pyarrow as pa

from published_comparison import equal, json_list_agrees, source_number_agrees, validation_groups
from published_inputs import dataset_table, declarations
from published_record_expectation import _has_absence_guard
from published_row_eval import (
    _expand, _enumerated_suffix, _ig_document, _split_dollar_rows, check_rowspace_states,
    _rust_f64_display, evaluate_operations, evaluate_table_leaf, operation_columns, study_day_difference,
    table_leaf_column_names,
)
from published_rowspace import INT, TEXT, Column, RowSpace


def rebased_table_eval(left, right, match_name, pairs):
    """Whole-table leaf evaluation scoped to the original source tables.

    Mirrors the engine's matched-pipeline contract: every column of one
    counting leaf must resolve to the same original table — left-first
    for unqualified names, an explicit `{match}.` qualifier for the
    right — the leaf evaluates over that table's own rows rather than
    the multiplied join copies, and outcomes project back per pair
    through the originating coordinate.  Mixed-source leaves are an
    engine `unsupported` diagnostic, a missing key column an evaluation
    error, and a right-side leaf on a left-join miss is undecided — all
    three abstain here.
    """
    prefix = f"{match_name}."

    def evaluate(leaf, domain):
        names = table_leaf_column_names(leaf, domain)
        if names is None:
            return None
        side = None
        for name in names:
            if name.startswith("$"):
                return None
            if name.startswith(prefix) and name not in left.columns:
                this = "right"
            elif name in left.columns:
                this = "left"
            elif name in right.columns:
                this = "right"
            else:
                continue  # no side evidence; binding below abstains on the miss
            if side is None:
                side = this
            elif side != this:
                return None  # mixed sources are unsupported in the engine
        if side is None:
            side = "left"
        source = left if side == "left" else right
        columns = {}
        for name in names:
            physical = name
            if side == "right" and name.startswith(prefix) and name not in left.columns:
                physical = name[len(prefix):]
            if physical not in source.columns:
                return None
            columns[name] = source.columns[physical]
        states = evaluate_table_leaf(leaf, domain, columns, source.num_rows)
        if states is None:
            return None
        projected = []
        for left_row, right_row in pairs:
            origin = left_row if side == "left" else right_row
            projected.append(states[origin] if origin is not None else None)
        return projected

    return evaluate


def _child_definition(rule):
    specs = rule.get("Match Datasets")
    if (rule.get("Rule Type") != "Record Data" or rule.get("Sensitivity") != "Record"
            or rule.get("Grouping_Variables") or not isinstance(specs, list) or not specs
            or not all(isinstance(spec, dict) and spec.keys() == {"Name", "Child", "Keys"}
                       and spec["Child"] is True and spec["Name"] in ("SUPP--", "CO", "RELREC")
                       for spec in specs)):
        return None
    names = [spec["Name"] for spec in specs]
    if len(set(names)) != len(names):
        return None
    ops = rule.get("Operations", [])
    if not ops and all(spec["Keys"] == ["USUBJID"] for spec in specs):
        check = {"all": [
            {"name": "IDVAR", "operator": "non_empty"},
            {"name": "IDVARVAL", "operator": "non_empty"},
            {"name": "IDVARVAL", "operator": "not_equal_to", "value": "IDVAR",
             "value_is_reference": True, "type_insensitive": True},
        ]}
        if rule.get("Check") == check:
            return names, False
    if len(names) != 1 or not isinstance(ops, list) or len(ops) != 1 or not isinstance(ops[0], dict):
        return None
    name = names[0]
    keys = ["USUBJID", "IDVAR", "IDVARVAL"] if name == "SUPP--" else ["USUBJID"]
    identifier = ops[0].get("id")
    if (specs[0]["Keys"] == keys and isinstance(identifier, str) and identifier.startswith("$")
            and ops[0] == {"id": identifier, "name": "RDOMAIN", "domain": name,
                           "operator": "referenced_domain_variable_names"}
            and rule.get("Check") == {"all": [
                {"name": "RDOMAIN", "operator": "exists"},
                {"name": "IDVAR", "operator": "non_empty"},
                {"name": "IDVAR", "operator": "is_not_contained_by", "value": identifier},
            ]}):
        return names, True
    return None


def child_expectation(rule, sheets, validation, row_maps, metadata, applicable):
    """Check child rows in place; a parent's rows never multiply findings."""
    definition = _child_definition(rule)
    if definition is None:
        return None
    names, schema_only = definition
    required = {"RDOMAIN", "IDVAR"} if schema_only else {"RDOMAIN", "IDVAR", "IDVARVAL", "STUDYID", "USUBJID"}
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if (not isinstance(outputs, list) or any(not isinstance(output, str) or output not in required
                                            for output in outputs)
            or len(outputs) != len(set(outputs))):
        return None
    entries = dict(declarations(sheets))
    kinds = {name: (attrs.get("Dataset Kind") or metadata[name].get("derived_attributes", {})
                    .get("dataset_kind", {}).get("value")) for name, attrs in entries.items()}
    if any(not {1, 2, 3} <= sheets[name].keys() for name in entries):
        return None
    tables = {name: dataset_table(sheets, name, None) for name in entries}
    if any(len(set(table.column_names)) != len(table.column_names) for table in tables.values()):
        return None
    notes, issues, partial = validation_groups(validation, row_maps, sheets)
    if issues or partial or not notes or any(
        note["level"] != "record" or "row" not in note or note["table"] not in applicable
        for note in notes
    ):
        return None
    annotated = {(note["table"], note["row"]): note["values"] for note in notes}
    if len(annotated) != len(notes):
        return None

    findings, seen = {}, set()
    for filename in applicable:
        selector = "SUPP--" if kinds[filename] == "supplemental" else metadata[filename].get("domain")
        target = tables[filename]
        if selector not in names or not required <= set(target.column_names) or target.num_rows == 0:
            return None
        for position, child in enumerate(target.select(sorted(required)).to_pylist(), 1):
            if any(value is not None and (type(value) is not str or not value.isascii())
                   for value in child.values()):
                return None
            rdomain, idvar = child["RDOMAIN"], child["IDVAR"]
            if not idvar or (not schema_only and (not rdomain or not child["IDVARVAL"])):
                continue
            parents = [name for name in entries if rdomain and isinstance(metadata[name].get("domain"), str)
                       and (metadata[name]["domain"].upper() == rdomain.upper() if schema_only else
                            metadata[name]["domain"] == rdomain)
                       and (schema_only or (name != filename and kinds[name] not in
                            ("supplemental", "associated_persons", "associated_persons_split")))]
            if schema_only:
                # Do not assume which schema applies to a split-domain inventory.
                if len(parents) > 1 or idvar != idvar.upper():
                    return None
                columns = tables[parents[0]].column_names if parents else []
                available = {column.upper() for column in columns if not column.startswith("__")
                             and column.lower() not in ("id", "source_filename", "source_row_number", "source_ds")}
                fails = idvar not in available
            else:
                if not parents:
                    continue
                parent = tables[parents[0]]
                columns = [idvar] if idvar in parent.column_names else [
                    column for column in parent.column_names if column.upper() == idvar.upper()
                ]
                if not columns:
                    continue
                if len(columns) != 1 or not {"STUDYID", "USUBJID"} <= set(parent.column_names):
                    return None
                column, = columns
                matches = [
                    row[column] for row in parent.select(list(dict.fromkeys(("STUDYID", "USUBJID", column)))).to_pylist()
                    if all(child[key] and row[key] == child[key] for key in ("STUDYID", "USUBJID"))
                ]
                if any(value is not None and type(value) not in (str, int) for value in matches):
                    return None
                fails = not any(value is not None and str(value) == child["IDVARVAL"] for value in matches)
            if fails:
                key = (filename, position)
                if key not in annotated or any(field not in child or not equal(value, child[field])
                                               for field, value in annotated[key].items()):
                    return None
                seen.add(key)
                findings.setdefault(filename, []).append({
                    "row_number": position, "values": {output: child[output] for output in outputs},
                })
    return findings if seen == annotated.keys() else None


# ---------------------------------------------------------------------------
# Orthogonal Basic-match evaluation
# ---------------------------------------------------------------------------

def _relrec_spec(rule):
    """The relationship-table match shape admitted by the independent evaluator."""
    matches = rule.get("Match Datasets")
    if (rule.get("Rule Type") != "Record Data" or rule.get("Sensitivity") != "Record"
            or rule.get("Grouping_Variables") or rule.get("Operations")
            or not isinstance(matches, list) or len(matches) != 1
            or not isinstance(matches[0], dict)):
        return None
    spec = matches[0]
    if spec.get("Name") != "RELREC" or spec.keys() - {"Name", "Wildcard"}:
        return None
    wildcard = spec.get("Wildcard")
    if wildcard is not None and (not isinstance(wildcard, str)
                                 or not re.fullmatch(r"[A-Z][A-Z0-9]|\*\*|__", wildcard)):
        return ...
    return wildcard


def _relrec_relation_columns(relrec):
    columns = {}
    for name in ("STUDYID", "USUBJID", "RELID", "RDOMAIN", "IDVAR", "IDVARVAL"):
        columns[name] = _text_column(relrec, name)
        if columns[name] is ...:
            return None
    columns["RELTYPE"] = _text_column(relrec, "RELTYPE", required=False)
    if columns["RELTYPE"] is ...:
        return None
    return columns


def _populated_text(values, row):
    value = values[row]
    return value if isinstance(value, str) and value else None


def _relrec_scope(columns, row):
    subject = _populated_text(columns["USUBJID"], row)
    if subject is not None:
        return ("subject", subject)
    reltype_values = columns["RELTYPE"]
    reltype = _populated_text(reltype_values, row) if reltype_values is not None else None
    selector = _populated_text(columns["IDVAR"], row) is not None
    exact_value = _populated_text(columns["IDVARVAL"], row) is not None
    declared_group = reltype in ("ONE", "MANY") and not exact_value
    if selector and (exact_value or declared_group):
        return ("dataset", None)
    return None


def _resolve_dynamic_column(table, name):
    if name in table.column_names:
        return name
    matches = [column for column in table.column_names if column.upper() == name.upper()]
    return matches[0] if len(matches) == 1 else None


def _selector_cell(column, row, expected):
    if column is ...:
        return False
    value = _link_text(column[row])
    return value is not None and value is not ... and _linking_text_equal(value, expected)


def _relrec_edge_links(left_row, right_row, left_link, right_link):
    left_column, left_value = left_link
    right_column, right_value = right_link
    if left_column is None and left_value is None and right_column is None and right_value is None:
        return True
    if left_column is not None and left_value is not None and right_column is None and right_value is None:
        return _selector_cell(left_column, left_row, left_value)
    if left_column is None and left_value is None and right_column is not None and right_value is not None:
        return _selector_cell(right_column, right_row, right_value)
    if None not in (left_column, left_value, right_column, right_value):
        return (_selector_cell(left_column, left_row, left_value)
                and _selector_cell(right_column, right_row, right_value))
    if (left_column is not None and left_value is None
            and right_column is not None and right_value is None):
        left = _link_text(left_column[left_row])
        right = _link_text(right_column[right_row])
        return (left is not None and left is not ... and right is not None and right is not ...
                and _linking_text_equal(left, right))
    return False


def _bind_relrec(left, right, relrec, left_domain, right_domain):
    """Index one target/counterpart pair through RELREC, or None when the engine errors."""
    rel_columns = _relrec_relation_columns(relrec)
    if rel_columns is None:
        return None
    left_keys = {name: _text_column(left, name) for name in ("STUDYID", "USUBJID")}
    right_keys = {name: _text_column(right, name) for name in ("STUDYID", "USUBJID")}
    if any(column is ... for column in (*left_keys.values(), *right_keys.values())):
        return None

    resolved = {"left": {}, "right": {}}
    for row in range(relrec.num_rows):
        name = _populated_text(rel_columns["IDVAR"], row)
        domain = _populated_text(rel_columns["RDOMAIN"], row)
        if name is None:
            continue
        for side, table, expected in (
            ("left", left, left_domain), ("right", right, right_domain),
        ):
            if domain != expected or name in resolved[side]:
                continue
            physical = _resolve_dynamic_column(table, name)
            # RELREC carries identifiers for every relationship in the
            # submission.  The engine resolves a target/counterpart edge
            # lazily, so an identifier used only by an unrelated relation —
            # commonly one whose other domain was not submitted — must not
            # poison this pair.  Keep it as a never-matching selector; when
            # the identifier is part of an edge this pair does need, the
            # edge simply cannot be proven and the expectation abstains for
            # lack of pairs rather than inventing one.
            column = _readable_column(table, physical) if physical is not None else ...
            resolved[side][name] = column

    left_relations = {}
    right_relations = {}
    for row in range(relrec.num_rows):
        study = _populated_text(rel_columns["STUDYID"], row)
        scope = _relrec_scope(rel_columns, row)
        relid = _populated_text(rel_columns["RELID"], row)
        domain = _populated_text(rel_columns["RDOMAIN"], row)
        if study is None or scope is None or relid is None:
            continue
        idvar = _populated_text(rel_columns["IDVAR"], row)
        idvarval = _populated_text(rel_columns["IDVARVAL"], row)
        if domain == left_domain:
            link = (resolved["left"].get(idvar) if idvar is not None else None, idvarval)
            left_relations.setdefault((study, scope), []).append((relid, link))
        if domain == right_domain:
            link = (resolved["right"].get(idvar) if idvar is not None else None, idvarval)
            right_relations.setdefault((study, scope, relid), []).append(link)

    right_rows = {}
    for row in range(right.num_rows):
        study = _populated_text(right_keys["STUDYID"], row)
        subject = _populated_text(right_keys["USUBJID"], row)
        if study is not None and subject is not None:
            right_rows.setdefault((study, subject), []).append(row)
    return rel_columns, left_keys, right_keys, left_relations, right_relations, right_rows


def _relrec_pairs(left, right, relrec, left_domain, right_domain):
    """Distinct inner pairs selected by the adopted RELREC relationship model."""
    bound = _bind_relrec(left, right, relrec, left_domain, right_domain)
    if bound is None:
        return None
    _, left_keys, right_keys, left_relations, right_relations, right_rows = bound
    del right_keys
    pairs = []
    for left_row in range(left.num_rows):
        study = _populated_text(left_keys["STUDYID"], left_row)
        subject = _populated_text(left_keys["USUBJID"], left_row)
        if study is None or subject is None:
            continue
        scopes = (("subject", subject), ("dataset", None))
        if not any((study, scope) in left_relations for scope in scopes):
            continue
        for right_row in right_rows.get((study, subject), []):
            linked = False
            for scope in scopes:
                for relid, left_link in left_relations.get((study, scope), []):
                    if any(_relrec_edge_links(
                            left_row, right_row, left_link, right_link)
                           for right_link in right_relations.get((study, scope, relid), [])):
                        linked = True
                        break
                if linked:
                    break
            if linked:
                pairs.append((left_row, right_row))
    return pairs


def _relrec_counterpart_domains(relrec, left_domain):
    """Other RDOMAINs sharing a relation key with the target domain, in first-seen order."""
    columns = _relrec_relation_columns(relrec)
    if columns is None:
        return None
    left_keys = set()
    for row in range(relrec.num_rows):
        study = _populated_text(columns["STUDYID"], row)
        scope = _relrec_scope(columns, row)
        relid = _populated_text(columns["RELID"], row)
        if study is not None and scope is not None and relid is not None \
                and _populated_text(columns["RDOMAIN"], row) == left_domain:
            left_keys.add((study, scope, relid))
    domains = []
    for row in range(relrec.num_rows):
        study = _populated_text(columns["STUDYID"], row)
        scope = _relrec_scope(columns, row)
        relid = _populated_text(columns["RELID"], row)
        domain = _populated_text(columns["RDOMAIN"], row)
        if (study is not None and scope is not None and relid is not None and domain is not None
                and domain != left_domain and (study, scope, relid) in left_keys
                and domain not in domains):
            domains.append(domain)
    return domains


def _substitute_relrec_wildcard(value, placeholder, domain):
    if not isinstance(value, str):
        return value
    prefix = f"RELREC.{placeholder}"
    if value.startswith(prefix):
        return f"RELREC.{domain}{value[len(prefix):]}"
    return value


def _rewrite_relrec_node(node, placeholder, domain):
    if not isinstance(node, dict):
        return node
    rewritten = {}
    for key, value in node.items():
        if key in ("all", "any") and isinstance(value, list):
            rewritten[key] = [_rewrite_relrec_node(child, placeholder, domain) for child in value]
        elif key == "not":
            rewritten[key] = _rewrite_relrec_node(value, placeholder, domain)
        elif key in ("name", "value") and isinstance(value, str):
            rewritten[key] = _substitute_relrec_wildcard(value, placeholder, domain)
        else:
            rewritten[key] = value
    return rewritten


def _has_relrec_relation(relrec, left_domain, right_domain):
    """Whether RELREC proves a distinct-row relation between two domains."""
    columns = _relrec_relation_columns(relrec)
    if columns is None:
        return None
    rows_by_key = {}
    for row in range(relrec.num_rows):
        study = _populated_text(columns["STUDYID"], row)
        scope = _relrec_scope(columns, row)
        relid = _populated_text(columns["RELID"], row)
        domain = _populated_text(columns["RDOMAIN"], row)
        if study is None or scope is None or relid is None:
            continue
        is_left = domain == left_domain
        is_right = domain == right_domain
        if not is_left and not is_right:
            continue
        rows = rows_by_key.setdefault((study, scope, relid), {
            "left_count": 0, "first_left_row": None,
            "right_count": 0, "first_right_row": None,
        })
        if is_left:
            rows["left_count"] += 1
            if rows["first_left_row"] is None:
                rows["first_left_row"] = row
        if is_right:
            rows["right_count"] += 1
            if rows["first_right_row"] is None:
                rows["first_right_row"] = row
    return any(
        rows["left_count"] > 0 and rows["right_count"] > 0
        and (rows["left_count"] > 1 or rows["right_count"] > 1
             or rows["first_left_row"] != rows["first_right_row"])
        for rows in rows_by_key.values()
    )


def orthogonal_relrec_positive_outcomes(rule, sheets, metadata, applicable):
    """Positive explicit-RELREC targets independently proven to pair no rows.

    The returned outcomes are only ``skip`` entries and every one carries
    the engine's ``no_matched_rows`` diagnostic: the relation scan proves
    that no distinct physical RELREC rows share a key between the target
    and wildcard domains, so the pairing is empty regardless of whether
    the wildcard table itself was submitted.  ``None`` means the rule or
    RELREC evidence is outside this narrow independent shape.
    """
    wildcard = _relrec_spec(rule)
    if wildcard is ... or wildcard in (None, "", "**", "__") or not applicable:
        return None
    relrec_candidates = [
        name for name in metadata
        if name in sheets and (metadata[name].get("domain") == "RELREC"
                               or Path(name).stem.upper() == "RELREC")
    ]
    if len(relrec_candidates) != 1:
        return None
    relrec = dataset_table(sheets, relrec_candidates[0], None)
    if len(set(relrec.column_names)) != len(relrec.column_names):
        return None
    outcomes = {}
    for name in applicable:
        if name == relrec_candidates[0]:
            continue
        domain = metadata[name].get("domain")
        if not isinstance(domain, str) or not domain:
            continue
        related = _has_relrec_relation(relrec, domain, wildcard)
        if related is False:
            outcomes[name] = "skip"
    return outcomes or None


def orthogonal_relrec_record_outcomes(rule, sheets, metadata, applicable):
    """Independent per-target outcomes of an explicit RELREC wildcard match.

    Returns ``(outcomes, failing_positions, skip_diagnostics)``.  The two
    skip contracts are evidence-bearing here: no distinct physical RELREC
    rows for the domain pair is ``no_matched_rows``; paired rows whose
    unguarded inputs are absent or indeterminate is ``row_skipped``.
    """
    wildcard = _relrec_spec(rule)
    if wildcard is ... or wildcard in (None, "", "**", "__") or not applicable:
        return None
    relrec_candidates = [
        name for name in metadata
        if name in sheets and (metadata[name].get("domain") == "RELREC"
                               or Path(name).stem.upper() == "RELREC")
    ]
    if len(relrec_candidates) != 1:
        return None
    relrec_name = relrec_candidates[0]
    tables = {name: dataset_table(sheets, name, None) for name in metadata if name in sheets}
    if relrec_name not in tables or any(name not in tables for name in applicable):
        return None
    if any(len(set(table.column_names)) != len(table.column_names) for table in tables.values()):
        return None
    relrec = tables[relrec_name]
    right_candidates = [
        name for name in metadata
        if name in sheets and metadata[name].get("domain") == wildcard
    ]
    if len(right_candidates) != 1:
        return None
    right_name = right_candidates[0]
    right = tables[right_name]
    outcomes, positions, diagnostics = {}, {}, {}
    for target_name in applicable:
        if target_name == relrec_name:
            continue
        target = tables[target_name]
        domain = metadata[target_name].get("domain")
        if not isinstance(domain, str) or not domain:
            return None
        relation = _has_relrec_relation(relrec, domain, wildcard)
        if relation is not True:
            outcomes[target_name] = "skip"
            diagnostics[target_name] = "no_matched_rows" if target.num_rows else "empty_input"
            continue
        joined = _relrec_pairs(target, right, relrec, domain, wildcard)
        if joined is None:
            return None
        if not joined:
            outcomes[target_name] = "skip"
            diagnostics[target_name] = "no_matched_rows" if target.num_rows else "empty_input"
            continue
        names = _check_value_names(rule.get("Check"))
        resolved = _resolve_joined_names(names, domain, "RELREC", target, right)
        if resolved is None:
            return None
        left_space = RowSpace.from_table(target)
        right_space = RowSpace.from_table(right)
        rowspace = _joined_rowspace(left_space, right_space, joined, resolved)
        if rowspace is None:
            return None
        states = check_rowspace_states(
            rule.get("Check"), domain, rowspace,
            table_eval=rebased_table_eval(left_space, right_space, "RELREC", joined),
        )
        if states is None:
            return None
        failing = sorted({left_row + 1 for (left_row, _), state in zip(joined, states)
                          if state is True})
        if failing:
            positions[target_name] = failing
            outcomes[target_name] = "fail"
        elif any(state is None for state in states):
            outcomes[target_name] = "skip"
            diagnostics[target_name] = "row_skipped"
        else:
            outcomes[target_name] = "pass"
    return outcomes, positions, diagnostics


def orthogonal_relrec_record_expectation(rule, sheets, validation, row_maps, metadata, applicable):
    """Derive Record findings through independent RELREC relationship links."""
    wildcard = _relrec_spec(rule)
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if (wildcard is ... or not isinstance(outputs, list)
            or not all(isinstance(output, str) and output for output in outputs)
            or len(outputs) != len(set(outputs)) or not applicable):
        return None
    relrec_candidates = [
        name for name in metadata
        if name in sheets and (metadata[name].get("domain") == "RELREC"
                               or Path(name).stem.upper() == "RELREC")
    ]
    if len(relrec_candidates) != 1:
        return None
    relrec_name = relrec_candidates[0]
    annotations = _joined_annotation_groups(validation, row_maps, sheets)
    if annotations is None:
        return None
    groups, dollar, annotated = annotations
    tables = {name: dataset_table(sheets, name, None) for name in metadata if name in sheets}
    if relrec_name not in tables or any(name not in tables for name in applicable):
        return None
    relrec = tables[relrec_name]
    if any(len(set(table.column_names)) != len(table.column_names) for table in tables.values()):
        return None

    def domain_file(domain):
        candidates = [
            name for name in metadata
            if name in sheets and metadata[name].get("domain") == domain
        ]
        return candidates[0] if len(candidates) == 1 else None

    pairs, findings, origins = [], {}, {}
    right_tables = set()
    for target_name in applicable:
        if target_name == relrec_name:
            continue
        target = tables[target_name]
        domain = metadata[target_name].get("domain")
        if not isinstance(domain, str):
            return None
        if wildcard in (None, "", "**", "__"):
            counterpart_domains = _relrec_counterpart_domains(relrec, domain)
            if counterpart_domains is None:
                return None
        else:
            counterpart_domains = [wildcard]
        inventory_order = {name: index for index, name in enumerate(metadata)}
        counterpart_files = []
        for counterpart_domain in counterpart_domains:
            name = domain_file(counterpart_domain)
            if name is None:
                return None
            counterpart_files.append((counterpart_domain, name))
        counterpart_files.sort(key=lambda item: inventory_order[item[1]])

        target_pairs = []
        for counterpart_index, (counterpart_domain, right_name) in enumerate(counterpart_files):
            right = tables[right_name]
            if _has_relrec_relation(relrec, domain, counterpart_domain) is False:
                continue
            linked = _relrec_pairs(target, right, relrec, domain, counterpart_domain)
            if linked is None:
                return None
            target_pairs.extend((left_row, counterpart_index, right_row, counterpart_domain, right_name)
                                for left_row, right_row in linked)
        target_pairs.sort()
        if not target_pairs:
            continue

        occurrence = Counter()
        for left_row, _, right_row, counterpart_domain, right_name in target_pairs:
            right = tables[right_name]
            names = set(outputs) | _check_value_names(rule.get("Check"))
            placeholder = next(
                (mark for mark in ("**", "__") if any(
                    isinstance(name, str) and name.startswith(f"RELREC.{mark}") for name in names)),
                None,
            )
            if placeholder is None and wildcard in (None, "", "**", "__"):
                placeholder = "**"
            rewritten_check = (_rewrite_relrec_node(rule.get("Check"), placeholder, counterpart_domain)
                               if placeholder is not None else rule.get("Check"))
            rewritten_outputs = [
                _substitute_relrec_wildcard(output, placeholder, counterpart_domain)
                if placeholder is not None else output
                for output in outputs
            ]
            names = set(rewritten_outputs) | _check_value_names(rewritten_check)
            resolved = _resolve_joined_names(names, domain, "RELREC", target, right)
            if resolved is None:
                return None
            left_space = RowSpace.from_table(target)
            right_space = RowSpace.from_table(right)
            rowspace = _joined_rowspace(left_space, right_space, [(left_row, right_row)], resolved)
            if rowspace is None:
                return None
            states = check_rowspace_states(
                rewritten_check, domain, rowspace,
                table_eval=rebased_table_eval(left_space, right_space, "RELREC", [(left_row, right_row)]),
            )
            if states != [True]:
                continue
            values = {}
            sources = {}
            for output, rewritten in zip(outputs, rewritten_outputs):
                key = _expand(output, domain)
                internal = _expand(rewritten, domain)
                if key in values:
                    return None
                if internal in rowspace.columns:
                    values[key] = rowspace.columns[internal].values[0]
                    if internal in resolved:
                        sources[key] = resolved[internal][0]
                elif internal.startswith("RELREC."):
                    values[key] = "Not in dataset"
                    sources[key] = "right"
                else:
                    values[key] = "Not in dataset"
                    sources[key] = "left"
            row_number = left_row + 1
            ordinal = occurrence[row_number]
            occurrence[row_number] += 1
            pair = {
                "table": target_name, "left_row": row_number, "right_row": right_row + 1,
                "right_table": right_name, "values": values, "sources": sources, "fails": True,
            }
            pairs.append(pair)
            findings.setdefault(target_name, []).append({"row_number": row_number, "values": values})
            origins[target_name, row_number, ordinal] = right_name, right_row + 1
            right_tables.add(right_name)

    if not pairs:
        return None
    fixed_right = next(iter(right_tables)) if len(right_tables) == 1 else right_tables
    if annotated and not _joined_annotations_agree(
            pairs, groups, dollar, applicable, fixed_right, sheets, row_maps, "RELREC"):
        return None
    return findings, origins


def _orthogonal_basic_spec(rule):
    matches = rule.get("Match Datasets")
    if (rule.get("Rule Type") != "Record Data" or rule.get("Sensitivity") not in ("Record", "Group")
            or not isinstance(matches, list) or len(matches) != 1
            or not isinstance(matches[0], dict)):
        return None
    spec = matches[0]
    if set(spec) - {"Keys", "Name", "Join Type"} or not {"Keys", "Name"} <= set(spec):
        return None
    name, keys = spec.get("Name"), spec.get("Keys")
    join = spec.get("Join Type", "inner")
    if (not isinstance(name, str) or not re.fullmatch(r"[A-Z][A-Z0-9]*", name)
            or name in ("ALL", "RELREC", "SUPP--") or name.startswith(("SUPP", "SQAP"))
            or not isinstance(keys, list) or not keys
            or not all(isinstance(key, str) and re.fullmatch(r"[A-Z][A-Z0-9_]*", key) for key in keys)
            or len(keys) != len(set(keys)) or not isinstance(join, str)
            or join.lower() not in ("inner", "left")):
        return None
    return name, keys, join.lower()


def _canonical_key_cell(value):
    """The exact match-key cell, or a marker for a cell outside the key domains."""
    if value is None or value == "" or (type(value) is float and isnan(value)):
        return None
    if isinstance(value, bool) or not isinstance(value, (str, int, float)):
        return ...
    if type(value) is float and value.is_integer():
        return int(value)
    return value


def _key_tuple(columns, keys, row):
    parts = []
    for key in keys:
        value = _canonical_key_cell(columns[key][row])
        if value is ...:
            return None, False
        if value is None:
            return None, True
        parts.append(value)
    return tuple(parts), True


def _match_pairs(left, right, keys, join):
    if any(table.column_names.count(key) != 1 for table in (left, right) for key in keys):
        return None
    left_columns = {key: left[key].to_pylist() for key in keys}
    right_columns = {key: right[key].to_pylist() for key in keys}
    index = {}
    for row in range(right.num_rows):
        key, supported = _key_tuple(right_columns, keys, row)
        if not supported:
            return None
        if key is not None:
            index.setdefault(key, []).append(row)
    pairs = []
    for row in range(left.num_rows):
        key, supported = _key_tuple(left_columns, keys, row)
        if not supported:
            return None
        matched = index.get(key, []) if key is not None else []
        pairs.extend((row, right_row) for right_row in matched)
        if join == "left" and not matched:
            pairs.append((row, None))
    return pairs


def _check_value_names(node):
    """Physical column names a leaf may read, including column-valued operands."""
    if not isinstance(node, dict):
        return set()
    if len(node) == 1 and next(iter(node)) in ("all", "any", "not"):
        mode, children = next(iter(node.items()))
        if mode == "not":
            return _check_value_names(children)
        if isinstance(children, list):
            return set().union(*(_check_value_names(child) for child in children)) if children else set()
        return set()
    names = set()
    name = node.get("name")
    if isinstance(name, str) and not name.startswith("$"):
        names.add(name)
    value = node.get("value")
    if (isinstance(value, str) and not value.startswith("$")
            and node.get("value_is_literal") is not True):
        names.add(value)
    return names


def _resolve_joined_names(names, domain, match_name, left, right):
    """Resolve logical names in the same order as the engine's joined projection."""
    left_names, right_names = set(left.column_names), set(right.column_names)
    resolved = {}
    for raw in names:
        if not isinstance(raw, str) or raw.startswith("$"):
            continue
        name = _expand(raw, domain)
        if name in resolved:
            continue
        prefix = f"{match_name}."
        if name.startswith(prefix):
            remainder = name[len(prefix):]
            if remainder in right_names:
                if name in left_names:
                    return None  # the qualified reference is ambiguous in the source schemas
                resolved[name] = ("right", remainder)
                continue
        if name in left_names:
            resolved[name] = ("left", name)
        elif name in right_names:
            resolved[name] = ("right", name)
    return resolved


def _matched_numeric_key_sides(binding, left_domain, right_domain, left, right, match_name, match_keys):
    """Per-key side resolution of a grouped numeric distinct under a join.

    Mirrors the engine's `matched_numeric_group_keys`: an operation
    without a domain or with the target's own domain keys on the left;
    the match dataset's domain keys on the right; a third dataset's
    operation keys left only when the column is a match key, otherwise
    right when present there.  Missing evidence is an engine
    unknown-column error, so the resolution abstains.
    """
    op_domain = binding.get("op_domain")
    sides = []
    for name in binding["key_names"]:
        left_name = _expand(name, left_domain)
        right_name = _expand(name, right_domain)
        left_present = left_name in left.columns
        right_present = right_name in right.columns
        if op_domain is None or op_domain == left_domain:
            use_right = False
        elif op_domain == right_domain:
            use_right = True
        elif left_name in match_keys:
            use_right = False
        else:
            use_right = right_present
        if use_right and right_present:
            sides.append(("right", right_name))
        elif not use_right and left_present:
            sides.append(("left", left_name))
        else:
            return None
    return sides


def _pair_numeric_columns(bindings, left, right, pairs, left_domain, right_domain, match_name, match_keys):
    """Per-pair `$id` virtual columns of grouped numeric distinct bindings.

    Key tuples read each pair's resolved side; a left-join miss or a
    null key part projects the empty member list, matching the engine's
    numeric-membership projection.  Key column types must match the
    source scan position-wise — an engine incompatibility error.
    """
    from published_row_eval import project_numeric_distinct
    columns = {}
    for op_id, binding in bindings.items():
        if binding.get("kind") != "grouped_numeric_distinct":
            continue
        sides = _matched_numeric_key_sides(
            binding, left_domain, right_domain, left, right, match_name, match_keys)
        if sides is None:
            return None
        for position, ((side, physical), source_type) in enumerate(zip(sides, binding["key_types"])):
            column = (left if side == "left" else right).columns[physical]
            if column.type != source_type:
                return None  # source/target key types differ — an engine error
        key_tuples = []
        for left_row, right_row in pairs:
            parts = []
            for side, physical in sides:
                if side == "left":
                    parts.append(left.columns[physical].values[left_row])
                elif right_row is not None:
                    parts.append(right.columns[physical].values[right_row])
                else:
                    parts.append(None)
            key_tuples.append(tuple(parts))
        values = project_numeric_distinct(binding, key_tuples)
        from published_row_eval import infer_type
        columns[op_id] = Column(values, infer_type(values))
    return columns


def _pair_dy_columns(bindings, left, right, pairs):
    """Per-pair `$id` columns of joined study-day operations.

    The target date resolves only on the left table; the reference is
    always the matched table's own RFSTDTC.  A left-join miss reads a
    null reference and therefore a null day.  Missing or mistyped inputs
    are engine incompletes, so independent evaluation abstains.
    """
    columns = {}
    for op_id, binding in bindings.items():
        if binding.get("kind") != "dy":
            continue
        target = binding.get("target")
        if (target not in left.columns or "RFSTDTC" not in right.columns
                or left.columns[target].type != TEXT or right.columns["RFSTDTC"].type != TEXT):
            return None
        target_column = left.columns[target]
        reference_column = right.columns["RFSTDTC"]
        values = [
            study_day_difference(
                target_column.values[left_row],
                reference_column.values[right_row] if right_row is not None else None,
            )
            for left_row, right_row in pairs
        ]
        columns[op_id] = Column(values, INT)
    return columns


def _joined_rowspace(left, right, pairs, resolved, bindings=None):
    """Project the joined row space: typed columns re-indexed over row pairs.

    Left and right are the source row spaces.  Every logical column keeps
    the static type of the physical column it resolves to, and its
    per-row provenance is the source row index on its own side (None for
    a left-join miss).  `$` operation results bind per left row and
    re-index through the pair's left coordinate.  The pairs themselves
    are the row origins.
    """
    columns = {}
    for logical, (side, physical) in resolved.items():
        source = left if side == "left" else right
        column = source.columns[physical]
        values = [
            column.values[left_row] if side == "left" else
            column.values[right_row] if right_row is not None else None
            for left_row, right_row in pairs
        ]
        provenance = [
            left_row if side == "left" else right_row
            for left_row, right_row in pairs
        ]
        columns[logical] = Column(values, column.type, provenance=provenance)
    if bindings:
        ordinary = {op_id: binding for op_id, binding in bindings.items()
                    if binding.get("kind") not in ("dy", "grouped_numeric_distinct")}
        projected = operation_columns(ordinary, left.num_rows) if ordinary else {}
        if projected is None:
            return None
        for op_id, column in projected.items():
            columns[op_id] = Column(
                [column.values[left_row] for left_row, _ in pairs], column.type)
        dy = _pair_dy_columns(bindings, left, right, pairs)
        if dy is None:
            return None
        columns.update(dy)
    return RowSpace(columns, len(pairs), row_origins=list(pairs))


def _joined_annotation_groups(validation, row_maps, sheets):
    filtered, dollar = _split_dollar_rows(validation)
    if filtered is None:
        return None
    if filtered and 1 in filtered:
        header = {text: column for column, text in filtered[1].items()}
        level_column = header.get("Error level")
        table_column = header.get("Sheet")
        row_column = header.get("Row num")
        variable_column = header.get("Variable")
        if all(column is not None for column in (level_column, table_column, row_column, variable_column)):
            normalized = {}
            for number, row in filtered.items():
                row = dict(row)
                variable = row.get(variable_column)
                table = row.get(table_column)
                position = row.get(row_column)
                if (str(row.get(level_column)).strip().lower() == "variable"
                        and isinstance(variable, str) and variable.startswith("RELREC.")
                        and isinstance(table, str) and table in row_maps
                        and type(position) in (int, Decimal) and position == int(position)
                        and int(position) in row_maps[table]):
                    row[level_column] = "Record"
                normalized[number] = row
            filtered = normalized
    notes, issues, partial = validation_groups(filtered, row_maps, sheets, record_schema=True)
    if issues or partial:
        return None
    if any(note["level"] != "record" or "row" not in note for note in notes):
        return None
    groups = {}
    if filtered and 1 in filtered:
        header = {text: column for column, text in filtered[1].items()}
        group_column = header.get("Error group")
        for note in notes:
            names = {filtered.get(number, {}).get(group_column) for number in note["validation_rows"]}
            if len(names) != 1:
                return None
            groups.setdefault(names.pop(), []).append(note)
    return groups, dollar, bool(notes or dollar)


def _joined_annotations_agree(pairs, groups, dollar, applicable, right, sheets, row_maps, match_name,
                               group_variable_annotations=False):
    """Match every authored error group one-to-one with independently failing joined rows.

    A note on the match table can structurally resemble a target note in a
    self-join, so local uniqueness per group is too strong.  Validate each
    candidate completely, then solve the small group-to-row assignment as a
    bipartite perfect matching.
    """
    if dollar and any(group not in groups for group in dollar):
        return False
    failing = [pair for pair in pairs if pair["fails"]]
    if not groups:
        return not dollar
    if len(groups) != len(failing):
        return False

    def candidate(group, notes, index):
        pair = failing[index]
        target_notes = [
            note for note in notes
            if note["table"] == pair["table"] and note["row"] == pair["left_row"]
        ]
        if len(target_notes) != 1:
            if not (group_variable_annotations and not target_notes and group in dollar):
                return None
        right_table = pair.get("right_table", right)
        right_notes = [
            note for note in notes
            if note["table"] == right_table and note["row"] == pair["right_row"]
        ]
        if len(right_notes) > 1 or (group_variable_annotations and not right_notes):
            return None
        target = target_notes[0] if target_notes else right_notes[0]
        values = {}
        for note in notes:
            for key, value in note["values"].items():
                if key in values and values[key] != value:
                    return None
                values[key] = value
        for key, value in dollar.get(group, {}).items():
            if key in values and values[key] != value:
                return None
            values[key] = value
        notes_by_variable = {}
        for note in notes:
            for key in note["values"]:
                if key in notes_by_variable:
                    return None
                notes_by_variable[key] = note
        for key, annotated in values.items():
            if annotated in (None, ""):
                continue
            if key in pair["values"]:
                actual = pair["values"][key]
            elif key in pair.get("evidence", {}):
                actual = pair["evidence"][key]
            else:
                return None
            if (annotated in ("[ABSENT]", "Not in dataset") and actual == "Not in dataset") \
                    or (annotated == "[ABSENT]" and actual in (None, "")):
                continue
            if json_list_agrees(key, annotated, actual):
                continue
            if (isinstance(annotated, (Decimal, int, float)) and not isinstance(annotated, bool)
                    and isinstance(actual, str) and str(annotated) == actual):
                # A numeric worksheet cell can carry the decimal spelling of a
                # text-valued operation result.
                continue
            if isinstance(annotated, str) and isinstance(actual, (Decimal, int, float)) \
                    and not isinstance(actual, bool):
                try:
                    numeric_annotation = Decimal(annotated)
                except InvalidOperation:
                    numeric_annotation = None
                if numeric_annotation is not None and numeric_annotation == Decimal(str(actual)):
                    continue
            if isinstance(actual, list) and key.startswith("$"):
                if len(actual) == 1 and equal(annotated, actual[0]):
                    continue
                return None
            note = notes_by_variable.get(key, target)
            physical = key[len(match_name) + 1:] if key.startswith(f"{match_name}.") else key
            side = pair["sources"].get(key, pair.get("evidence_sources", {}).get(key))
            if side is not None:
                expected_table = pair["table"] if side == "left" else right_table
                allowed_tables = {expected_table}
                if match_name == "RELREC" and side == "right":
                    # Published RELREC workbooks place qualified right-side output
                    # evidence inconsistently: sometimes on the counterpart row,
                    # sometimes on the target row because the target schema lacks
                    # the variable.  Either sheet is usable evidence for the same
                    # projected pair value; the value equality below remains decisive.
                    allowed_tables.add(pair["table"])
                if note["table"] not in allowed_tables:
                    return None
            if not (equal(annotated, actual) or source_number_agrees(
                note, physical, annotated, actual, sheets, row_maps,
            )):
                return None
        return index

    group_candidates = []
    for group, notes in groups.items():
        right_names = set(right) if isinstance(right, (set, frozenset)) else {right}
        if any(note["table"] not in {*applicable, *right_names} for note in notes):
            return False
        candidates = {
            result for index in range(len(failing))
            if (result := candidate(group, notes, index)) is not None
        }
        if not candidates:
            return False
        group_candidates.append(candidates)

    used = set()
    def search(position):
        if position == len(group_candidates):
            return True
        for index in group_candidates[position]:
            if index in used:
                continue
            used.add(index)
            if search(position + 1):
                return True
            used.remove(index)
        return False

    return search(0)


def _orthogonal_supp_spec(rule):
    """The ordinary named SUPP pivot shape, excluding wildcard/Child/left joins."""
    matches = rule.get("Match Datasets")
    if (rule.get("Rule Type") != "Record Data" or rule.get("Sensitivity") != "Record"
            or rule.get("Grouping_Variables") or not isinstance(matches, list) or len(matches) != 1
            or not isinstance(matches[0], dict)):
        return None
    spec = matches[0]
    if not {"Keys", "Name"} <= spec.keys() or spec.keys() - {"Keys", "Name", "Join Type"}:
        return None
    name = spec.get("Name")
    if (not isinstance(name, str) or not name.startswith("SUPP") or name == "SUPP--"
            or spec.get("Keys") != ["USUBJID"]
            or str(spec.get("Join Type", "Inner")).lower() != "inner"):
        return None
    return name


def _link_text(value):
    """A linking cell as text, folding Arrow null, NaN, and empty text to missing."""
    if value is None or isinstance(value, bool):
        return None if value is None else ...
    if type(value) is float and isnan(value):
        return None
    if isinstance(value, str):
        return value or None
    if type(value) is int or type(value) is float:
        return str(value)
    return ...


_DECIMAL_TEXT = re.compile(r"[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?\Z")


def _parse_link_decimal(text):
    text = text.strip(" ")
    if not _DECIMAL_TEXT.fullmatch(text):
        return None
    try:
        return Decimal(text)
    except InvalidOperation:
        return None


def _linking_text_equal(left, right):
    """Exact decimal-normalizing equality used by SUPP IDVAR/IDVARVAL links."""
    left_decimal = _parse_link_decimal(left)
    right_decimal = _parse_link_decimal(right)
    if left_decimal is not None and right_decimal is not None:
        return left_decimal == right_decimal
    return left == right


def _text_column(table, name, *, required=True):
    if table.column_names.count(name) != 1:
        return None if not required else ...
    index = table.column_names.index(name)
    data_type = table.schema.field(index).type
    if not (pa.types.is_string(data_type) or pa.types.is_large_string(data_type)):
        return ...
    return table[name].to_pylist()


def _readable_column(table, name):
    if table.column_names.count(name) != 1:
        return ...
    index = table.column_names.index(name)
    data_type = table.schema.field(index).type
    if not (pa.types.is_string(data_type) or pa.types.is_large_string(data_type)
            or pa.types.is_int64(data_type) or pa.types.is_float64(data_type)):
        return ...
    return table[name].to_pylist()


def _supp_annotation_rows(validation, row_maps, sheets, supp):
    """Parse authored groups into parent record notes and SUPP qualifier evidence rows."""
    if not validation or 1 not in validation:
        return {}, False
    header = {text: column for column, text in validation[1].items()}
    required = {"Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"}
    if not required <= header.keys():
        return None
    parent_rows = {1: validation[1]}
    evidence = []
    for number, row in sorted(validation.items()):
        if number == 1 or all(value in (None, "") for value in row.values()):
            continue
        table = row.get(header["Sheet"])
        if table != supp:
            parent_rows[number] = row
            continue
        group = row.get(header["Error group"])
        level = str(row.get(header["Error level"])).strip().lower()
        position = row.get(header["Row num"])
        variable = row.get(header["Variable"])
        if isinstance(position, Decimal) and position == int(position):
            position = int(position)
        if (group in (None, "") or level not in {"record", "variable"}
                or not isinstance(variable, str) or not variable
                or type(position) is not int or position not in row_maps.get(supp, [])):
            return None
        evidence.append({
            "group": group, "row": row_maps[supp].index(position) + 1,
            "variable": variable, "value": row.get(header["Error value"]),
            "validation_row": number,
        })
    notes, issues, partial = validation_groups(parent_rows, row_maps, sheets, record_schema=True)
    if issues or partial or any(note["level"] != "record" or "row" not in note for note in notes):
        return None
    groups = {}
    for note in notes:
        names = {parent_rows.get(number, {}).get(header["Error group"])
                 for number in note["validation_rows"]}
        if len(names) != 1 or None in names:
            return None
        groups.setdefault(names.pop(), {"parent": [], "supp": []})["parent"].append(note)
    for note in evidence:
        groups.setdefault(note["group"], {"parent": [], "supp": []})["supp"].append(note)
    return groups, bool(notes or evidence)


def _supp_value_agrees(annotated, actual):
    if equal(annotated, actual):
        return True
    if isinstance(annotated, (Decimal, int, float)) and isinstance(actual, str):
        try:
            return Decimal(str(annotated)) == Decimal(actual)
        except InvalidOperation:
            return False
    if isinstance(actual, (Decimal, int, float)) and isinstance(annotated, str):
        try:
            return Decimal(annotated) == Decimal(str(actual))
        except InvalidOperation:
            return False
    return False


def _bind_supplemental(parent, supp, domain):
    """Index relevant qualifier rows and project nothing yet.

    Returns `(names, index)` where index maps `(study, subject, QNAM)` to
    qualifier rows `(zero_based_row, qval, dynamic)`, and dynamic is the
    `(parent_column, expected_text)` record-level link.  Unsupported types
    or an unresolved dynamic parent column yield None because the engine
    would not have a successful independent run to compare.
    """
    required = {}
    for name in ("STUDYID", "USUBJID", "RDOMAIN"):
        required[name] = _text_column(supp, name)
        if required[name] is ...:
            return None
    optional = {}
    for name in ("QNAM", "QVAL", "IDVAR", "IDVARVAL"):
        optional[name] = _text_column(supp, name, required=False)
        if optional[name] is ...:
            return None
    parent_columns = {}
    for name in ("STUDYID", "USUBJID"):
        parent_columns[name] = _readable_column(parent, name)
        if parent_columns[name] is ...:
            return None
    parent_domain = _readable_column(parent, "DOMAIN") if parent.column_names.count("DOMAIN") == 1 else None
    if parent_domain is ...:
        return None

    rows = supp.num_rows
    rdomain = required["RDOMAIN"]
    qnam_values = optional["QNAM"] or [None] * rows
    qval_values = optional["QVAL"] or [None] * rows
    idvar_values = optional["IDVAR"] or [None] * rows
    idvarval_values = optional["IDVARVAL"] or [None] * rows
    names = set()
    dynamic_names = set()
    relevant = []
    for row in range(rows):
        if rdomain[row] != domain:
            continue
        relevant.append(row)
        qnam = qnam_values[row]
        if isinstance(qnam, str) and qnam:
            names.add(qnam)
        idvar = idvar_values[row]
        if isinstance(idvar, str) and idvar:
            dynamic_names.add(idvar)
    dynamic_columns = {}
    for idvar in dynamic_names:
        if idvar in parent.column_names:
            matches = [idvar]
        else:
            matches = [column for column in parent.column_names if column.upper() == idvar.upper()]
        if len(matches) != 1:
            return None
        column = _readable_column(parent, matches[0])
        if column is ...:
            return None
        dynamic_columns[idvar] = (matches[0], column)

    index = {}
    for row in relevant:
        study = required["STUDYID"][row]
        subject = required["USUBJID"][row]
        qnam = qnam_values[row]
        if not (isinstance(study, str) and study and isinstance(subject, str) and subject
                and isinstance(qnam, str) and qnam):
            continue
        idvar = idvar_values[row]
        idvarval = idvarval_values[row]
        idvar = idvar if isinstance(idvar, str) and idvar else None
        idvarval = idvarval if isinstance(idvarval, str) and idvarval else None
        if (idvar is None) != (idvarval is None):
            continue
        dynamic = None if idvar is None else (*dynamic_columns[idvar], idvarval)
        qval = qval_values[row]
        if qval is not None and not isinstance(qval, str):
            return None
        index.setdefault((study, subject, qnam), []).append((row, qval, dynamic))
    return names, index, parent_columns, parent_domain


def _project_supp_qualifier(parent, binding, domain, name):
    """Project one declared qualifier over parent rows, keeping linked source rows."""
    names, index, parent_columns, parent_domain = binding
    values, provenance = [], []
    for row in range(parent.num_rows):
        study = _link_text(parent_columns["STUDYID"][row])
        subject = _link_text(parent_columns["USUBJID"][row])
        if study is ... or subject is ...:
            return None
        linked_rows = []
        result = ...
        if study is not None and subject is not None:
            domain_cell = _link_text(parent_domain[row]) if parent_domain is not None else None
            if domain_cell is ...:
                return None
            if domain_cell is None or domain_cell == domain:
                for source_row, qval, dynamic in index.get((study, subject, name), []):
                    if dynamic is not None:
                        column_name, column, expected = dynamic
                        actual = _link_text(column[row])
                        if actual is ...:
                            return None
                        if actual is None or not _linking_text_equal(actual, expected):
                            continue
                    if result is ...:
                        result = qval
                    elif result != qval:
                        return None  # conflicting linked values make the engine incomplete
                    linked_rows.append(source_row)
        values.append(None if result is ... else result)
        provenance.append(linked_rows)
    return values, provenance


def _enumerated_series_qualifiers(node, domain, declared):
    """Declared qualifier members consumed by enumerated-column leaves."""
    consumed = set()
    def walk(item):
        if not isinstance(item, dict):
            return
        if len(item) == 1 and next(iter(item)) in ("all", "any", "not"):
            children = next(iter(item.values()))
            if isinstance(children, list):
                for child in children:
                    walk(child)
            else:
                walk(children)
            return
        if item.get("operator") in ("inconsistent_enumerated_columns", "not_in_enumerated_columns") \
                and isinstance(item.get("name"), str):
            base = _expand(item["name"], domain)
            consumed.update(name for name in declared if _enumerated_suffix(base, name) is not None)
    walk(node)
    return consumed


def _missing_supp_record_expectation(rule, sheets, validation, row_maps, metadata, applicable,
                                     match_name, outputs):
    """Parent-standalone evaluation when the referenced SUPP table was not submitted.

    With no supplemental rows there are no declared qualifiers, so the
    pivot contributes zero columns and preserves every parent row.  Names
    the check or outputs consume outside the parent schema are definitively
    absent; a sibling ``not_exists`` makes their leaf true and the output
    projects the shared ``Not in dataset`` sentinel.
    """
    notes, issues, partial = validation_groups(validation, row_maps, sheets, record_schema=True)
    if (issues or partial or not notes
            or any(note["level"] != "record" or "row" not in note or note["table"] not in applicable
                   for note in notes)):
        return None
    tables = {name: dataset_table(sheets, name, None) for name in applicable if name in sheets}
    if len(tables) != len(applicable):
        return None
    findings = {}
    evidence = {}
    for target_name in applicable:
        parent = tables[target_name]
        if len(set(parent.column_names)) != len(parent.column_names):
            return None
        domain = metadata[target_name].get("domain")
        if not isinstance(domain, str) or f"SUPP{domain}" != match_name:
            return None
        consumed = {
            _expand(name, domain)
            for name in (set(outputs) | _check_value_names(rule.get("Check")))
            if isinstance(name, str) and not name.startswith("$")
        }
        absent = {name for name in consumed if name not in parent.column_names}
        base = RowSpace.from_table(parent)
        rowspace = RowSpace(base.columns, base.num_rows, absent=absent)
        states = check_rowspace_states(rule.get("Check"), domain, rowspace)
        if states is None or any(state is None for state in states):
            return None
        failing = sorted(row for row, state in enumerate(states, 1) if state is True)
        annotated_rows = sorted(note["row"] for note in notes if note["table"] == target_name)
        if failing != annotated_rows:
            return None
        expanded = [_expand(output, domain) for output in outputs]
        if len(set(expanded)) != len(expanded):
            return None
        rows = []
        for position in failing:
            values = {}
            for key in expanded:
                if key in rowspace.columns:
                    values[key] = rowspace.columns[key].values[position - 1]
                elif key in absent and _has_absence_guard(
                        rule.get("Check"), key, domain, parent, position):
                    values[key] = "Not in dataset"
                else:
                    return None
            rows.append({"row_number": position, "values": values})
            evidence[target_name, position] = values
        if rows:
            findings[target_name] = rows
    if not findings:
        return None
    for note in notes:
        values = evidence.get((note["table"], note["row"]))
        if values is None:
            return None
        for name, annotated in note["values"].items():
            if annotated in (None, ""):
                continue
            if name not in values:
                return None
            actual = values[name]
            if annotated in ("[ABSENT]", "Not in dataset"):
                if actual != "Not in dataset":
                    return None
                continue
            if not (equal(annotated, actual) or source_number_agrees(
                    note, name, annotated, actual, sheets, row_maps)):
                return None
    return findings, {}


def orthogonal_supp_record_expectation(rule, sheets, validation, row_maps, metadata, applicable,
                                       references=None):
    """Derive Record findings over the left-preserving SUPP qualifier pivot.

    Parent rows never multiply or change coordinates.  Consumed qualifier
    names declared in SUPP rows project as nullable text cells; parent
    columns keep priority, and collisions or conflicting linked values
    abstain because the engine cannot produce successful findings there.
    """
    match_name = _orthogonal_supp_spec(rule)
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if (match_name is None or rule.get("Operations") or not isinstance(outputs, list)
            or not all(isinstance(output, str) and output and not output.startswith("$")
                       for output in outputs)
            or len(outputs) != len(set(outputs)) or not applicable):
        return None
    candidates = [
        name for name in metadata
        if Path(name).stem.upper() == match_name and name in sheets and name not in applicable
    ]
    if len(candidates) == 0:
        return _missing_supp_record_expectation(
            rule, sheets, validation, row_maps, metadata, applicable, match_name, outputs,
        )
    if len(candidates) != 1:
        return None
    supp_name = candidates[0]
    tables = {name: dataset_table(sheets, name, None) for name in metadata if name in sheets}
    if supp_name not in tables or any(name not in tables for name in applicable):
        return None
    supp = tables[supp_name]
    if len(set(supp.column_names)) != len(supp.column_names):
        return None

    annotations = _supp_annotation_rows(validation, row_maps, sheets, supp_name)
    if annotations is None:
        return None
    groups, annotated = annotations
    findings = {}
    expectation_rows = {}
    for target_name in applicable:
        parent = tables[target_name]
        if len(set(parent.column_names)) != len(parent.column_names):
            return None
        domain = metadata[target_name].get("domain")
        parent_domain = metadata[supp_name].get("derived_attributes", {}).get(
            "parent_domain", {}).get("value")
        kind = metadata[supp_name].get("derived_attributes", {}).get(
            "dataset_kind", {}).get("value")
        if not isinstance(domain, str) or kind != "supplemental" or parent_domain != domain:
            return None
        binding = _bind_supplemental(parent, supp, domain)
        if binding is None:
            return None
        declared, _, _, _ = binding
        consumed = {
            _expand(name, domain)
            for name in (set(outputs) | _check_value_names(rule.get("Check")))
            if isinstance(name, str) and not name.startswith("$")
        }
        consumed.update(_enumerated_series_qualifiers(rule.get("Check"), domain, declared))
        provenance = {}
        absent_empty = set()
        virtual = {}
        for name in sorted(consumed):
            in_parent = name in parent.column_names
            if in_parent and name in declared:
                return None  # the engine reports this collision as an error
            if in_parent:
                continue
            if name not in declared:
                absent_empty.add(name)
                continue
            projected = _project_supp_qualifier(parent, binding, domain, name)
            if projected is None:
                return None
            values, linked = projected
            # Projected qualifiers are nullable text columns in the engine;
            # their provenance is the linked physical SUPP rows per parent row.
            virtual[name] = Column(values, TEXT, provenance=linked)
            provenance[name] = linked
        rowspace = RowSpace(
            {**RowSpace.from_table(parent).columns, **virtual}, parent.num_rows, absent=absent_empty,
        )
        states = check_rowspace_states(rule.get("Check"), domain, rowspace)
        if states is None or any(state is None for state in states):
            return None
        failing = sorted(row for row, state in enumerate(states, 1) if state is True)
        if annotated:
            annotated_rows = sorted({
                note["row"] for group in groups.values() for note in group["parent"]
                if note["table"] == target_name
            })
            if failing != annotated_rows:
                return None
        rows = []
        expanded = [_expand(output, domain) for output in outputs]
        if len(set(expanded)) != len(expanded):
            return None
        for position in failing:
            values = {}
            for key in expanded:
                if key in rowspace.columns:
                    values[key] = rowspace.columns[key].values[position - 1]
                elif key in absent_empty and _has_absence_guard(
                        rule.get("Check"), key, domain, parent, position):
                    values[key] = "Not in dataset"
                else:
                    return None
            rows.append({"row_number": position, "values": values})
        findings[target_name] = rows
        expectation_rows[target_name] = {
            "failing": failing, "rowspace": rowspace, "provenance": provenance,
            "outputs": expanded, "absent_empty": absent_empty,
        }

    if not any(findings.values()):
        return None
    if annotated:
        used = set()
        all_failing = {
            (target, row)
            for target, item in expectation_rows.items() for row in item["failing"]
        }
        for group in groups.values():
            if len(group["parent"]) != 1:
                return None
            note = group["parent"][0]
            target = note["table"]
            if target not in expectation_rows:
                return None
            key = (target, note["row"])
            if key in used or key not in all_failing:
                return None
            used.add(key)
            item = expectation_rows[target]
            finding = next((row for row in findings[target] if row["row_number"] == note["row"]), None)
            if finding is None:
                return None
            for name, annotated_value in note["values"].items():
                if annotated_value in (None, ""):
                    continue
                if name not in finding["values"]:
                    return None
                actual = finding["values"][name]
                if annotated_value in ("[ABSENT]", "Not in dataset"):
                    if actual != "Not in dataset" or name not in item["absent_empty"]:
                        return None
                    continue
                if not (equal(annotated_value, actual) or source_number_agrees(
                        note, name, annotated_value, actual, sheets, row_maps)):
                    return None
            for evidence in group["supp"]:
                variable = _expand(evidence["variable"], metadata[target].get("domain"))
                rows = item["provenance"].get(variable, [])
                if note["row"] - 1 >= len(rows) or evidence["row"] - 1 not in rows[note["row"] - 1]:
                    return None
                if evidence["value"] not in (None, ""):
                    qval = tables[supp_name]["QVAL"][evidence["row"] - 1].as_py() \
                        if "QVAL" in tables[supp_name].column_names else None
                    if not _supp_value_agrees(evidence["value"], qval):
                        return None
        if used != all_failing:
            return None
    return findings, {}

def orthogonal_joined_record_expectation(rule, sheets, validation, row_maps, metadata, applicable,
                                         references=None):
    """Derive Record findings by evaluating checks over independent joined row pairs.

    Operations still evaluate on their declared source datasets.  Only the
    Check and output operands read the joined row space, using the engine's
    resolution order: an explicit `{Match}.{column}` right reference, then
    the target column, then an unqualified right column.  Authored error
    groups must account for every independently failing pair exactly once.
    """
    spec = _orthogonal_basic_spec(rule)
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    operations = rule.get("Operations") or []
    if (spec is None or not isinstance(outputs, list)
            or not all(isinstance(output, str) and output for output in outputs)
            or len(outputs) != len(set(outputs)) or not isinstance(operations, list)
            or not applicable):
        return None
    match_name, keys, join = spec
    right_candidates = [
        name for name in metadata if Path(name).stem.upper() == match_name and name in sheets
    ]
    if len(right_candidates) != 1:
        return None
    right = right_candidates[0]
    annotations = _joined_annotation_groups(validation, row_maps, sheets)
    if annotations is None:
        return None
    groups, dollar, annotated = annotations
    tables = {name: dataset_table(sheets, name, None) for name in metadata if name in sheets}
    if right not in tables or any(name not in tables for name in applicable):
        return None
    right_table = tables[right]
    if len(set(right_table.column_names)) != len(right_table.column_names):
        return None

    pairs, findings, origins = [], {}, {}
    for target_name in applicable:
        target = tables[target_name]
        if len(set(target.column_names)) != len(target.column_names):
            return None
        joined = _match_pairs(target, right_table, keys, join)
        if joined is None or (not joined and target.num_rows):
            return None  # no-pair reports use the engine's no_matched_rows skip contract
        if not joined:
            continue
        domain = metadata[target_name].get("domain")
        bindings = evaluate_operations(operations, target_name, tables, metadata, _ig_document(references), row_scan=True)
        if bindings is None:
            return None
        grouping = rule.get("Grouping_Variables") or []
        if (rule.get("Sensitivity") == "Group"
                and (not isinstance(grouping, list) or not grouping
                     or not all(isinstance(name, str) and name for name in grouping))):
            return None
        names = set(outputs) | set(grouping) | _check_value_names(rule.get("Check"))
        resolved = _resolve_joined_names(names, domain, match_name, target, right_table)
        if resolved is None:
            return None
        left_space = RowSpace.from_table(target)
        right_space = RowSpace.from_table(right_table)
        rowspace = _joined_rowspace(left_space, right_space, joined, resolved, bindings=bindings)
        if rowspace is None:
            return None
        if any(binding.get("kind") == "grouped_numeric_distinct" for binding in bindings.values()):
            right_domain = metadata[right].get("domain") or match_name
            numeric = _pair_numeric_columns(
                bindings, left_space, right_space, joined, domain, right_domain,
                match_name, set(keys))
            if numeric is None:
                return None
            rowspace = rowspace.with_columns(numeric)
        states = check_rowspace_states(
            rule.get("Check"), domain, rowspace,
            table_eval=rebased_table_eval(left_space, right_space, match_name, joined),
        )
        if states is None:
            return None
        if any(state is None for state in states):
            # A joined table can still prove its own row-level outcome when
            # every joined row is indeterminate: execution reports the table
            # as row-skipped and emits no findings.  Mixed decisive and
            # indeterminate rows need the full indeterminate projection
            # contract, which this expectation does not reconstruct.
            if all(state is None for state in states):
                continue
            return None
        occurrence = Counter()
        expanded_outputs = [_expand(output, domain) for output in outputs]
        expanded_grouping = [_expand(name, domain) for name in grouping]
        if (len(set(expanded_outputs)) != len(expanded_outputs)
                or len(set(expanded_grouping)) != len(expanded_grouping)):
            return None
        for pair_index, ((left_row, right_row), state) in enumerate(zip(joined, states)):
            if state is not True:
                continue
            values = {}
            sources = {}
            for key in expanded_outputs:
                if key in rowspace.columns:
                    values[key] = rowspace.columns[key].values[pair_index]
                    if key in resolved:
                        sources[key] = resolved[key][0]
                elif not key.startswith("$"):
                    values[key] = "Not in dataset"
                else:
                    return None
            evidence = {
                key: column.values[pair_index]
                for key, column in rowspace.columns.items()
            }
            evidence_sources = {
                key: resolution[0]
                for key, resolution in resolved.items()
                if key in rowspace.columns
            }
            row_number = left_row + 1
            ordinal = occurrence[row_number]
            occurrence[row_number] += 1
            group_key = []
            for key in expanded_grouping:
                if key not in rowspace.columns:
                    return None
                group_key.append(rowspace.columns[key].values[pair_index])
            pair = {
                "table": target_name, "left_row": row_number, "right_row": (
                    right_row + 1 if right_row is not None else None
                ),
                "values": values, "sources": sources, "fails": True,
                "evidence": evidence, "evidence_sources": evidence_sources,
                "group_key": tuple(group_key),
            }
            pairs.append(pair)
            findings.setdefault(target_name, []).append({"row_number": row_number, "values": values})
            if right_row is not None:
                origins[target_name, row_number, ordinal] = right, right_row + 1

    if not pairs:
        return None
    is_group = rule.get("Sensitivity") == "Group"
    annotation_pairs = pairs
    if is_group:
        collapsed = []
        representatives = {}
        for pair in pairs:
            key = (pair["table"], pair["group_key"])
            if key in representatives:
                if representatives[key]["values"] != pair["values"]:
                    return None  # one authored group cannot evidence differing contributor values yet
                continue
            representatives[key] = pair
            collapsed.append(pair)
        annotation_pairs = collapsed
    if annotated and not _joined_annotations_agree(
            annotation_pairs, groups, dollar, applicable, right, sheets, row_maps, match_name,
            group_variable_annotations=is_group):
        return None
    if is_group:
        grouped_findings = {}
        grouping = rule.get("Grouping_Variables") or []
        for name, items in findings.items():
            domain = metadata[name].get("domain")
            keys_expanded = [_expand(key, domain) for key in grouping]
            folded = {}
            pairs_for_target = [pair for pair in pairs if pair["table"] == name]
            if len(pairs_for_target) != len(items):
                return None
            for item, pair in zip(items, pairs_for_target):
                key = pair["group_key"]
                group = folded.setdefault(key, {
                    "key": dict(zip(keys_expanded, key)), "contributors": [],
                })
                group["contributors"].append(item)
            grouped_findings[name] = list(folded.values())
        findings = grouped_findings
        origins = None  # the serialized Group report does not expose per-pair source origins
    return findings, origins


def _orthogonal_dataset_match_spec(rule):
    matches = rule.get("Match Datasets")
    if (rule.get("Rule Type") != "Record Data" or rule.get("Sensitivity") != "Dataset"
            or rule.get("Grouping_Variables") or not isinstance(matches, list) or len(matches) != 1
            or not isinstance(matches[0], dict)):
        return None
    spec = matches[0]
    if set(spec) - {"Keys", "Name", "Join Type"} or not {"Keys", "Name"} <= set(spec):
        return None
    name, keys = spec.get("Name"), spec.get("Keys")
    join = spec.get("Join Type", "inner")
    if (not isinstance(name, str) or not re.fullmatch(r"[A-Z][A-Z0-9]*", name)
            or name in ("ALL", "RELREC", "SUPP--") or name.startswith(("SUPP", "SQAP"))
            or not isinstance(keys, list) or not keys
            or not all(isinstance(key, str) and re.fullmatch(r"[A-Z][A-Z0-9_]*", key) for key in keys)
            or len(keys) != len(set(keys)) or not isinstance(join, str)
            or join.lower() not in ("inner", "left")):
        return None
    return name, keys, join.lower()


def _projection_text(cell):
    if cell is None or cell == "":
        return None
    if isinstance(cell, bool) or not isinstance(cell, (str, int, float)):
        return ...
    if type(cell) is float:
        if cell != cell:
            return None
        if cell in (float("inf"), float("-inf")):
            return ...
        return _rust_f64_display(cell)
    return str(cell)


def _matched_column_projection(table, rows):
    """Dataset projection of one original-table column over failing pairs."""
    cells = {}
    for row in rows:
        cell = table[row].as_py() if hasattr(table[row], "as_py") else table[row]
        text = _projection_text(cell)
        if text is ...:
            return None
        if text is not None:
            cells.setdefault(row, text)
    ordered_rows = sorted(cells)
    if not ordered_rows:
        return {"value": "", "contributions": []}
    by_value = {}
    for row in ordered_rows:
        by_value.setdefault(cells[row], []).append(row + 1)
    return {
        "value": ", ".join(text.replace("\\", "\\\\").replace(",", "\\,") for text in by_value),
        "contributions": [{"value": text, "row_numbers": rows} for text, rows in by_value.items()],
    }


def orthogonal_joined_dataset_expectation(rule, sheets, validation, row_maps, metadata, applicable,
                                          references=None):
    """Independent findings for a Basic-joined Dataset-sensitivity scan.

    The scan itself evaluates joined row pairs.  Once pairs fail, outputs
    project back from the original tables over the unique source rows of
    those failing pairs; scalar operation outputs carry no source input.
    """
    spec = _orthogonal_dataset_match_spec(rule)
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    operations = rule.get("Operations") or []
    if (spec is None or not isinstance(outputs, list) or not outputs
            or not all(isinstance(output, str) and output for output in outputs)
            or len(outputs) != len(set(outputs)) or not isinstance(operations, list)
            or not applicable):
        return None
    match_name, keys, join = spec
    right_candidates = [
        name for name in metadata if Path(name).stem.upper() == match_name and name in sheets
    ]
    if len(right_candidates) != 1:
        return None
    right = right_candidates[0]
    annotations = _joined_annotation_groups(validation, row_maps, sheets)
    if annotations is None:
        return None
    groups, dollar, annotated = annotations
    tables = {name: dataset_table(sheets, name, None) for name in metadata if name in sheets}
    if right not in tables or any(name not in tables for name in applicable):
        return None
    if any(len(set(table.column_names)) != len(table.column_names) for table in tables.values()):
        return None
    inventory = list(metadata)
    findings = {}
    for target_name in applicable:
        target = tables[target_name]
        right_table = tables[right]
        joined = _match_pairs(target, right_table, keys, join)
        if joined is None or not joined:
            return None
        domain = metadata[target_name].get("domain")
        bindings = evaluate_operations(
            operations, target_name, tables, metadata, _ig_document(references),
            references=references, row_scan=True,
        )
        if bindings is None:
            return None
        names = set(outputs) | _check_value_names(rule.get("Check"))
        resolved = _resolve_joined_names(names, domain, match_name, target, right_table)
        if resolved is None:
            return None
        left_space = RowSpace.from_table(target)
        right_space = RowSpace.from_table(right_table)
        rowspace = _joined_rowspace(left_space, right_space, joined, resolved, bindings=bindings)
        if rowspace is None:
            return None
        states = check_rowspace_states(
            rule.get("Check"), domain, rowspace,
            table_eval=rebased_table_eval(left_space, right_space, match_name, joined),
        )
        if states is None or any(state is None for state in states):
            return None
        failing_indexes = [index for index, state in enumerate(states) if state is True]
        if not failing_indexes:
            continue
        failing_pairs = [joined[index] for index in failing_indexes]
        failing_rows = []
        matched_rows = []
        for left_row, right_row in failing_pairs:
            if not failing_rows or failing_rows[-1] != left_row + 1:
                failing_rows.append(left_row + 1)
            matched_rows.append([left_row + 1, right_row + 1 if right_row is not None else None])
        values = {}
        pseudo_values = {}
        sources = {}
        for output in outputs:
            key = _expand(output, domain)
            if key.startswith("$"):
                binding = bindings.get(key)
                if binding is None or binding.get("kind") != "scalar":
                    return None
                values[key] = {"value": binding["value"], "source_input_index": None}
                pseudo_values[key] = binding["value"]
                continue
            if key not in resolved or key not in rowspace.columns:
                return None
            side, physical = resolved[key]
            source_table = target if side == "left" else right_table
            source_file = target_name if side == "left" else right
            rows = []
            for left_row, right_row in failing_pairs:
                origin = left_row if side == "left" else right_row
                if origin is not None:
                    rows.append(origin)
            column = source_table[physical]
            projection = _matched_column_projection(column, rows)
            if projection is None:
                return None
            projection["source_input_index"] = inventory.index(source_file)
            values[key] = projection
            pseudo_values[key] = rowspace.columns[key].values[failing_indexes[0]]
            sources[key] = side
        finding = {"failing_row_numbers": failing_rows, "values": values,
                   "matched_rows": matched_rows}
        # Dataset annotations cite the same physical joined rows.  Reuse the
        # exact group matcher with the first failing pair as row-level evidence;
        # this adopted shape requires one authored error group per failing pair.
        pairs = []
        for pair_index, (left_row, right_row) in zip(failing_indexes, failing_pairs):
            evidence = {name: column.values[pair_index] for name, column in rowspace.columns.items()}
            pair_values = {}
            for output in outputs:
                key = _expand(output, domain)
                if key in rowspace.columns:
                    pair_values[key] = rowspace.columns[key].values[pair_index]
                elif key in pseudo_values:
                    pair_values[key] = pseudo_values[key]
            pairs.append({
                "table": target_name, "left_row": left_row + 1,
                "right_row": right_row + 1 if right_row is not None else None,
                "values": pair_values, "sources": sources, "fails": True,
                "evidence": evidence,
                "evidence_sources": {name: resolution[0] for name, resolution in resolved.items()
                                     if name in rowspace.columns},
            })
        if annotated and not _joined_annotations_agree(
                pairs, groups, dollar, [target_name], right, sheets, row_maps, match_name):
            return None
        findings[target_name] = [finding]
    return (findings, None) if findings else None


def orthogonal_joined_record_outcomes(rule, sheets, metadata, applicable, references=None):
    """Independent three-valued outcomes for a Basic-joined Record check.

    Returns ``(outcomes, positions)`` with one entry per applicable
    target the joined evaluation supports — ``outcomes[name]`` is
    ``fail``, ``skip``, or ``pass`` and ``positions[name]`` lists the
    decisively failing one-based left rows.  Targets the evaluation does
    not support abstain — including rowful targets whose join pairs
    nothing, since their skip carries the ``no_matched_rows`` contract
    this derivation does not predict.  None when the match shape is not
    an independently evaluable Basic join at all.
    """
    spec = _orthogonal_basic_spec(rule)
    operations = rule.get("Operations") or []
    if (spec is None or rule.get("Sensitivity") != "Record"
            or not isinstance(operations, list) or not applicable):
        return None
    match_name, keys, join = spec
    right_candidates = [
        name for name in metadata if Path(name).stem.upper() == match_name and name in sheets
    ]
    if len(right_candidates) != 1:
        return None
    right = right_candidates[0]
    tables = {name: dataset_table(sheets, name, None) for name in metadata if name in sheets}
    if right not in tables or any(name not in tables for name in applicable):
        return None
    right_table = tables[right]
    if len(set(right_table.column_names)) != len(right_table.column_names):
        return None
    outcomes, positions = {}, {}
    for target_name in applicable:
        target = tables[target_name]
        if len(set(target.column_names)) != len(target.column_names):
            continue
        joined = _match_pairs(target, right_table, keys, join)
        if joined is None or not joined:
            continue  # unsupported keys, and the no-pair/empty skip contracts, abstain
        domain = metadata[target_name].get("domain")
        bindings = evaluate_operations(operations, target_name, tables, metadata, _ig_document(references), row_scan=True)
        if bindings is None:
            continue
        names = _check_value_names(rule.get("Check"))
        resolved = _resolve_joined_names(names, domain, match_name, target, right_table)
        if resolved is None:
            continue
        left_space = RowSpace.from_table(target)
        right_space = RowSpace.from_table(right_table)
        rowspace = _joined_rowspace(left_space, right_space, joined, resolved, bindings=bindings)
        if rowspace is None:
            continue
        if any(binding.get("kind") == "grouped_numeric_distinct" for binding in bindings.values()):
            continue  # pair-wise numeric projection is annotation evidence, not needed here
        states = check_rowspace_states(
            rule.get("Check"), domain, rowspace,
            table_eval=rebased_table_eval(left_space, right_space, match_name, joined),
        )
        if states is None:
            continue
        failing = sorted({left_row + 1 for (left_row, _), state in zip(joined, states) if state is True})
        if failing:
            positions[target_name] = failing
        outcomes[target_name] = "fail" if failing else "skip" if None in states else "pass"
    return outcomes, positions


def _basic_spec(rule):
    matches = rule.get("Match Datasets")
    if (rule.get("Rule Type") != "Record Data" or rule.get("Sensitivity") != "Record"
            or not isinstance(matches, list) or len(matches) != 1
            or not isinstance(matches[0], dict) or set(matches[0]) != {"Keys", "Name"}):
        return None
    spec = matches[0]
    keys, domain = spec["Keys"], spec["Name"]
    if (not isinstance(keys, list) or not keys
            or not all(isinstance(key, str) and re.fullmatch(r"[A-Z][A-Z0-9]*", key) for key in keys)
            or len(keys) != len(set(keys))
            or not isinstance(domain, str) or not re.fullmatch(r"[A-Z][A-Z0-9]", domain)):
        return None  # No SUPP, RELREC, or Child semantics here.
    return keys, domain


def joined_expectation(rule, sheets, validation, row_maps, metadata, applicable, references=None):
    relrec = orthogonal_relrec_record_expectation(
        rule, sheets, validation, row_maps, metadata, applicable,
    )
    if relrec is not None:
        return relrec
    supp = orthogonal_supp_record_expectation(
        rule, sheets, validation, row_maps, metadata, applicable, references=references,
    )
    if supp is not None:
        return supp
    dataset = orthogonal_joined_dataset_expectation(
        rule, sheets, validation, row_maps, metadata, applicable, references=references,
    )
    if dataset is not None:
        return dataset
    orthogonal = orthogonal_joined_record_expectation(
        rule, sheets, validation, row_maps, metadata, applicable, references=references,
    )
    if orthogonal is not None:
        return orthogonal
    if rule.get("Operations"):
        return _distinct_join_expectation(rule, sheets, validation, row_maps, metadata, applicable)
    spec = _basic_spec(rule)
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if (spec is None
            or not isinstance(outputs, list) or not all(isinstance(key, str) for key in outputs)):
        return None
    keys, domain = spec
    candidates = [name for name in metadata if name.upper() == f"{domain}.XPT"]
    if len(candidates) != 1 or candidates[0] in applicable:
        return None
    right, = candidates
    notes, issues, _ = validation_groups(validation, row_maps, sheets)
    if issues or not notes or any(note["level"] != "record" or "row" not in note for note in notes):
        return None
    tables = {name: dataset_table(sheets, name, None) for name in [right, *applicable]}
    if any(table.column_names.count(key) != 1 for table in tables.values() for key in keys):
        return None

    def key_of(table, index):
        key = tuple(table[name][index].as_py() for name in keys)
        return key if all(isinstance(value, str) and value for value in key) else None

    right_table = tables[right]
    index = {}
    for position in range(right_table.num_rows):
        if (key := key_of(right_table, position)) is not None:
            index.setdefault(key, []).append(position + 1)
    # A report with no joined rows needs a different skip contract, not pass.
    if any(not any(key_of(tables[name], row) in index for row in range(tables[name].num_rows))
           for name in applicable):
        return None
    group_col = next(col for col, label in validation[1].items() if label == "Error group")
    groups = {}
    for note in notes:
        group = validation[note["validation_rows"][0]][group_col]
        groups.setdefault(group, []).append(note)

    findings, origins = {}, {}
    for group in groups.values():
        targets = [note for note in group if note["table"] in applicable]
        others = [note for note in group if note["table"] not in applicable]
        if len(targets) != 1 or len(others) > 1:
            return None
        target, = targets
        name, row = target["table"], target["row"]
        left = tables[name]
        right_rows = index.get(key_of(left, row - 1), [])
        if len(right_rows) != 1:
            return None
        right_row, = right_rows
        if others and (others[0]["table"], others[0]["row"]) != (right, right_row):
            return None
        if (name, row, 0) in origins:
            return None
        cells = {}
        for table_name, number in ((name, row), (right, right_row)):
            table = tables[table_name]
            for column in table.column_names:
                cells.setdefault(column, []).append((table_name, number))

        def cell(column):
            locations = cells.get(column, [])
            if len(locations) != 1:
                return None
            source, number = locations[0]
            return tables[source][column][number - 1].as_py(), source, number

        values = {}
        for output in outputs:
            qualifier = metadata[name].get("domain")
            column = qualifier + output[2:] if qualifier and output.startswith("--") else output
            projected = cell(column)
            if projected is None or column in values:
                return None
            values[column] = projected[0]
        for note in group:
            for column, annotated in note["values"].items():
                table_name = note["table"]
                if tables[table_name].column_names.count(column) == 1:
                    source, number = table_name, note["row"]
                    value = tables[source][column][number - 1].as_py()
                elif projected := cell(column):
                    value, source, number = projected
                else:
                    return None
                if not (equal(annotated, value) or source_number_agrees(
                    {**note, "table": source, "row": number}, column, annotated, value, sheets, row_maps
                )):
                    return None
        findings.setdefault(name, []).append({"row_number": row, "values": values})
        origins[name, row, 0] = right, right_row
    return findings, origins


def _present(value):
    return value not in (None, "") and not (type(value) is float and isnan(value))


def _join_columns(sheets, names):
    columns = {}
    for name in names:
        table = dataset_table(sheets, name, None)
        if len(set(table.column_names)) != len(table.column_names):
            return None
        columns[name] = {key: table[key].to_pylist() for key in table.column_names}
    return columns


def _bind_check(check, columns, members, guarded=frozenset()):
    if not isinstance(check, dict):
        return None
    if len(check) == 1:
        for mode, combine in (("all", all), ("any", any)):
            children = check.get(mode)
            if not isinstance(children, list) or not children:
                continue
            guards = frozenset()
            if mode == "any":
                guards = {child["name"] for child in children if isinstance(child, dict)
                          and set(child) == {"name", "operator"}
                          and child["operator"] == "not_exists" and isinstance(child["name"], str)}
            predicates = [_bind_check(child, columns, members, guards) for child in children]
            if all(predicate is not None for predicate in predicates):
                return lambda cell: combine(predicate(cell) for predicate in predicates)
    name, operator = check.get("name"), check.get("operator")
    if not isinstance(name, str):
        return None
    if operator in ("exists", "not_exists") and set(check) == {"name", "operator"}:
        return lambda cell: (name in columns) == (operator == "exists")
    if name not in columns:
        # The sibling not_exists already decides this any. Only bind
        # the guarded missing-column form used by the independent check.
        if (name in guarded and operator == "equal_to"
                and set(check) == {"name", "operator", "value", "value_is_literal"}
                and type(check["value"]) is str and check["value_is_literal"] is True):
            return lambda cell: False
        return None
    if operator in ("empty", "non_empty") and set(check) == {"name", "operator"}:
        return lambda cell: _present(cell(name)) == (operator == "non_empty")
    value = check.get("value")
    if (operator in ("equal_to", "not_equal_to") and type(value) is str and value
            and set(check) == {"name", "operator", "value", "value_is_literal"}
            and check["value_is_literal"] is True):
        return lambda cell: (cell(name) == value) == (operator == "equal_to")
    if (operator in ("equal_to", "not_equal_to") and isinstance(value, str)
            and set(check) == {"name", "operator", "value"} and value in columns):
        left_types = {type(item) for item in columns[name] if _present(item)}
        right_types = {type(item) for item in columns[value] if _present(item)}
        types = left_types | right_types
        if len(types) > 1 or types - {int, float, str}:
            return None

        def compare(cell):
            left, right = cell(name), cell(value)
            if not (_present(left) or _present(right)):
                return False
            same = _present(left) and _present(right) and left == right
            return same == (operator == "equal_to")

        return compare
    if (operator in ("is_contained_by", "is_not_contained_by") and isinstance(value, str)
            and value in members and set(check) == {"name", "operator", "value"}):
        return lambda cell: (_present(cell(name)) and cell(name) in members[value]) == (
            operator == "is_contained_by"
        )
    return None


def _distinct_join_expectation(rule, sheets, validation, row_maps, metadata, applicable):
    """Enumerate inner-join pairs and check a narrow, independent predicate subset."""
    spec = _basic_spec(rule)
    operations = rule["Operations"]
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    if (spec is None or not isinstance(operations, list)
            or not isinstance(outputs, list) or not all(isinstance(key, str) for key in outputs)
            or len(set(outputs)) != len(outputs) or not applicable):
        return None
    keys, domain = spec
    right = f"{domain.lower()}.xpt"
    if right not in metadata:
        return None
    operations_by_id = {}
    for op in operations:
        if (not isinstance(op, dict) or op.keys() - {"domain", "id", "name", "operator"}
                or op.get("operator") != "distinct"
                or not all(isinstance(op.get(key), str) for key in ("id", "name"))
                or not op["id"].startswith("$") or op["id"] in operations_by_id):
            return None
        sources = [name for name, item in metadata.items() if item.get("domain") == op.get("domain")]
        if "domain" in op and len(sources) != 1:
            return None
        operations_by_id[op["id"]] = (sources[0] if "domain" in op else None, op["name"])
    columns = _join_columns(sheets, {*applicable, right, *(
        source for source, _ in operations_by_id.values() if source is not None
    )})
    if columns is None or any(not set(keys) <= columns[name].keys() for name in {*applicable, right}):
        return None

    def keyed_rows(name):
        for row, key in enumerate(zip(*(columns[name][field] for field in keys)), 1):
            if all(_present(part) for part in key):
                yield row, key

    index = {}
    for row, key in keyed_rows(right):
        index.setdefault(key, []).append(row)
    findings, origins = {}, {}
    for name in applicable:
        left, other = columns[name], columns[right]
        members = {}
        for identifier, (source, column) in operations_by_id.items():
            cells = columns[source if source is not None else name]
            if column not in cells:
                return None
            members[identifier] = {value for value in cells[column] if _present(value)}
        right_names = {f"{domain}.{key}": key for key in other}
        fields = {**other, **left, **{alias: other[key] for alias, key in right_names.items()}}
        predicate = _bind_check(rule.get("Check"), fields, members)
        if predicate is None or not set(outputs) <= fields.keys():
            return None
        has_pair = False
        for row, key in keyed_rows(name):
            ordinal = 0
            for right_row in index.get(key, ()):
                has_pair = True

                def cell(field):
                    if field in right_names:
                        return other[right_names[field]][right_row - 1]
                    return (left[field][row - 1] if field in left else
                            other[field][right_row - 1] if field in other else None)

                if predicate(cell):
                    values = {field: cell(field) for field in outputs}
                    findings.setdefault(name, []).append({"row_number": row, "values": values})
                    origins[name, row, ordinal] = right, right_row
                    ordinal += 1
        if not has_pair:
            return None  # The independent outcome for this report would not be pass.
    if not _distinct_join_notes_agree(validation, row_maps, sheets, columns, applicable, origins,
                                      right, domain):
        return None
    return findings, origins


def _distinct_join_notes_agree(validation, row_maps, sheets, columns, applicable, origins,
                                right, qualifier):
    notes, issues, partial = validation_groups(validation, row_maps, sheets, record_schema=True)
    if issues or partial or not notes or any(note["level"] != "record" or "row" not in note for note in notes):
        return False
    targets = {(name, row) for name, row, _ in origins}
    sources_by_target = {}
    for (name, row, _), source in origins.items():
        sources_by_target.setdefault((name, row), set()).add(source)
    group_column = next(col for col, value in validation[1].items() if value == "Error group")
    groups = {}
    for note in notes:
        name, row = note["table"], note["row"]
        if name not in columns or not note["values"]:
            return False
        for column, annotated in note["values"].items():
            if name == right and column.startswith(f"{qualifier}."):
                column = column.split(".", 1)[1]
            if column not in columns[name]:
                # A blank annotation cannot supply a cell value for a foreign
                # column; the independently bound Check and source supply it.
                if (annotated is not None or name not in applicable
                        or not any(column in columns[source] for source, _ in sources_by_target.get((name, row), ()))):
                    return False
                continue
            physical = columns[name][column][row - 1]
            if not (equal(annotated, physical) or source_number_agrees(
                note, column, annotated, physical, sheets, row_maps,
            )):
                return False
        group = validation[note["validation_rows"][0]][group_column]
        groups.setdefault(group, []).append((name, row))
    annotated_targets = set()
    for locations in groups.values():
        left = [location for location in locations if location[0] in applicable]
        if len(left) != 1 or left[0] not in targets or left[0] in annotated_targets:
            return False
        annotated_targets.add(left[0])
        if any(location not in sources_by_target[left[0]]
               for location in locations if location[0] not in applicable):
            return False
    return bool(targets) and annotated_targets == targets


def observed_join_origins(record):
    reports = record["result"].get("reports", [])
    inputs = record["datasets"]
    result = {}
    occurrences = []
    for report in reports:
        counts = Counter()
        keys = []
        for finding in report["findings"]:
            row = finding.get("row_number")
            keys.append((report["file_name"], row, counts[row]))
            counts[row] += 1
        occurrences.append(keys)
    for target, finding, source, row in record.get("match_origins", []):
        if not (0 <= target < len(reports) and 0 <= source < len(inputs)):
            return None
        if not 0 <= finding < len(occurrences[target]):
            return None
        key = occurrences[target][finding]
        if key in result:
            return None
        result[key] = inputs[source]["file"], row
    return result

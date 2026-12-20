"""Independent outcomes for adopted Define-XML VLM value checks.

The evaluator is deliberately narrower than the engine.  It supports the
published CORE-002126/002127 shape: a root ``all`` containing one literal
``variable_name`` selector, literal ``define_vlm_ccode`` comparisons, and
sibling presence or literal-text comparisons.  It reads the workbook and
Define-XML evidence directly and returns an outcome only when applicability
and any row-level indeterminacy are both proved.  Anything ambiguous or
unsupported simply produces no expectation.
"""

import re
from dataclasses import dataclass
from pathlib import Path
from xml.etree import ElementTree

import pyarrow as pa

from published_inputs import dataset_table


class _Abstain(Exception):
    """Internal control flow for conservative evidence abstention."""


@dataclass(frozen=True)
class VlmTableExpectation:
    """A proven outcome for one submitted table.

    Row numbers are logical submitted rows, one-based.  `item_oids` retains
    the ValueListDef ItemRef document order used by the evaluation.
    """

    outcome: str
    applicable_rows: tuple[int, ...]
    indeterminate_rows: tuple[int, ...]
    failing_rows: tuple[int, ...]
    item_oids: tuple[str, ...]
    missing_check_columns: tuple[str, ...]

    @property
    def proven_row_skip(self):
        """Whether this is skip evidence caused by proved indeterminate rows."""
        return self.outcome == "skip" and bool(self.indeterminate_rows)


@dataclass(frozen=True)
class _SiblingLeaf:
    column: str
    operator: str
    value: str | None


@dataclass(frozen=True)
class _Shape:
    variable: str
    ccode_leaves: tuple[_SiblingLeaf, ...]
    sibling_leaves: tuple[_SiblingLeaf, ...]


@dataclass(frozen=True)
class _Range:
    column: str
    comparator: str
    values: tuple[str, ...]


@dataclass(frozen=True)
class _Item:
    oid: str
    ccode: str | None
    ranges: tuple[_Range, ...]


@dataclass(frozen=True)
class _Define:
    groups: tuple[ElementTree.Element, ...]
    item_defs: dict[str, list[ElementTree.Element]]
    value_lists: dict[str, list[ElementTree.Element]]
    where_clauses: dict[str, list[ElementTree.Element]]
    codelists: dict[str, list[ElementTree.Element]]


def _local(name):
    return name.rsplit("}", 1)[-1]


def _children(node, name):
    return [child for child in list(node) if _local(child.tag) == name]


def _descendants(node, name):
    return [child for child in node.iter() if _local(child.tag) == name]


def _attribute(node, name):
    namespaced = [value for key, value in node.attrib.items() if key.startswith("{") and _local(key) == name]
    if len(namespaced) == 1:
        return namespaced[0]
    if len(namespaced) > 1:
        return None
    return node.attrib.get(name)


def _direct_text(node):
    pieces = [node.text or ""]
    pieces.extend(child.tail or "" for child in list(node))
    return "".join(pieces)


def _unique(index, oid, label):
    matches = index.get(oid or "", [])
    if len(matches) != 1:
        raise _Abstain(f"{label} reference {oid!r} is missing or ambiguous")
    return matches[0]


def _valid_column_pattern(name):
    return isinstance(name, str) and (
        re.fullmatch(r"[A-Z][A-Z0-9]{0,7}", name) is not None
        or re.fullmatch(r"--[A-Z0-9]{1,6}", name) is not None
    )


def _expand(name, domain):
    return domain + name[2:] if domain and name.startswith("--") else name


def _shape(rule):
    if (not isinstance(rule, dict)
            or rule.get("Rule Type") != "Value Check against Define XML VLM"
            or rule.get("Sensitivity") != "Record"
            or any(rule.get(key) for key in ("Operations", "Match Datasets", "Grouping_Variables"))):
        raise _Abstain("not the adopted VLM rule shape")
    check = rule.get("Check")
    if not isinstance(check, dict) or set(check) != {"all"}:
        raise _Abstain("the adopted VLM check is a single root all")
    leaves = check["all"]
    if not isinstance(leaves, list) or not leaves:
        raise _Abstain("the root all has no leaves")

    selectors = []
    ccodes = []
    siblings = []
    for leaf in leaves:
        if not isinstance(leaf, dict) or not isinstance(leaf.get("name"), str):
            raise _Abstain("unsupported VLM leaf")
        name, operator = leaf["name"], leaf.get("operator")
        literal = (
            leaf.keys() == {"name", "operator", "value", "value_is_literal"}
            and leaf["value_is_literal"] is True
            and type(leaf.get("value")) is str
            and leaf["value"] != ""
            and operator in ("equal_to", "not_equal_to")
        )
        if name == "variable_name":
            if not literal or operator != "equal_to" or not _valid_column_pattern(leaf["value"]):
                raise _Abstain("unsupported variable_name selector")
            selectors.append(leaf["value"])
            continue
        if name == "define_vlm_ccode":
            if not literal:
                raise _Abstain("unsupported define_vlm_ccode leaf")
            ccodes.append(_SiblingLeaf(name, operator, leaf["value"]))
            continue
        if leaf.keys() == {"name", "operator"} and operator in ("empty", "non_empty"):
            if not _valid_column_pattern(name):
                raise _Abstain("unsupported sibling column name")
            siblings.append(_SiblingLeaf(name, operator, None))
        elif literal:
            if not _valid_column_pattern(name):
                raise _Abstain("unsupported sibling column name")
            siblings.append(_SiblingLeaf(name, operator, leaf["value"]))
        else:
            raise _Abstain("unsupported sibling leaf")
    if len(selectors) != 1 or not ccodes or not siblings:
        raise _Abstain("the adopted selector/ccode/sibling leaf set is incomplete")
    return _Shape(selectors[0], tuple(ccodes), tuple(siblings))


def _parse_define(path):
    try:
        root = ElementTree.parse(path).getroot()
    except (OSError, ElementTree.ParseError) as error:
        raise _Abstain(f"cannot parse Define XML: {error}") from error
    versions = _descendants(root, "MetaDataVersion")
    if len(versions) != 1:
        raise _Abstain("Define XML does not have exactly one MetaDataVersion")
    version, = versions

    def indexed(name):
        result = {}
        for node in _children(version, name):
            oid = node.get("OID")
            if oid:
                result.setdefault(oid, []).append(node)
        return result

    return _Define(
        groups=tuple(_children(version, "ItemGroupDef")),
        item_defs=indexed("ItemDef"),
        value_lists=indexed("ValueListDef"),
        where_clauses=indexed("WhereClauseDef"),
        codelists=indexed("CodeList"),
    )


def _ext_code_id(codelist):
    aliases = [alias for alias in _children(codelist, "Alias") if alias.get("Context") == "nci:ExtCodeID"]
    if len(aliases) > 1:
        raise _Abstain("a codelist has ambiguous nci:ExtCodeID aliases")
    return aliases[0].get("Name") if aliases else None


def _group_definition(define, submission_name, variable):
    matches = [
        group for group in define.groups
        if (group.get("Name") or "").upper() == submission_name.upper()
    ]
    if len(matches) != 1:
        raise _Abstain("submitted dataset does not resolve to one ItemGroupDef")
    group, = matches
    item_refs = _children(group, "ItemRef")
    item_oids = [ref.get("ItemOID") for ref in item_refs]
    if not item_oids or len(set(item_oids)) != len(item_oids):
        raise _Abstain("ItemGroupDef ItemRefs are missing or repeated")
    variables = []
    for oid in item_oids:
        item = _unique(define.item_defs, oid, "ItemGroupDef ItemDef")
        name = item.get("Name")
        if not name:
            raise _Abstain("an ItemGroupDef ItemDef has no Name")
        variables.append(item)
    selected = [item for item in variables if item.get("Name") == variable]
    if len(selected) > 1:
        raise _Abstain("the selected variable is ambiguous in the ItemGroupDef")
    if not selected:
        return None
    return group, selected[0]


def _bind_vlm_items(define, variable_item):
    value_refs = _children(variable_item, "ValueListRef")
    if not value_refs:
        return None
    if len(value_refs) != 1:
        raise _Abstain("the selected variable has ambiguous ValueListRef rows")
    list_oid = value_refs[0].get("ValueListOID")
    value_list = _unique(define.value_lists, list_oid, "ValueListDef")
    item_refs = _children(value_list, "ItemRef")
    if not item_refs:
        raise _Abstain("ValueListDef has no ItemRef rows")

    bound = []
    for ref in item_refs:
        item_oid = ref.get("ItemOID")
        item = _unique(define.item_defs, item_oid, "VLM ItemDef")
        where_refs = _children(ref, "WhereClauseRef")
        if len(where_refs) != 1:
            raise _Abstain("a VLM ItemRef has a missing or ambiguous WhereClauseRef")
        where_oid = where_refs[0].get("WhereClauseOID")
        where = _unique(define.where_clauses, where_oid, "WhereClauseDef")
        range_nodes = _children(where, "RangeCheck")
        if not range_nodes:
            raise _Abstain("WhereClauseDef has no RangeCheck rows")

        ranges = []
        for node in range_nodes:
            comparator = node.get("Comparator")
            if comparator not in ("EQ", "IN"):
                raise _Abstain("unsupported WhereClause comparator")
            range_item_oid = _attribute(node, "ItemOID")
            range_item = _unique(define.item_defs, range_item_oid, "RangeCheck ItemDef")
            column = range_item.get("Name")
            values = tuple(_direct_text(value) for value in _children(node, "CheckValue"))
            if not column or not values:
                raise _Abstain("RangeCheck is missing its column or CheckValue")
            consumed = values[:1] if comparator == "EQ" else values
            ranges.append(_Range(column, comparator, consumed))

        if item.get("Name") != variable_item.get("Name"):
            raise _Abstain("a VLM ItemDef does not represent the selected variable")
        codelist_refs = _children(item, "CodeListRef")
        ccode = None
        if codelist_refs:
            if len(codelist_refs) != 1:
                raise _Abstain("a VLM ItemDef has ambiguous CodeListRef rows")
            codelist_oid = codelist_refs[0].get("CodeListOID")
            codelist = _unique(define.codelists, codelist_oid, "VLM CodeList")
            ccode = _ext_code_id(codelist)
        bound.append(_Item(item_oid, ccode, tuple(ranges)))
    return tuple(bound)


def _parse_int(text):
    if text == "":
        return None
    if re.fullmatch(r"[+-]?[0-9]+", text) is None:
        raise _Abstain("an integer CheckValue does not parse")
    value = int(text)
    if not -(2 ** 63) <= value < 2 ** 63:
        raise _Abstain("an integer CheckValue is outside Int64")
    return value


def _parse_float(text):
    if text == "":
        return None
    # Python's float() accepts underscores and non-ASCII digits, but the
    # engine's Rust f64 parser does not; reject them before parsing.
    if text != text.strip() or not text.isascii() or "_" in text:
        raise _Abstain("a float CheckValue has unsupported syntax")
    try:
        value = float(text)
    except ValueError as error:
        raise _Abstain("a float CheckValue does not parse") from error
    if value != value:
        raise _Abstain("NaN CheckValue comparison is unsupported")
    return 0.0 if value == 0.0 else value


def _prepared_ranges(item, table):
    prepared = []
    for range_ in item.ranges:
        if range_.column not in table.column_names:
            raise _Abstain("a where-clause column is missing")
        index = table.column_names.index(range_.column)
        data_type = table.schema.field(index).type
        if pa.types.is_string(data_type) or pa.types.is_large_string(data_type):
            kind = "text"
            values = range_.values
        elif pa.types.is_int64(data_type):
            kind = "int"
            values = tuple(_parse_int(text) for text in range_.values)
        elif pa.types.is_float64(data_type):
            kind = "float"
            values = tuple(_parse_float(text) for text in range_.values)
        else:
            raise _Abstain("a where-clause column has an unsupported type")
        prepared.append((range_.column, range_.comparator, kind, values))
    return tuple(prepared)


def _range_holds(prepared, row, columns):
    for column, comparator, kind, values in prepared:
        cell = columns[column][row]
        if kind == "text":
            tests = [cell == value or (cell is None and value == "") for value in values]
        elif cell is None:
            tests = [value is None for value in values]
        elif kind == "int":
            tests = [type(cell) is int and cell == value for value in values]
        else:
            tests = [type(cell) is float and cell == value for value in values]
        holds = tests[0] if comparator == "EQ" else any(tests)
        if not holds:
            return False
    return True


def _literal_holds(cell, operator, value):
    same = cell == value
    return same if operator == "equal_to" else not same


def _leaf_state(leaf, row, columns, present_types, variable, ccode):
    if leaf.column == "variable_name":
        return _literal_holds(variable, leaf.operator, leaf.value)
    if leaf.column == "define_vlm_ccode":
        return _literal_holds(ccode, leaf.operator, leaf.value)
    if leaf.column not in columns:
        return None
    cell = columns[leaf.column][row]
    if leaf.operator in ("empty", "non_empty"):
        empty = cell in (None, "")
        return empty if leaf.operator == "empty" else not empty
    if present_types[leaf.column] != "text":
        raise _Abstain("a literal sibling comparison is not over text")
    return _literal_holds(cell, leaf.operator, leaf.value)


def _all_state(states):
    if any(state is None for state in states):
        return None
    return all(states)


def _evaluate_table(shape, define, sheets, row_maps, metadata, filename):
    if filename not in sheets or filename not in row_maps:
        raise _Abstain("the submitted sheet or row map is missing")
    table = dataset_table(sheets, filename, None)
    if len(set(table.column_names)) != len(table.column_names):
        raise _Abstain("the submitted schema has repeated columns")
    if shape.variable not in table.column_names:
        return None
    submission_name = Path(filename).stem
    selected = _group_definition(define, submission_name, shape.variable)
    if selected is None:
        return None
    _, variable_item = selected
    items = _bind_vlm_items(define, variable_item)
    if items is None:
        return None
    if not table.num_rows:
        raise _Abstain("a zero-row table cannot prove row-level applicability")

    columns = {name: table[name].to_pylist() for name in table.column_names}
    domain = (metadata.get(filename) or {}).get("domain")
    if (any(leaf.column.startswith("--") for leaf in shape.sibling_leaves)
            and (not isinstance(domain, str) or domain == "")):
        raise _Abstain("a prefixed sibling column has no domain for expansion")
    sibling_leaves = tuple(
        _SiblingLeaf(_expand(leaf.column, domain), leaf.operator, leaf.value)
        for leaf in shape.sibling_leaves
    )
    if len({leaf.column for leaf in sibling_leaves}) != len(sibling_leaves):
        raise _Abstain("expanded sibling leaves are ambiguous")
    missing_check_columns = tuple(dict.fromkeys(
        leaf.column for leaf in sibling_leaves if leaf.column not in columns
    ))
    present_types = {}
    for name in {leaf.column for leaf in sibling_leaves if leaf.column in columns}:
        data_type = table.schema.field(table.column_names.index(name)).type
        present_types[name] = "text" if pa.types.is_string(data_type) or pa.types.is_large_string(data_type) else "other"

    lane_states = []
    applicable_by_row = [False] * table.num_rows
    for item in items:
        prepared = _prepared_ranges(item, table)
        applicable = [
            _range_holds(prepared, row, columns)
            for row in range(table.num_rows)
        ]
        for row, applies in enumerate(applicable):
            applicable_by_row[row] |= applies
        states = []
        for row, applies in enumerate(applicable):
            if not applies:
                states.append(False)
                continue
            leaves = (
                _leaf_state(_SiblingLeaf("variable_name", "equal_to", shape.variable),
                            row, columns, present_types, shape.variable, item.ccode),
                *(
                    _leaf_state(ccode_leaf, row, columns, present_types, shape.variable, item.ccode)
                    for ccode_leaf in shape.ccode_leaves
                ),
                *(
                    _leaf_state(sibling, row, columns, present_types, shape.variable, item.ccode)
                    for sibling in sibling_leaves
                ),
            )
            states.append(_all_state(leaves))
        lane_states.append(states)

    applicable_rows = tuple(row + 1 for row, applies in enumerate(applicable_by_row) if applies)
    if not applicable_rows:
        raise _Abstain("no row satisfies any applicable VLM where clause")

    failing, indeterminate = set(), set()
    for row in range(table.num_rows):
        states = [lanes[row] for lanes in lane_states]
        if True in states:
            failing.add(row + 1)
        elif None in states:
            indeterminate.add(row + 1)
    outcome = "fail" if failing else "skip" if indeterminate else "pass"
    return VlmTableExpectation(
        outcome=outcome,
        applicable_rows=applicable_rows,
        indeterminate_rows=tuple(sorted(indeterminate)),
        failing_rows=tuple(sorted(failing)),
        item_oids=tuple(item.oid for item in items),
        missing_check_columns=missing_check_columns,
    )


def _define_paths(references):
    if not isinstance(references, list):
        return ()
    return tuple(
        path for reference in references
        if isinstance(reference, dict) and reference.get("id") == "define"
        for path in reference.get("files", ())
    )


def vlm_expectations(rule, sheets, row_maps, metadata, applicable, references):
    """Independently evaluate supported VLM tables.

    `applicable` is the independently Scope-selected subset of submitted file
    names.  The result contains only tables whose evidence is complete enough
    to prove an outcome; unsupported shapes, missing references/columns, and
    zero applicability abstain by omission.  A returned ``skip`` is therefore
    evidence of row-level indeterminacy, never of zero-row or no-matching-row
    applicability.
    """
    try:
        shape = _shape(rule)
        paths = _define_paths(references)
        if len(paths) != 1:
            raise _Abstain("need exactly one Define XML reference")
        define = _parse_define(paths[0])
        expectations = {}
        for filename in applicable:
            try:
                expectation = _evaluate_table(shape, define, sheets, row_maps, metadata, filename)
            except _Abstain:
                continue
            if expectation is not None:
                expectations[filename] = expectation
        return expectations
    except (_Abstain, OSError, ValueError, KeyError, TypeError, IndexError):
        return {}


def proven_row_skips(expectations):
    """Tables whose returned skip is proved row-level indeterminacy."""
    return tuple(
        name for name, expectation in expectations.items()
        if expectation.proven_row_skip
    )

"""Build direct table-based check plans without YAML rule definitions.

:class:`~core_rs.Operator` methods build comparison, presence, regular-expression,
string, date, enumerated-column, whole-table, adjacent-row, and membership leaves.
:class:`~core_rs.BooleanLogic` combines those leaves into Boolean groups. Every factory
returns the same immutable Rust-backed :class:`~core_rs.Plan`;
:meth:`~core_rs.Plan.collect` evaluates a plan against a ``pyarrow.Table`` or
:class:`~core_rs.DomainTable` and returns one ``pass``, ``fail``, or ``skip`` tag per
logical row in order.
"""

from collections.abc import Iterable, Mapping, Sequence
from decimal import Decimal
from typing import Literal

import pyarrow as pa

from ._core_rs import (
    OperationRef,
    Plan,
    _adjacent,
    _all,
    _any,
    _comparison,
    _contains_operation_list,
    _date,
    _dictionary_check,
    _enumerated,
    _from_outcome,
    _grouped_contains,
    _grouped_contains_operation,
    _meddra_version,
    _membership,
    _membership_distinct,
    _membership_distinct_array,
    _membership_set,
    _not,
    _order,
    _ordered_by,
    _presence,
    _string,
    _table,
    _table_set,
)
from ._core_rs import _regex as _native_regex

__all__ = ["BooleanLogic", "Operator", "Plan"]


def _operation_id(value):
    if not isinstance(value, OperationRef):
        return value
    operation_id = value.id
    # Keep references out of column-name paths. Rust validates the full ID.
    if not operation_id.startswith("$"):
        raise ValueError(f"OperationRef id must start with '$', got {operation_id!r}")
    return operation_id


def _conversion_of(type_insensitive: bool | Literal["numeric"]) -> str | None:
    if type_insensitive is True:
        return "text"
    if isinstance(type_insensitive, str) and type_insensitive == "numeric":
        return "numeric"
    if type_insensitive is not False:
        raise TypeError(
            "type_insensitive must be a bool or 'numeric', got "
            f"{type(type_insensitive).__name__}"
        )
    return None


def _plan(
    operator: str,
    name: str,
    column: str | None,
    value: pa.Scalar | None,
    type_insensitive: bool | Literal["numeric"] = False,
) -> Plan:
    column = _operation_id(column)
    if column is not None and not isinstance(column, str):
        raise TypeError(f"column must be str or None, got {type(column).__name__}")
    if value is not None and not isinstance(value, pa.Scalar):
        raise TypeError(f"value must be a pyarrow.Scalar or None, got {type(value).__name__}")
    if (column is None) == (value is None):
        raise ValueError("exactly one of column= or value= is required")
    conversion = _conversion_of(type_insensitive)
    value_table = None
    if value is not None:
        value_table = pa.Table.from_arrays([pa.repeat(value, 1)], names=["value"])
    return _comparison(operator, _operation_id(name), column, value_table, conversion)


def _regex(operator: str, name: str, pattern: str, width: int | None) -> Plan:
    if isinstance(width, bool):
        raise TypeError("width must be an int, got bool")
    return _native_regex(operator, name, pattern, width)


_I64_MAX = (1 << 63) - 1


def _strings(values: Iterable[str]) -> list[str]:
    if isinstance(values, (str, bytes)) or not isinstance(values, Iterable):
        raise TypeError(
            f"values must be a sequence of str, got {type(values).__name__}"
        )
    items = list(values)
    if any(not isinstance(item, str) for item in items):
        raise TypeError("values must be a sequence of str")
    return items


_UNSET = object()


def _numeric_members(values) -> tuple[list, bool]:
    """Validates the homogeneous numeric list a ``numeric=True`` membership leaf takes —
    all `int`, all `float`, or all `Decimal`, matching the shape a numeric
    `Operations.distinct` result returns. Returns the items with a flag for the
    integer form; an empty list reports the integer form (an empty `int64` set
    applies to either column type).
    """
    if isinstance(values, (str, bytes)) or not isinstance(values, Iterable):
        raise TypeError(
            f"values must be a sequence of int or float, "
            f"got {type(values).__name__}"
        )
    items = values if isinstance(values, list) else list(values)
    for item in items:
        if isinstance(item, bool) or not isinstance(item, (int, float)):
            raise TypeError(
                f"values entries must be int or float, "
                f"got {type(item).__name__}"
            )
    if any(isinstance(item, int) for item in items) and any(
        isinstance(item, float) for item in items
    ):
        raise TypeError("values must be all int or all float")
    if all(isinstance(item, int) for item in items):
        for item in items:
            if item < -(1 << 63) or item > _I64_MAX:
                raise OverflowError(
                    f"int value is out of the i64 range: {item}"
                )
        return items, True
    return items, False


def _decimal_array(items: list[Decimal]) -> pa.Array:
    """Builds the Arrow array inferred from the original `Decimal` values, without
    rounding them through Python's decimal context.
    """
    array = pa.array(items)
    type_ = array.type
    if not pa.types.is_decimal128(type_) or not (
        0 <= type_.scale <= type_.precision <= 38
    ):
        raise OverflowError("decimal value exceeds supported Decimal128 precision or scale")
    return array


def _numeric_array_member(values, operator: str, name: str) -> Plan | None:
    """Builds a typed-array numeric membership leaf when `values` is a pyarrow Array or
    a homogeneous Decimal list; returns None for the legacy int/float list forms.
    """
    if isinstance(values, pa.Array):
        type_ = values.type
        valid = (
            pa.types.is_int64(type_)
            or pa.types.is_float32(type_)
            or pa.types.is_float64(type_)
            or pa.types.is_decimal128(type_)
        )
        if valid and pa.types.is_decimal128(type_) and not (0 <= type_.scale <= type_.precision <= 38):
            valid = False
        if not valid:
            raise TypeError(f"values array must be int64, float32, float64, or decimal128, got {type_}")
        table = pa.Table.from_arrays([values], names=["value"])
        return _membership_distinct_array(operator, name, table)
    if isinstance(values, (str, bytes)) or not isinstance(values, Iterable):
        return None
    items = values if isinstance(values, list) else list(values)
    if items and all(isinstance(item, Decimal) for item in items):
        return _membership_distinct_array(
            operator, name, pa.Table.from_arrays([_decimal_array(items)], names=["value"])
        )
    if any(isinstance(item, Decimal) for item in items):
        raise TypeError("values must be all int, all float, or all Decimal")
    return None


def _membership_operand(
    operator: str, name: str, values, set_id, *, width=None, numeric=False
) -> Plan:
    """One membership leaf: `values` — a sequence of literal strings, or a homogeneous
    numeric list or typed `pyarrow.Array` under `numeric=True` — or `set_id` — the
    ``$id`` or `OperationRef` result of a ``distinct`` operation declaration, bound
    when the owning rule evaluates — mutually exclusive. `width` is the affix width
    the ``prefix``/``suffix`` operators take.
    """
    set_id = _operation_id(set_id)
    if set_id is not None and not isinstance(set_id, str):
        raise TypeError(
            f"set_id must be str, OperationRef, or None, got {type(set_id).__name__}"
        )
    if not isinstance(numeric, bool):
        raise TypeError(f"numeric must be a bool, got {type(numeric).__name__}")
    if numeric:
        if values is _UNSET or set_id is not None:
            raise ValueError("numeric=True requires 'values' and no 'set_id'")
        items = (
            list(values)
            if not isinstance(values, (str, bytes, pa.Array, list))
            and isinstance(values, Iterable)
            else values
        )
        typed = _numeric_array_member(items, operator, name)
        if typed is not None:
            return typed
        members, integer = _numeric_members(items)
        return _membership_distinct(operator, name, members, integer)
    if values is _UNSET:
        if set_id is None:
            raise ValueError("exactly one of 'values' or 'set_id' is required")
        return _membership_set(operator, name, set_id, width=width)
    if set_id is not None:
        _strings(values)
        raise ValueError("'values' and 'set_id' are mutually exclusive")
    return _membership(operator, name, _strings(values), width=width)


def _string_operand(
    operator: str,
    name: str | OperationRef,
    column: str | OperationRef | None,
    value: str | None,
    *,
    width=None,
    regex=None,
    conversion=None,
) -> Plan:
    name = _operation_id(name)
    column = _operation_id(column)
    if not isinstance(name, str):
        raise TypeError(
            f"name must be str or OperationRef, got {type(name).__name__}"
        )
    if column is not None and not isinstance(column, str):
        raise TypeError(
            f"column must be str, OperationRef, or None, got {type(column).__name__}"
        )
    if value is not None and not isinstance(value, str):
        raise TypeError(f"value must be a str or None, got {type(value).__name__}")
    if (column is None) == (value is None):
        raise ValueError("exactly one of column= or value= is required")
    return _string(operator, name, column, value, width=width, regex=regex, conversion=conversion)


def _grouped_values(grouped_values) -> dict[str, list[str]]:
    """Validates the `{key: [members]}` dict a grouped containment leaf takes — the
    shape `Operations.grouped_distinct` returns.
    """
    if not isinstance(grouped_values, dict):
        raise TypeError(
            f"grouped_values must be a dict, got {type(grouped_values).__name__}"
        )
    groups = {}
    for key, values in grouped_values.items():
        if not isinstance(key, str):
            raise TypeError(
                f"grouped_values keys must be str, got {type(key).__name__}"
            )
        groups[key] = _strings(values)
    return groups


def _contains_operand(
    operator: str, name: str, column, value, groups, *, negated: bool
) -> Plan:
    """The shared ``contains``/``does_not_contain`` operand: ``grouped_values=``
    switches to the grouped mode — byte-exact membership in the row's group set —
    while its absence keeps the ordinary LIKE ``column=``/``value=`` operand.
    """
    if groups is not None:
        if column is not None:
            raise ValueError("column= is not valid with grouped_values=")
        if value is None:
            raise ValueError("value= is required with grouped_values=")
        if not isinstance(value, str):
            raise TypeError(f"value must be str, got {type(value).__name__}")
        return _grouped_contains(
            name,
            value,
            _grouped_values(groups),
            negated,
            operator.endswith("case_insensitive"),
        )
    return _string_operand(operator, name, column, value)


def _split_parts(operator: str, name: str, separator: str) -> Plan:
    if not isinstance(separator, str):
        raise TypeError(f"separator must be str, got {type(separator).__name__}")
    if not separator:
        raise ValueError("separator must be non-empty")
    return _string(operator, name, None, None, separator=separator)


def _affix(operator: str, name: str, value: str) -> Plan:
    if not isinstance(value, str):
        raise TypeError(f"value must be str, got {type(value).__name__}")
    return _string(operator, name, None, value)


def _length(operator: str, name: str, threshold: int) -> Plan:
    if not isinstance(threshold, int) or isinstance(threshold, bool):
        raise TypeError(
            f"threshold must be an int, got {type(threshold).__name__}"
        )
    if threshold < 0 or threshold > _I64_MAX:
        raise ValueError(
            f"threshold must be a non-negative int in the i64 range, got {threshold}"
        )
    return _string(operator, name, None, threshold)


def _length_operand(operator: str, name: str, column, value) -> Plan:
    if column is not None and not isinstance(column, str):
        raise TypeError(f"column must be str or None, got {type(column).__name__}")
    if value is not None and (not isinstance(value, int) or isinstance(value, bool)):
        raise TypeError(f"value must be an int or None, got {type(value).__name__}")
    if (column is None) == (value is None):
        raise ValueError("exactly one of column= or value= is required")
    if value is not None and (value < 0 or value > _I64_MAX):
        raise ValueError(
            f"value must be a non-negative int in the i64 range, got {value}"
        )
    return _string(operator, name, column, value)


def _date_comparison(operator, name, column, value, date_component) -> Plan:
    column = _operation_id(column)
    if column is not None and not isinstance(column, str):
        raise TypeError(f"column must be str or None, got {type(column).__name__}")
    if value is not None and not isinstance(value, str):
        raise TypeError(f"value must be a str or None, got {type(value).__name__}")
    if not isinstance(date_component, str):
        raise TypeError(
            f"date_component must be str, got {type(date_component).__name__}"
        )
    if (column is None) == (value is None):
        raise ValueError("exactly one of column= or value= is required")
    return _date(operator, name, column, value, date_component, None)


def _columns(values: Sequence[str], parameter: str) -> list[str]:
    if isinstance(values, (str, bytes)) or not isinstance(values, Sequence):
        raise TypeError(
            f"{parameter} must be a sequence of str, got {type(values).__name__}"
        )
    items = list(values)
    if any(not isinstance(item, str) for item in items):
        raise TypeError(f"{parameter} must be a sequence of str")
    return items


def _set_operand(operator: str, name: str, values, column) -> Plan:
    """One whole-table set/ordering leaf: ``values`` — a sequence of literal strings —
    or ``column`` — the right-side column name — mutually exclusive.
    """
    if column is not None and not isinstance(column, str):
        raise TypeError(f"column must be str or None, got {type(column).__name__}")
    if (values is _UNSET) == (column is None):
        raise ValueError("exactly one of values= or column= is required")
    return _table_set(
        operator, name, None if values is _UNSET else _strings(values), column
    )


def _row_threshold(threshold: int) -> int:
    if not isinstance(threshold, int) or isinstance(threshold, bool):
        raise TypeError(
            f"threshold must be an int, got {type(threshold).__name__}"
        )
    if threshold < 1 or threshold > _I64_MAX:
        raise ValueError(
            f"threshold must be a positive int in the i64 range, got {threshold}"
        )
    return threshold


def _positive_width(width: int) -> int:
    """A positive affix width in the i64 range — the string-part and affix-membership
    operators share it.
    """
    if not isinstance(width, int) or isinstance(width, bool):
        raise TypeError(f"width must be an int, got {type(width).__name__}")
    if width < 1 or width > _I64_MAX:
        raise ValueError(
            f"width must be a positive int in the i64 range, got {width}"
        )
    return width


def _rows_within(operator: str, name: str, within: str, threshold: int) -> Plan:
    if not isinstance(within, str):
        raise TypeError(f"within must be str, got {type(within).__name__}")
    return _table(
        operator, name, None, within, _row_threshold(threshold), None, None
    )


def _row_order(order):
    if not isinstance(order, str):
        raise TypeError(f"order must be str, got {type(order).__name__}")
    if order == "asc":
        return False
    if order == "dsc":
        return True
    raise ValueError(f"order must be 'asc' or 'dsc', got {order!r}")


def _target_sorted_by(operator, name, within, value, regex, strict_incremental_ordering):
    keys = [within] if isinstance(within, str) else _columns(within, "within")
    if isinstance(value, (str, bytes)) or not isinstance(value, Sequence):
        raise TypeError(
            f"value must be a sequence of mappings, got {type(value).__name__}"
        )
    ordering = []
    for index, entry in enumerate(value):
        if not isinstance(entry, Mapping):
            raise TypeError(
                f"value[{index}] must be a mapping, got {type(entry).__name__}"
            )
        unknown = set(entry) - {"name", "sort_order", "null_position"}
        if unknown:
            raise ValueError(
                f"value[{index}] has unknown sort keys "
                f"{sorted(map(repr, unknown))}"
            )
        if "name" not in entry:
            raise ValueError(f'value[{index}] requires a "name" key')
        key_name = entry["name"]
        if not isinstance(key_name, str):
            raise TypeError(
                f"value[{index}]['name'] must be str, "
                f"got {type(key_name).__name__}"
            )
        if "sort_order" not in entry:
            raise ValueError(f'value[{index}] requires a "sort_order" key')
        direction = entry["sort_order"]
        if not isinstance(direction, str):
            raise TypeError(
                f"value[{index}]['sort_order'] must be str, "
                f"got {type(direction).__name__}"
            )
        if direction not in ("asc", "desc"):
            raise ValueError(
                f"value[{index}]['sort_order'] must be 'asc' or 'desc', "
                f"got {direction!r}"
            )
        null_position = entry.get("null_position", "last")
        if not isinstance(null_position, str):
            raise TypeError(
                f"value[{index}]['null_position'] must be str, "
                f"got {type(null_position).__name__}"
            )
        if null_position not in ("first", "last"):
            raise ValueError(
                f"value[{index}]['null_position'] must be 'first' or "
                f"'last', got {null_position!r}"
            )
        ordering.append(
            (key_name, direction == "desc", null_position == "first")
        )
    if regex is not None and not isinstance(regex, str):
        raise TypeError(f"regex must be str or None, got {type(regex).__name__}")
    if not isinstance(strict_incremental_ordering, bool):
        raise TypeError(
            "strict_incremental_ordering must be bool, got "
            f"{type(strict_incremental_ordering).__name__}"
        )
    return _order(
        operator,
        name,
        keys,
        ordering,
        regex,
        strict_incremental_ordering,
    )



class Operator:
    """Leaf factories: column comparisons, presence checks, regular expressions, and
    fixed-list membership.

    Each method returns a :class:`~core_rs.Plan`.

    Comparison methods take the column ``name`` plus exactly one of
    ``column=``/``value=``. Presence methods take only ``name``:
    ``exists``/``not_exists`` decide from the table schema alone — an all-null column
    still counts as present — while ``empty``/ ``non_empty`` scan cell values and tag
    every row ``"skip"`` when the column is absent. Regex methods take ``name`` and a
    Python ``re`` ``pattern``, the prefix/suffix forms also a positive integer ``width``
    in Unicode characters; a Boolean ``width`` raises ``TypeError``. The pattern
    compiles at construction and a malformed or unsupported one raises ``ValueError``.
    Membership methods take ``name`` and a sequence of literal strings, an empty list
    allowed: ``is_contained_by`` then passes every row and ``is_not_contained_by`` fails
    every cell. String methods cover the case-insensitive comparisons
    (``column=``/``value=``), the ``starts_with``/ ``ends_with`` affixes, and the
    ``*_than``/``has_not_equal_length`` length checks with thresholds in Unicode
    characters. The ``date_*`` comparisons take ``column=``/``value=`` plus a
    ``date_component`` granularity (``"auto"`` by default), and the
    ``invalid_date``/``is_*_date``/``invalid_date_interval``/ ``invalid_duration``
    format checks take only ``name`` — ``invalid_duration`` also a strict ``negative``
    bool. The enumerated-column methods take the series base ``name``
    (``not_in_enumerated_columns`` also a literal ``value``) and resolve the numbered
    columns from the table's schema. The whole-table methods compare cells across every
    row of the input — uniqueness state spans chunks — and the adjacent-row methods
    compare each row with its successor inside a sorted group; both families evaluate
    per row like any other leaf.
    """

    @staticmethod
    def exists(name: str) -> Plan:
        """Fails every row when ``name`` is declared in the table schema.

        Schema-level: an all-null column still counts.

        Args:
            name: Column name checked for presence in the table schema.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _presence("exists", name)

    @staticmethod
    def not_exists(name: str) -> Plan:
        """Fails every row when ``name`` is absent from the table schema.

        Complement of :meth:`~core_rs.Operator.exists`.

        Args:
            name: Column name checked for absence from the table schema.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _presence("not_exists", name)

    @staticmethod
    def empty(name: str | OperationRef) -> Plan:
        """Fails a row when ``name``'s cell is empty: null or ``""``.

        Numeric zero (including decimal zero) and ``False`` are populated. An absent
        column tags every row ``"skip"``; an unsupported declared type fails
        :meth:`~core_rs.Plan.collect` with ``ValueError``.

        Args:
            name: Column name or operation reference whose cells are tested for empty
                values.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _presence("empty", _operation_id(name))

    @staticmethod
    def non_empty(name: str | OperationRef) -> Plan:
        """Fails a row when ``name``'s cell is non-empty — complement of
        :meth:`~core_rs.Operator.empty`, including ``"skip"`` for an absent column.

        Args:
            name: Column name or operation reference whose cells are tested for
                non-empty values.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _presence("non_empty", _operation_id(name))

    @staticmethod
    def from_outcome(name: str) -> Plan:
        """Reads user-computed row verdicts from the named column.

        String columns accept exact lowercase ``"pass"``, ``"fail"``, and ``"skip"``. An
        Arrow ``int64`` column maps ``0`` to pass, ``1`` to fail, and ``None`` to skip.
        Invalid values, including null text cells, raise ``ValueError`` identifying the
        row during :meth:`~core_rs.Plan.collect`. The column must exist and have a
        supported type.

        Args:
            name: Name of the column carrying user-computed row outcomes.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_outcome(name)

    @staticmethod
    def matches_regex(name: str, pattern: str) -> Plan:
        """Fails a row when ``name``'s cell contains a match for ``pattern`` — Python
        ``re.search`` position and ``re`` syntax.

        The pattern compiles at construction; a malformed or unsupported one raises
        ``ValueError``. Null cells pass; the column must be string, ``int64``,
        ``float32``, ``float64``, or supported ``decimal128``. Numeric cells format as
        exact/canonical decimal text before matching.

        Args:
            name: Column whose cells are searched for ``pattern``.
            pattern: Python ``re`` pattern applied with search semantics.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``pattern`` is invalid.
        """
        return _regex("matches_regex", name, pattern, None)

    @staticmethod
    def not_matches_regex(name: str, pattern: str) -> Plan:
        """Fails a row when ``name``'s cell contains no match for ``pattern`` —
        complement of :meth:`~core_rs.Operator.matches_regex`.

        Null cells still pass.

        Args:
            name: Column whose cells are searched for ``pattern``.
            pattern: Python ``re`` pattern applied with search semantics.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``pattern`` is invalid.
        """
        return _regex("not_matches_regex", name, pattern, None)

    @staticmethod
    def prefix_matches_regex(name: str, pattern: str, width: int) -> Plan:
        """Fails a row when the first ``width`` Unicode characters of ``name``'s cell
        match ``pattern`` at their start.

        ``width`` must be a positive int; a shorter cell passes without attempting a
        match, as do null cells.

        Args:
            name: Column whose cell prefixes are matched against ``pattern``.
            pattern: Python ``re`` pattern applied with search semantics.
            width: Positive affix width in Unicode characters.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``pattern`` is invalid or ``width`` is not a positive int in
                the i64 range.
        """
        return _regex("prefix_matches_regex", name, pattern, width)

    @staticmethod
    def not_prefix_matches_regex(name: str, pattern: str, width: int) -> Plan:
        """Complement of :meth:`~core_rs.Operator.prefix_matches_regex` — a row fails
        when the ``width``-character prefix does not match.

        Cells shorter than ``width`` and null cells still pass.

        Args:
            name: Column whose cell prefixes are matched against ``pattern``.
            pattern: Python ``re`` pattern applied with search semantics.
            width: Positive affix width in Unicode characters.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``pattern`` is invalid or ``width`` is not a positive int in
                the i64 range.
        """
        return _regex("not_prefix_matches_regex", name, pattern, width)

    @staticmethod
    def suffix_matches_regex(name: str, pattern: str, width: int) -> Plan:
        """Fails a row when the last ``width`` Unicode characters of ``name``'s cell
        match ``pattern`` at their start.

        ``width`` must be a positive int; a shorter cell passes without attempting a
        match, as do null cells.

        Args:
            name: Column whose cell suffixes are matched against ``pattern``.
            pattern: Python ``re`` pattern applied with search semantics.
            width: Positive affix width in Unicode characters.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``pattern`` is invalid or ``width`` is not a positive int in
                the i64 range.
        """
        return _regex("suffix_matches_regex", name, pattern, width)

    @staticmethod
    def not_suffix_matches_regex(name: str, pattern: str, width: int) -> Plan:
        """Complement of :meth:`~core_rs.Operator.suffix_matches_regex` — a row fails
        when the ``width``-character suffix does not match.

        Cells shorter than ``width`` and null cells still pass.

        Args:
            name: Column whose cell suffixes are matched against ``pattern``.
            pattern: Python ``re`` pattern applied with search semantics.
            width: Positive affix width in Unicode characters.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``pattern`` is invalid or ``width`` is not a positive int in
                the i64 range.
        """
        return _regex("not_suffix_matches_regex", name, pattern, width)

    @staticmethod
    def matches_regex_case_insensitive(name: str, pattern: str) -> Plan:
        """Fails a row when ``name``'s cell matches ``pattern`` at its start
        case-insensitively — :meth:`~core_rs.Operator.matches_regex` with the
        engine's Unicode-aware case-insensitive matching.

        Args:
            name: Column whose cells are matched against ``pattern`` case-insensitively.
            pattern: Python ``re`` pattern applied with search semantics.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``pattern`` is invalid.
        """
        return _regex("matches_regex_case_insensitive", name, pattern, None)

    @staticmethod
    def not_prefix_matches_regex_case_insensitive(
        name: str, pattern: str, width: int
    ) -> Plan:
        """:meth:`~core_rs.Operator.not_prefix_matches_regex` matched case-insensitively
        (Unicode-aware).

        Cells shorter than ``width`` and null cells still pass.

        Args:
            name: Column whose cell prefixes are matched case-insensitively.
            pattern: Python ``re`` pattern applied with search semantics.
            width: Positive affix width in Unicode characters.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``pattern`` is invalid or ``width`` is not a positive int in
                the i64 range.
        """
        return _regex(
            "not_prefix_matches_regex_case_insensitive", name, pattern, width
        )

    @staticmethod
    def not_matches_regex_case_insensitive(name: str, pattern: str) -> Plan:
        """Complement of :meth:`~core_rs.Operator.matches_regex_case_insensitive` —
        a row fails when ``name``'s cell contains no case-insensitive match.

        Null cells still pass.

        Args:
            name: Column whose cells are matched against ``pattern`` case-insensitively.
            pattern: Python ``re`` pattern applied with search semantics.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``pattern`` is invalid.
        """
        return _regex("not_matches_regex_case_insensitive", name, pattern, None)

    @staticmethod
    def prefix_matches_regex_case_insensitive(
        name: str, pattern: str, width: int
    ) -> Plan:
        """:meth:`~core_rs.Operator.prefix_matches_regex` matched case-insensitively
        (Unicode-aware).

        Cells shorter than ``width`` and null cells still pass.

        Args:
            name: Column whose cell prefixes are matched case-insensitively.
            pattern: Python ``re`` pattern applied with search semantics.
            width: Positive affix width in Unicode characters.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``pattern`` is invalid or ``width`` is not a positive int in
                the i64 range.
        """
        return _regex("prefix_matches_regex_case_insensitive", name, pattern, width)

    @staticmethod
    def suffix_matches_regex_case_insensitive(
        name: str, pattern: str, width: int
    ) -> Plan:
        """:meth:`~core_rs.Operator.suffix_matches_regex` matched case-insensitively
        (Unicode-aware).

        Cells shorter than ``width`` and null cells still pass.

        Args:
            name: Column whose cell suffixes are matched case-insensitively.
            pattern: Python ``re`` pattern applied with search semantics.
            width: Positive affix width in Unicode characters.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``pattern`` is invalid or ``width`` is not a positive int in
                the i64 range.
        """
        return _regex("suffix_matches_regex_case_insensitive", name, pattern, width)

    @staticmethod
    def not_suffix_matches_regex_case_insensitive(
        name: str, pattern: str, width: int
    ) -> Plan:
        """Complement of :meth:`~core_rs.Operator.suffix_matches_regex_case_insensitive`
        — a row fails when the ``width``-character suffix does not match
        case-insensitively.

        Cells shorter than ``width`` and null cells still pass.

        Args:
            name: Column whose cell suffixes are matched case-insensitively.
            pattern: Python ``re`` pattern applied with search semantics.
            width: Positive affix width in Unicode characters.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``pattern`` is invalid or ``width`` is not a positive int in
                the i64 range.
        """
        return _regex(
            "not_suffix_matches_regex_case_insensitive", name, pattern, width
        )

    @staticmethod
    def is_contained_by(
        name: str,
        values: "Iterable[str]" = _UNSET,
        *,
        set_id: str | OperationRef | None = None,
        numeric: bool = False,
    ) -> Plan:
        """Fails a row when ``name``'s cell is contained in ``values``, a sequence of
        literal strings compared case-sensitively with no trimming, or in the
        ``distinct`` operation result ``set_id`` — the ``$id`` of a declared
        operation, usable only inside a :class:`~core_rs.Rule`.

        Null and empty-string cells always pass; an empty list passes every row.
        ``numeric=True`` instead takes a homogeneous ``int`` or ``float`` list — the
        shape a numeric :meth:`~core_rs.Operations.distinct` result returns — and tests
        an ``int64``/``double`` column cell exactly across the two types, an integer
        with no exact ``double`` representation never matching the equal-looking member.

        Args:
            name: Column or operation reference whose cells are tested for membership.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.
            numeric: ``True`` compares membership numerically against a homogeneous
                numeric sequence or typed Arrow array.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If both or neither of ``values`` and ``set_id`` is given.
        """
        return _membership_operand(
            "is_contained_by", name, values, set_id, numeric=numeric
        )

    @staticmethod
    def is_not_contained_by(
        name: str,
        values: "Iterable[str]" = _UNSET,
        *,
        set_id: str | OperationRef | None = None,
        numeric: bool = False,
    ) -> Plan:
        """Fails a row when ``name``'s cell is not contained in ``values`` or the
        referenced set — complement of :meth:`~core_rs.Operator.is_contained_by`,
        including its ``numeric=True`` form.

        Null and empty-string cells are not members and therefore fail, even when the
        list contains an empty string; numeric NaN behaves like null. An empty list
        fails every cell.

        Args:
            name: Column or operation reference whose cells are tested for membership.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.
            numeric: ``True`` compares membership numerically against a homogeneous
                numeric sequence or typed Arrow array.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If both or neither of ``values`` and ``set_id`` is given.
        """
        return _membership_operand(
            "is_not_contained_by", name, values, set_id, numeric=numeric
        )

    @staticmethod
    def is_contained_by_case_insensitive(
        name: str,
        values: "Iterable[str]" = _UNSET,
        *,
        set_id: str | OperationRef | None = None
    ) -> Plan:
        """:meth:`~core_rs.Operator.is_contained_by` under ASCII case folding, on both
        the cells and the list or referenced set.

        Args:
            name: Column whose cells are tested for membership under ASCII case folding.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If both or neither of ``values`` and ``set_id`` is given.
        """
        return _membership_operand(
            "is_contained_by_case_insensitive", name, values, set_id
        )

    @staticmethod
    def is_not_contained_by_case_insensitive(
        name: str,
        values: "Iterable[str]" = _UNSET,
        *,
        set_id: str | OperationRef | None = None,
    ) -> Plan:
        """Complement of :meth:`~core_rs.Operator.is_contained_by_case_insensitive` — a
        row fails when the cell is not a member of the list or referenced set under
        ASCII case folding.

        Null and empty-string cells are not members and therefore fail, even when the
        list contains an empty string.

        Args:
            name: Column whose cells are tested for membership under ASCII case folding.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If both or neither of ``values`` and ``set_id`` is given.
        """
        return _membership_operand(
            "is_not_contained_by_case_insensitive", name, values, set_id
        )

    @staticmethod
    def prefix_is_not_contained_by(
        name: str,
        width: int,
        values: "Iterable[str]" = _UNSET,
        *,
        set_id: str | OperationRef | None = None,
    ) -> Plan:
        """Fails a row when the first ``width`` characters of ``name``'s cell are not in
        ``values`` or the referenced ``distinct`` set, compared case-sensitively with
        no trimming.

        ``width`` counts characters (Unicode scalar values) and must be a positive int;
        a cell shorter than ``width`` compares whole. Null and empty-string cells fail,
        matching the negative-only upstream operator; an empty list fails every row.

        Args:
            name: Column whose cell prefixes are tested for membership.
            width: Positive affix width in Unicode characters.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``width`` is not a positive int in the i64 range.
            ValueError: If both or neither of ``values`` and ``set_id`` is given.
        """
        return _membership_operand(
            "prefix_is_not_contained_by",
            name,
            values,
            set_id,
            width=_positive_width(width),
        )

    @staticmethod
    def prefix_is_contained_by(
        name: str,
        width: int,
        values: "Iterable[str]" = _UNSET,
        *,
        set_id: str | OperationRef | None = None,
    ) -> Plan:
        """Fails a row when the first ``width`` characters of ``name``'s cell are in
        ``values`` or the referenced ``distinct`` set — complement of
        :meth:`~core_rs.Operator.prefix_is_not_contained_by`.

        ``width`` counts characters (Unicode scalar values) and must be a positive int;
        a cell shorter than ``width`` compares whole. Null and empty-string cells pass;
        an empty list passes every row.

        Args:
            name: Column whose cell prefixes are tested for membership.
            width: Positive affix width in Unicode characters.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``width`` is not a positive int in the i64 range.
            ValueError: If both or neither of ``values`` and ``set_id`` is given.
        """
        return _membership_operand(
            "prefix_is_contained_by",
            name,
            values,
            set_id,
            width=_positive_width(width),
        )

    @staticmethod
    def prefix_is_not_contained_by_case_insensitive(
        name: str,
        width: int,
        values: "Iterable[str]" = _UNSET,
        *,
        set_id: str | OperationRef | None = None,
    ) -> Plan:
        """:meth:`~core_rs.Operator.prefix_is_not_contained_by` under Unicode case
        folding: the cell is lowercased before the prefix is cut and matched against
        a folded copy of the list or referenced set, so U+0130 lowercases to two
        scalars before ``width`` applies.

        Args:
            name: Column whose cell prefixes are tested for membership under Unicode
                case folding.
            width: Positive affix width in Unicode characters.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``width`` is not a positive int in the i64 range.
            ValueError: If both or neither of ``values`` and ``set_id`` is given.
        """
        return _membership_operand(
            "prefix_is_not_contained_by_case_insensitive",
            name,
            values,
            set_id,
            width=_positive_width(width),
        )

    @staticmethod
    def prefix_is_contained_by_case_insensitive(
        name: str,
        width: int,
        values: "Iterable[str]" = _UNSET,
        *,
        set_id: str | OperationRef | None = None,
    ) -> Plan:
        """:meth:`~core_rs.Operator.prefix_is_contained_by` under Unicode case
        folding: the cell is lowercased before the prefix is cut and matched against
        a folded copy of the list or referenced set, so U+0130 lowercases to two
        scalars before ``width`` applies.

        Args:
            name: Column whose cell prefixes are tested for membership under Unicode
                case folding.
            width: Positive affix width in Unicode characters.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``width`` is not a positive int in the i64 range.
            ValueError: If both or neither of ``values`` and ``set_id`` is given.
        """
        return _membership_operand(
            "prefix_is_contained_by_case_insensitive",
            name,
            values,
            set_id,
            width=_positive_width(width),
        )

    @staticmethod
    def suffix_is_not_contained_by(
        name: str,
        width: int,
        values: "Iterable[str]" = _UNSET,
        *,
        set_id: str | OperationRef | None = None,
    ) -> Plan:
        """:meth:`~core_rs.Operator.prefix_is_not_contained_by` on the last ``width``
        characters of the cell instead of the first.

        Args:
            name: Column whose cell suffixes are tested for membership.
            width: Positive affix width in Unicode characters.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``width`` is not a positive int in the i64 range.
            ValueError: If both or neither of ``values`` and ``set_id`` is given.
        """
        return _membership_operand(
            "suffix_is_not_contained_by",
            name,
            values,
            set_id,
            width=_positive_width(width),
        )

    @staticmethod
    def suffix_is_contained_by(
        name: str,
        width: int,
        values: "Iterable[str]" = _UNSET,
        *,
        set_id: str | OperationRef | None = None,
    ) -> Plan:
        """:meth:`~core_rs.Operator.prefix_is_contained_by` on the last ``width``
        characters of the cell instead of the first.

        Args:
            name: Column whose cell suffixes are tested for membership.
            width: Positive affix width in Unicode characters.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``width`` is not a positive int in the i64 range.
            ValueError: If both or neither of ``values`` and ``set_id`` is given.
        """
        return _membership_operand(
            "suffix_is_contained_by",
            name,
            values,
            set_id,
            width=_positive_width(width),
        )

    @staticmethod
    def suffix_is_not_contained_by_case_insensitive(
        name: str,
        width: int,
        values: "Iterable[str]" = _UNSET,
        *,
        set_id: str | OperationRef | None = None,
    ) -> Plan:
        """:meth:`~core_rs.Operator.suffix_is_not_contained_by` under Unicode case
        folding — see
        :meth:`~core_rs.Operator.prefix_is_not_contained_by_case_insensitive`.

        Args:
            name: Column whose cell suffixes are tested for membership under Unicode
                case folding.
            width: Positive affix width in Unicode characters.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``width`` is not a positive int in the i64 range.
            ValueError: If both or neither of ``values`` and ``set_id`` is given.
        """
        return _membership_operand(
            "suffix_is_not_contained_by_case_insensitive",
            name,
            values,
            set_id,
            width=_positive_width(width),
        )

    @staticmethod
    def suffix_is_contained_by_case_insensitive(
        name: str,
        width: int,
        values: "Iterable[str]" = _UNSET,
        *,
        set_id: str | OperationRef | None = None,
    ) -> Plan:
        """:meth:`~core_rs.Operator.suffix_is_contained_by` under Unicode case
        folding — see
        :meth:`~core_rs.Operator.prefix_is_contained_by_case_insensitive`.

        Args:
            name: Column whose cell suffixes are tested for membership under Unicode
                case folding.
            width: Positive affix width in Unicode characters.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``width`` is not a positive int in the i64 range.
            ValueError: If both or neither of ``values`` and ``set_id`` is given.
        """
        return _membership_operand(
            "suffix_is_contained_by_case_insensitive",
            name,
            values,
            set_id,
            width=_positive_width(width),
        )

    @staticmethod
    def equal_to_case_insensitive(
        name: str | OperationRef,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
    ) -> Plan:
        """Fails a row when ``name``'s non-empty cell equals the operand
        case-insensitively — verbatim otherwise, no trimming; ASCII pairs compare per
        byte and non-ASCII pairs compare under Unicode lowercase folding.
        ``name`` and ``column=`` each accept a column name or a scalar, grouped, or
        row-aligned text operation reference (``$id`` or
        :class:`~core_rs.operations.OperationRef`).

        Exactly one of ``column=`` (another column) or ``value=`` (a literal ``str``) is
        required. Rows where either side is null or empty pass.

        Args:
            name: Column whose non-empty cells are compared case-insensitively.
            column: Right-side operand compared cell-by-cell — a column name or a
                scalar, grouped, or row-aligned text operation reference (``$id`` or
                :class:`~core_rs.operations.OperationRef`); mutually exclusive with
                ``value``.
            value: Literal string operand; mutually exclusive with ``column``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _string_operand("equal_to_case_insensitive", name, column, value)

    @staticmethod
    def not_equal_to_case_insensitive(
        name: str | OperationRef,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
    ) -> Plan:
        """Fails a row when ``name``'s non-empty cell does not equal the operand
        case-insensitively — the same comparison as
        :meth:`~core_rs.Operator.equal_to_case_insensitive` negated: a row absent on
        both sides still passes, and a row absent on exactly one side fails.
        ``name`` and ``column=`` each accept a column name or a scalar, grouped, or
        row-aligned text operation reference (``$id`` or
        :class:`~core_rs.operations.OperationRef`).

        Args:
            name: Column whose non-empty cells are compared case-insensitively.
            column: Right-side operand compared cell-by-cell — a column name or a
                scalar, grouped, or row-aligned text operation reference (``$id`` or
                :class:`~core_rs.operations.OperationRef`); mutually exclusive with
                ``value``.
            value: Literal string operand; mutually exclusive with ``column``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _string_operand(
            "not_equal_to_case_insensitive", name, column, value
        )

    @staticmethod
    def prefix_not_equal_to(
        name: str | OperationRef,
        width: int,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
    ) -> Plan:
        """Fails a row when the first ``width`` characters of ``name``'s non-empty cell
        equal the operand case-insensitively — the same comparison as
        :meth:`~core_rs.Operator.equal_to_case_insensitive` applied to the prefix and
        negated, so a row fails when the prefix case-folds to the operand.
        ``name`` and ``column=`` each accept a column name or a scalar, grouped, or
        row-aligned text operation reference (``$id`` or
        :class:`~core_rs.operations.OperationRef`).

        A cell shorter than ``width`` characters compares whole. Exactly one of
        ``column=`` (another column) or ``value=`` (a literal ``str``) is required;
        ``width`` must be a positive int. Rows where either side is null or empty pass.

        Args:
            name: Column whose cell prefixes are compared case-insensitively.
            width: Positive affix width in Unicode characters.
            column: Right-side operand compared cell-by-cell — a column name or a
                scalar, grouped, or row-aligned text operation reference (``$id`` or
                :class:`~core_rs.operations.OperationRef`); mutually exclusive with
                ``value``.
            value: Literal string operand; mutually exclusive with ``column``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``width`` is not a positive int in the i64 range.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _string_operand(
            "prefix_not_equal_to",
            name,
            column,
            value,
            width=_positive_width(width),
        )

    @staticmethod
    def prefix_equal_to(
        name: str | OperationRef,
        width: int,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
    ) -> Plan:
        """Fails a row when the first ``width`` characters of ``name``'s non-empty cell
        equal the operand case-insensitively — the complement of
        :meth:`~core_rs.Operator.prefix_not_equal_to`, sharing its comparison, operand
        shape, and pass outcomes.
        ``name`` and ``column=`` each accept a column name or a scalar, grouped, or
        row-aligned text operation reference (``$id`` or
        :class:`~core_rs.operations.OperationRef`).

        A cell shorter than ``width`` characters compares whole. Exactly one of
        ``column=`` (another column) or ``value=`` (a literal ``str``) is required;
        ``width`` must be a positive int. Rows where either side is null or empty pass.

        Args:
            name: Column whose cell prefixes are compared case-insensitively.
            width: Positive affix width in Unicode characters.
            column: Right-side operand compared cell-by-cell — a column name or a
                scalar, grouped, or row-aligned text operation reference (``$id`` or
                :class:`~core_rs.operations.OperationRef`); mutually exclusive with
                ``value``.
            value: Literal string operand; mutually exclusive with ``column``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``width`` is not a positive int in the i64 range.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _string_operand(
            "prefix_equal_to",
            name,
            column,
            value,
            width=_positive_width(width),
        )

    @staticmethod
    def suffix_equal_to(
        name: str | OperationRef,
        width: int,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
    ) -> Plan:
        """Fails a row when the last ``width`` characters of ``name``'s non-empty cell
        equal the operand case-insensitively.
        ``name`` and ``column=`` each accept a column name or a scalar, grouped, or
        row-aligned text operation reference (``$id`` or
        :class:`~core_rs.operations.OperationRef`).

        A cell shorter than ``width`` characters compares whole. Exactly one of
        ``column=`` (another column) or ``value=`` (a literal ``str``) is required;
        ``width`` must be a positive int. Rows with a null or empty left cell, a null
        operand, or a mismatched suffix pass.

        Args:
            name: Column whose cell suffixes are compared case-insensitively.
            width: Positive affix width in Unicode characters.
            column: Right-side operand compared cell-by-cell — a column name or a
                scalar, grouped, or row-aligned text operation reference (``$id`` or
                :class:`~core_rs.operations.OperationRef`); mutually exclusive with
                ``value``.
            value: Literal string operand; mutually exclusive with ``column``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``width`` is not a positive int in the i64 range.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _string_operand(
            "suffix_equal_to",
            name,
            column,
            value,
            width=_positive_width(width),
        )

    @staticmethod
    def suffix_not_equal_to(
        name: str | OperationRef,
        width: int,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
    ) -> Plan:
        """Fails a row when the last ``width`` characters of ``name``'s non-empty cell
        do not equal the operand case-insensitively — the complement of
        :meth:`~core_rs.Operator.suffix_equal_to` with the polarity of
        :meth:`~core_rs.Operator.prefix_not_equal_to`: a null or empty left cell or a
        null operand fails.
        ``name`` and ``column=`` each accept a column name or a scalar, grouped, or
        row-aligned text operation reference (``$id`` or
        :class:`~core_rs.operations.OperationRef`).

        A cell shorter than ``width`` characters compares whole. Exactly one of
        ``column=`` (another column) or ``value=`` (a literal ``str``) is required;
        ``width`` must be a positive int.

        Args:
            name: Column whose cell suffixes are compared case-insensitively.
            width: Positive affix width in Unicode characters.
            column: Right-side operand compared cell-by-cell — a column name or a
                scalar, grouped, or row-aligned text operation reference (``$id`` or
                :class:`~core_rs.operations.OperationRef`); mutually exclusive with
                ``value``.
            value: Literal string operand; mutually exclusive with ``column``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``width`` is not a positive int in the i64 range.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _string_operand(
            "suffix_not_equal_to",
            name,
            column,
            value,
            width=_positive_width(width),
        )

    @staticmethod
    def does_not_equal_string_part(
        name: str | OperationRef,
        regex: str,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
        metadata_id: str | OperationRef | None = None,
        type_insensitive: bool | Literal["numeric"] = False,
    ) -> Plan:
        """Fails a row when ``name``'s non-empty cell equals the part of the operand
        extracted by ``regex`` — the first capture group when the pattern has groups,
        otherwise the whole first match, found anywhere in the operand (unanchored
        search).
        ``name`` and ``column=`` each accept a column name or a scalar, grouped, or
        row-aligned text operation reference (``$id`` or
        :class:`~core_rs.operations.OperationRef`).

        The comparison is verbatim — case-sensitive, no trimming — and a pattern whose
        first match has no participating group extracts nothing, so the row passes.
        Exactly one of ``column=`` (another column), ``value=`` (a literal ``str``), or
        ``metadata_id=`` (the ``$id`` or :class:`~core_rs.operations.OperationRef` of an
        ``extract_metadata`` ``dataset_name`` operation on a ``Record Data`` rule — the
        target's name is extracted per row) is required; ``regex`` must be a ``str`` the
        regular-expression engine accepts (``ValueError`` when malformed or
        unsupported). Rows where either side is null or empty pass.

        Args:
            name: Column whose non-empty cells are compared against the extracted
                operand part.
            regex: Python ``re`` pattern extracting the compared part — the first
                capture group when present, otherwise the whole first match.
            column: Right-side operand compared cell-by-cell — a column name or a
                scalar, grouped, or row-aligned text operation reference (``$id`` or
                :class:`~core_rs.operations.OperationRef`); mutually exclusive with
                ``value``.
            value: Literal string operand the extracted part is compared against;
                mutually exclusive with ``column`` and ``metadata_id``.
            metadata_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of
                the metadata result supplying the operand.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        if not isinstance(regex, str):
            raise TypeError(f"regex must be a str, got {type(regex).__name__}")
        name = _operation_id(name)
        metadata_id = _operation_id(metadata_id)
        if metadata_id is not None:
            if not isinstance(metadata_id, str):
                raise TypeError(
                    "metadata_id must be str, OperationRef, or None, "
                    f"got {type(metadata_id).__name__}"
                )
            if column is not None or value is not None:
                raise ValueError(
                    "'metadata_id' is mutually exclusive with 'column' and 'value'"
                )
            return _string(
                "does_not_equal_string_part",
                name,
                None,
                None,
                regex=regex,
                metadata_id=metadata_id,
                conversion=_conversion_of(type_insensitive),
            )
        return _string_operand(
            "does_not_equal_string_part", name, column, value, regex=regex, conversion=_conversion_of(type_insensitive)
        )

    @staticmethod
    def equals_string_part(
        name: str | OperationRef,
        regex: str,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
        metadata_id: str | OperationRef | None = None,
        type_insensitive: bool | Literal["numeric"] = False,
    ) -> Plan:
        """Fails a row when ``name``'s non-empty cell equals the part of the operand
        extracted by ``regex`` — the complement of
        :meth:`~core_rs.Operator.does_not_equal_string_part`, sharing its extraction,
        operand shape, and pass outcomes.
        ``name`` and ``column=`` each accept a column name or a scalar, grouped, or
        row-aligned text operation reference (``$id`` or
        :class:`~core_rs.operations.OperationRef`).

        The comparison is verbatim — case-sensitive, no trimming — and a pattern whose
        first match has no participating group extracts nothing, so the row passes.
        Exactly one of ``column=``, ``value=``, or ``metadata_id=`` is required. Rows
        where either side is null or empty pass.

        Args:
            name: Column whose non-empty cells are compared against the extracted
                operand part.
            regex: Python ``re`` pattern extracting the compared part — the first
                capture group when present, otherwise the whole first match.
            column: Right-side operand compared cell-by-cell; mutually exclusive with
                ``value`` and ``metadata_id``.
            value: Literal string operand the extracted part is compared against;
                mutually exclusive with ``column`` and ``metadata_id``.
            metadata_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of
                the metadata result supplying the operand.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        if not isinstance(regex, str):
            raise TypeError(f"regex must be a str, got {type(regex).__name__}")
        name = _operation_id(name)
        metadata_id = _operation_id(metadata_id)
        if metadata_id is not None:
            if not isinstance(metadata_id, str):
                raise TypeError(
                    "metadata_id must be str, OperationRef, or None, "
                    f"got {type(metadata_id).__name__}"
                )
            if column is not None or value is not None:
                raise ValueError(
                    "'metadata_id' is mutually exclusive with 'column' and 'value'"
                )
            return _string(
                "equals_string_part",
                name,
                None,
                None,
                regex=regex,
                metadata_id=metadata_id,
                conversion=_conversion_of(type_insensitive),
            )
        return _string_operand(
            "equals_string_part", name, column, value, regex=regex, conversion=_conversion_of(type_insensitive)
        )

    @staticmethod
    def starts_with(name: str, value: str) -> Plan:
        """Fails a row when ``name``'s cell starts with ``value``, compared verbatim —
        an empty affix matching every non-null cell.

        Null cells pass.

        Args:
            name: Column whose cells are tested for the prefix.
            value: Prefix string compared verbatim.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _affix("starts_with", name, value)

    @staticmethod
    def ends_with(name: str, value: str) -> Plan:
        """Fails a row when ``name``'s cell ends with ``value`` — the same verbatim
        comparison and null handling as :meth:`~core_rs.Operator.starts_with`.

        Args:
            name: Column whose cells are tested for the suffix.
            value: Suffix string compared verbatim.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _affix("ends_with", name, value)

    @staticmethod
    def contains(
        name: str | OperationRef,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
        grouped_values: "dict[str, list[str]] | None" = None,
    ) -> Plan:
        r"""Fails a row when ``name``'s cell contains the needle — the operand is a LIKE
        pattern: ``%`` matches any run of characters, ``_`` exactly one Unicode
        character, and ``\`` escapes a wildcard.
        ``name`` and ``column=`` each accept a column name or a scalar, grouped, or
        row-aligned text operation reference (``$id`` or
        :class:`~core_rs.operations.OperationRef`).

        Exactly one of ``column=`` (another column) or ``value=`` (a literal ``str``) is
        required. Both sides must be non-null and non-empty to compare, so a null or
        empty cell or needle passes.

        With ``grouped_values=`` — the dict an
        :meth:`~core_rs.Operations.grouped_distinct` result produces — the check
        switches to grouped mode: ``name`` is the group-key column, ``value=`` the
        required literal member, and membership compares byte-exact (no LIKE
        interpretation; ``%``/``_`` are ordinary members). A null key reads the empty
        group and passes.

        Args:
            name: Column whose cells are tested for the needle.
            column: Right-side operand compared cell-by-cell — a column name or a
                scalar, grouped, or row-aligned text operation reference (``$id`` or
                :class:`~core_rs.operations.OperationRef`); mutually exclusive with
                ``value``.
            value: LIKE-pattern needle — or, with ``grouped_values``, the literal member
                looked up.
            grouped_values: Mapping of group keys to member lists, as a grouped
                ``distinct`` result produces; switches the leaf to group-membership
                mode.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _contains_operand(
            "contains", name, column, value, grouped_values, negated=False
        )

    @staticmethod
    def does_not_contain(
        name: str | OperationRef,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
        grouped_values: "dict[str, list[str]] | None" = None,
    ) -> Plan:
        """Fails a row when ``name``'s cell does not contain the needle — the same LIKE
        operand and shape as :meth:`~core_rs.Operator.contains`, but an unmatched
        comparison fails, including a null or empty cell or needle.
        ``name`` and ``column=`` each accept a column name or a scalar, grouped, or
        row-aligned text operation reference (``$id`` or
        :class:`~core_rs.operations.OperationRef`).

        With ``grouped_values=`` the check switches to the grouped form of
        :meth:`~core_rs.Operator.contains`: a row fails when ``value=`` is absent from
        the group its key cell selects, a null key failing like an empty group.

        Args:
            name: Column whose cells are tested for the needle.
            column: Right-side operand compared cell-by-cell — a column name or a
                scalar, grouped, or row-aligned text operation reference (``$id`` or
                :class:`~core_rs.operations.OperationRef`); mutually exclusive with
                ``value``.
            value: LIKE-pattern needle — or, with ``grouped_values``, the literal member
                looked up.
            grouped_values: Mapping of group keys to member lists, as a grouped
                ``distinct`` result produces; switches the leaf to group-membership
                mode.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _contains_operand(
            "does_not_contain", name, column, value, grouped_values, negated=True
        )

    @staticmethod
    def contains_case_insensitive(
        name: str | OperationRef,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
        grouped_values: "dict[str, list[str]] | None" = None,
    ) -> Plan:
        """Fails a row when ``name``'s cell contains the needle under Unicode lowercase
        folding — the same LIKE operand and shapes as
        :meth:`~core_rs.Operator.contains`, with both sides folded before matching, so
        ``%``/``_``/``\\`` keep their ASCII meaning.
        ``name`` and ``column=`` each accept a column name or a scalar, grouped, or
        row-aligned text operation reference (``$id`` or
        :class:`~core_rs.operations.OperationRef`).

        Exactly one of ``column=`` (another column) or ``value=`` (a literal ``str``) is
        required. Both sides must be non-null and non-empty to compare, so a null or
        empty cell or needle passes.

        With ``grouped_values=`` the check switches to grouped mode like
        :meth:`~core_rs.Operator.contains`, except membership compares case-folded
        rather than byte-exact.

        Args:
            name: Column whose cells are tested for the needle.
            column: Right-side operand compared cell-by-cell — a column name or a
                scalar, grouped, or row-aligned text operation reference (``$id`` or
                :class:`~core_rs.operations.OperationRef`); mutually exclusive with
                ``value``.
            value: LIKE-pattern needle — or, with ``grouped_values``, the literal member
                looked up.
            grouped_values: Mapping of group keys to member lists, as a grouped
                ``distinct`` result produces; switches the leaf to group-membership
                mode.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _contains_operand(
            "contains_case_insensitive", name, column, value, grouped_values, negated=False
        )

    @staticmethod
    def does_not_contain_case_insensitive(
        name: str | OperationRef,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
        grouped_values: "dict[str, list[str]] | None" = None,
    ) -> Plan:
        """Fails a row when ``name``'s cell does not contain the needle under Unicode
        lowercase folding — the same LIKE operand, shapes, and folding as
        :meth:`~core_rs.Operator.contains_case_insensitive`, but an unmatched
        comparison fails, including a null or empty cell or needle.
        ``name`` and ``column=`` each accept a column name or a scalar, grouped, or
        row-aligned text operation reference (``$id`` or
        :class:`~core_rs.operations.OperationRef`).

        With ``grouped_values=`` the check switches to grouped mode: a row fails when
        ``value=`` case-folds to no member of the group its key cell selects.

        Args:
            name: Column whose cells are tested for the needle.
            column: Right-side operand compared cell-by-cell — a column name or a
                scalar, grouped, or row-aligned text operation reference (``$id`` or
                :class:`~core_rs.operations.OperationRef`); mutually exclusive with
                ``value``.
            value: LIKE-pattern needle — or, with ``grouped_values``, the literal member
                looked up.
            grouped_values: Mapping of group keys to member lists, as a grouped
                ``distinct`` result produces; switches the leaf to group-membership
                mode.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _contains_operand(
            "does_not_contain_case_insensitive", name, column, value, grouped_values, negated=True
        )

    @staticmethod
    def contains_grouped_operation(set_id: str | OperationRef, *, value: str) -> Plan:
        """``contains`` over the group sets a grouped ``distinct`` operation produces
        for ``set_id`` — the ``name: $id`` form, usable only inside a
        :class:`~core_rs.Rule` where the operation supplies the group sets and its
        ``group`` column becomes the leaf's key column.

        ``value=`` is the required literal member, compared byte-exact.

        Args:
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.
            value: Literal member string looked up in each row's group set.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _grouped_contains_operation(_operation_id(set_id), value, False, False)

    @staticmethod
    def does_not_contain_grouped_operation(
        set_id: str | OperationRef, *, value: str
    ) -> Plan:
        """Negated form of :meth:`~core_rs.Operator.contains_grouped_operation`: a row
        fails when ``value=`` is absent from the group its key cell selects.

        Args:
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.
            value: Literal member string looked up in each row's group set.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _grouped_contains_operation(_operation_id(set_id), value, True, False)

    @staticmethod
    def contains_operation_list(
        set_id: str | OperationRef, *, value: str, value_is_literal: bool = False
    ) -> Plan:
        """Fails a row when the list a list-producing operation result named by
        ``set_id`` — a ``minus``, ``intersect``, ``study_domains``,
        ``get_column_order_from_dataset``, or ``get_countries`` ``$id``, or a
        ``distinct`` set — contains the operand, compared byte-exact.

        ``value=`` is a column name whose cell is tested, or the fixed member text
        itself under ``value_is_literal=True``. A null cell never contains; ``""`` is an
        ordinary member. Usable only inside a :class:`~core_rs.Rule`, where the
        operation supplies the list.

        Args:
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.
            value: Column name whose cell is tested, or the fixed member text when
                ``value_is_literal=True``.
            value_is_literal: ``True`` treats ``value`` as the fixed member text rather
                than a column name.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _contains_operation_list(
            _operation_id(set_id), value, value_is_literal, False, False
        )

    @staticmethod
    def does_not_contain_operation_list(
        set_id: str | OperationRef, *, value: str, value_is_literal: bool = False
    ) -> Plan:
        """Negated form of :meth:`~core_rs.Operator.contains_operation_list`: a row
        fails when the referenced list does not contain the operand — a null cell
        fails.

        Args:
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.
            value: Column name whose cell is tested, or the fixed member text when
                ``value_is_literal=True``.
            value_is_literal: ``True`` treats ``value`` as the fixed member text rather
                than a column name.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _contains_operation_list(
            _operation_id(set_id), value, value_is_literal, True, False
        )

    @staticmethod
    def contains_case_insensitive_grouped_operation(
        set_id: str | OperationRef, *, value: str
    ) -> Plan:
        """Case-folding form of :meth:`~core_rs.Operator.contains_grouped_operation`:
        membership compares under Unicode lowercase folding rather than byte-exact.

        Args:
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.
            value: Literal member string looked up in each row's group set.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _grouped_contains_operation(_operation_id(set_id), value, False, True)

    @staticmethod
    def does_not_contain_case_insensitive_grouped_operation(
        set_id: str | OperationRef, *, value: str
    ) -> Plan:
        """Negated form of
        :meth:`~core_rs.Operator.contains_case_insensitive_grouped_operation`: a row
        fails when ``value=`` case-folds to no member of the group its key cell selects.

        Args:
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.
            value: Literal member string looked up in each row's group set.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _grouped_contains_operation(_operation_id(set_id), value, True, True)

    @staticmethod
    def contains_case_insensitive_operation_list(
        set_id: str | OperationRef, *, value: str, value_is_literal: bool = False
    ) -> Plan:
        """Case-folding form of :meth:`~core_rs.Operator.contains_operation_list`: a
        row fails when the referenced list contains the operand under Unicode lowercase
        folding rather than byte-exact comparison.

        Args:
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.
            value: Column name whose cell is tested, or the fixed member text when
                ``value_is_literal=True``.
            value_is_literal: ``True`` treats ``value`` as the fixed member text rather
                than a column name.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _contains_operation_list(
            _operation_id(set_id), value, value_is_literal, False, True
        )

    @staticmethod
    def does_not_contain_case_insensitive_operation_list(
        set_id: str | OperationRef, *, value: str, value_is_literal: bool = False
    ) -> Plan:
        """Negated form of
        :meth:`~core_rs.Operator.contains_case_insensitive_operation_list`: a row fails
        when the referenced list case-folds to no copy of the operand — a null cell
        fails.

        Args:
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.
            value: Column name whose cell is tested, or the fixed member text when
                ``value_is_literal=True``.
            value_is_literal: ``True`` treats ``value`` as the fixed member text rather
                than a column name.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _contains_operation_list(
            _operation_id(set_id), value, value_is_literal, True, True
        )

    @staticmethod
    def is_not_substring_of(
        name: str,
        *,
        column: str | None = None,
        value: str | None = None,
        values: "Iterable[str]" = _UNSET,
        set_id: str | OperationRef | None = None,
    ) -> Plan:
        """Fails a row when ``name``'s cell is a substring of no candidate — the cell is
        the LIKE needle, matched against exactly one of ``column=`` (another column's
        cell), ``value=`` (a literal ``str``), ``values=`` (a sequence of literal
        strings), or ``set_id=`` (the ``$id`` of a declared ``distinct`` operation
        result, usable only inside a :class:`~core_rs.Rule`).

        A null or empty cell fails; a null or empty candidate is skipped and, when no
        usable candidate remains, the row fails. Candidates are never parsed as
        patterns; an empty ``values=`` list fails every non-empty cell.

        Args:
            name: Column whose cells are the LIKE needle matched against the candidates.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.
            value: Literal string operand; mutually exclusive with ``column``.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            set_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of the
                declared operation result to read.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        variants = (
            column is not None,
            value is not None,
            values is not _UNSET,
            set_id is not None,
        ).count(True)
        if variants != 1:
            raise ValueError(
                "exactly one of 'column', 'value', 'values', or 'set_id' is required"
            )
        if values is not _UNSET or set_id is not None:
            return _membership_operand("is_not_substring_of", name, values, set_id)
        return _string_operand("is_not_substring_of", name, column, value)

    @staticmethod
    def longer_than(name: str, threshold: int) -> Plan:
        """Fails a row when ``name``'s cell is longer than ``threshold`` Unicode
        characters — not bytes.

        ``threshold`` must be a non-negative int. Null cells pass; an empty cell has
        length 0.

        Args:
            name: Column whose cell lengths are compared against ``threshold``.
            threshold: Positive occurrence-count or length threshold.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the length threshold or operand is negative or exceeds the
                i64 range.
        """
        return _length("longer_than", name, threshold)

    @staticmethod
    def longer_than_or_equal_to(name: str, threshold: int) -> Plan:
        """Fails a row when ``name``'s cell is ``threshold`` Unicode characters long or
        longer — :meth:`~core_rs.Operator.longer_than` with the boundary included.

        ``threshold`` must be a non-negative int. Null cells pass; an empty cell has
        length 0.

        Args:
            name: Column whose cell lengths are compared against ``threshold``.
            threshold: Non-negative length threshold in Unicode characters.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the length threshold or operand is negative or exceeds the
                i64 range.
        """
        return _length("longer_than_or_equal_to", name, threshold)

    @staticmethod
    def shorter_than(name: str, threshold: int) -> Plan:
        """Fails a row when ``name``'s cell is shorter than ``threshold`` Unicode
        characters — an empty cell (length 0) fails for any positive ``threshold``;
        null cells pass.

        Args:
            name: Column whose cell lengths are compared against ``threshold``.
            threshold: Positive occurrence-count or length threshold.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the length threshold or operand is negative or exceeds the
                i64 range.
        """
        return _length("shorter_than", name, threshold)

    @staticmethod
    def shorter_than_or_equal_to(name: str, threshold: int) -> Plan:
        """Fails a row when ``name``'s cell is ``threshold`` Unicode characters long or
        shorter — :meth:`~core_rs.Operator.shorter_than` with the boundary included.

        Args:
            name: Column whose cell lengths are compared against ``threshold``.
            threshold: Positive occurrence-count or length threshold.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the length threshold or operand is negative or exceeds the
                i64 range.
        """
        return _length("shorter_than_or_equal_to", name, threshold)

    @staticmethod
    def is_title_case(name: str) -> Plan:
        """Fails a row when ``name``'s cell is title case under the deterministic
        English contract — major words uppercase-initialed, minor words lowercased
        except in first, last, and post-colon positions, and two-letter-or-longer
        all-uppercase acronyms accepted anywhere.

        Null, empty, and alphabetic-free cells pass in both polarities.

        Args:
            name: Column whose cells are tested for title case.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _string("is_title_case", name, None, None)

    @staticmethod
    def is_not_title_case(name: str) -> Plan:
        """Fails a row when ``name``'s cell departs from title case —
        :meth:`~core_rs.Operator.is_title_case` inverted.

        Args:
            name: Column whose cells are tested against title case.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _string("is_not_title_case", name, None, None)

    @staticmethod
    def split_parts_have_equal_length(name: str, separator: str = "/") -> Plan:
        """Fails a row when ``name``'s cell splits into two or more ``separator``-delimited
        parts of equal Unicode character count — the violation shape of pipe- or
        slash-delimited composite codes whose segments must differ in length.

        Null or empty cells pass, and a cell without the separator — fewer than two
        parts — passes. Empty parts count as ordinary zero-length parts.

        Args:
            name: Column whose cells are split and compared by part length.
            separator: Non-empty delimiter string; defaults to ``"/"``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``separator`` is empty.
        """
        return _split_parts("split_parts_have_equal_length", name, separator)

    @staticmethod
    def split_parts_have_unequal_length(name: str, separator: str = "/") -> Plan:
        """Fails a row when ``name``'s cell splits into two or more ``separator``-delimited
        parts of unequal Unicode character count —
        :meth:`~core_rs.Operator.split_parts_have_equal_length` inverted.

        Args:
            name: Column whose cells are split and compared by part length.
            separator: Non-empty delimiter string; defaults to ``"/"``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``separator`` is empty.
        """
        return _split_parts("split_parts_have_unequal_length", name, separator)

    @staticmethod
    def has_not_equal_length(
        name: str, *, column: str | None = None, value: int | None = None
    ) -> Plan:
        """Fails a row when ``name``'s non-empty cell length differs from the operand —
        ``value=`` a fixed threshold in Unicode characters or ``column=`` another
        column's cell length.

        Exactly one is required. A null or empty ``name`` cell passes, and a null column
        operand cell passes; an empty operand cell has length 0.

        Args:
            name: Column whose cell lengths are compared against the operand.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.
            value: Literal length in Unicode characters; mutually exclusive with
                ``column``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the length threshold or operand is negative or exceeds the
                i64 range.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _length_operand("has_not_equal_length", name, column, value)

    @staticmethod
    def has_equal_length(
        name: str, *, column: str | None = None, value: int | None = None
    ) -> Plan:
        """Fails a row when ``name``'s non-empty cell length equals the operand — the
        complement of :meth:`~core_rs.Operator.has_not_equal_length`, sharing its
        operand shape and its pass outcome for null or empty cells.

        Exactly one of ``value=`` (a fixed threshold in Unicode characters) or
        ``column=`` (another column's cell length) is required. A null or empty ``name``
        cell passes, and a null column operand cell passes; an empty operand cell has
        length 0.

        Args:
            name: Column whose cell lengths are compared against the operand.
            column: Right-side operand column compared cell-by-cell; mutually exclusive
                with ``value``.
            value: Literal length in Unicode characters; mutually exclusive with
                ``column``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the length threshold or operand is negative or exceeds the
                i64 range.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _length_operand("has_equal_length", name, column, value)

    @staticmethod
    def date_equal_to(
        name: str,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
        date_component: str = "auto",
    ) -> Plan:
        """Fails a row when ``name``'s date cell compares equal to the operand at
        ``date_component`` granularity — ``"auto"`` uses the shared precision of both
        values.

        Exactly one of ``column=`` (another column) or ``value=`` (an ISO 8601 literal,
        partial forms allowed) is required. Rows not comparable — a missing, empty, or
        unparseable cell on either side — pass.

        Args:
            name: Date column compared against the operand.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.
            value: Literal ISO date text compared at ``date_component`` granularity;
                mutually exclusive with ``column``.
            date_component: Comparison granularity; ``"auto"`` uses the shared precision
                of both values.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _date_comparison(
            "date_equal_to", name, column, value, date_component
        )

    @staticmethod
    def date_not_equal_to(
        name: str,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
        date_component: str = "auto",
    ) -> Plan:
        """Fails a row when ``name``'s date cell does not compare equal to the operand
        at ``date_component`` granularity — a row with a missing, empty, or invalid
        value on either side fails, including two invalid values; only a row absent
        on both sides passes.

        Two valid dates sharing no precision also pass.

        Args:
            name: Date column compared against the operand.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.
            value: Literal ISO date text compared at ``date_component`` granularity;
                mutually exclusive with ``column``.
            date_component: Comparison granularity; ``"auto"`` uses the shared precision
                of both values.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _date_comparison(
            "date_not_equal_to", name, column, value, date_component
        )

    @staticmethod
    def date_greater_than(
        name: str,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
        date_component: str = "auto",
    ) -> Plan:
        """Fails a row when ``name``'s date cell compares later than the operand at
        ``date_component`` granularity.

        Args:
            name: Date column compared against the operand.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.
            value: Literal ISO date text compared at ``date_component`` granularity;
                mutually exclusive with ``column``.
            date_component: Comparison granularity; ``"auto"`` uses the shared precision
                of both values.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _date_comparison(
            "date_greater_than", name, column, value, date_component
        )

    @staticmethod
    def date_greater_than_or_equal_to(
        name: str,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
        date_component: str = "auto",
    ) -> Plan:
        """Fails a row when ``name``'s date cell compares later than or equal to the
        operand at ``date_component`` granularity.

        Args:
            name: Date column compared against the operand.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.
            value: Literal ISO date text compared at ``date_component`` granularity;
                mutually exclusive with ``column``.
            date_component: Comparison granularity; ``"auto"`` uses the shared precision
                of both values.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _date_comparison(
            "date_greater_than_or_equal_to",
            name,
            column,
            value,
            date_component,
        )

    @staticmethod
    def date_less_than(
        name: str,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
        date_component: str = "auto",
    ) -> Plan:
        """Fails a row when ``name``'s date cell compares earlier than the operand at
        ``date_component`` granularity.

        Args:
            name: Date column compared against the operand.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.
            value: Literal ISO date text compared at ``date_component`` granularity;
                mutually exclusive with ``column``.
            date_component: Comparison granularity; ``"auto"`` uses the shared precision
                of both values.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _date_comparison(
            "date_less_than", name, column, value, date_component
        )

    @staticmethod
    def date_less_than_or_equal_to(
        name: str,
        *,
        column: str | OperationRef | None = None,
        value: str | None = None,
        date_component: str = "auto",
    ) -> Plan:
        """Fails a row when ``name``'s date cell compares earlier than or equal to the
        operand at ``date_component`` granularity.

        Args:
            name: Date column compared against the operand.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.
            value: Literal ISO date text compared at ``date_component`` granularity;
                mutually exclusive with ``column``.
            date_component: Comparison granularity; ``"auto"`` uses the shared precision
                of both values.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _date_comparison(
            "date_less_than_or_equal_to",
            name,
            column,
            value,
            date_component,
        )

    @staticmethod
    def invalid_date(name: str) -> Plan:
        """Fails a row when ``name``'s cell is not a valid ISO 8601 date — a missing or
        empty cell fails as well.

        Args:
            name: Column whose cells are validated as ISO 8601 dates.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _date("invalid_date", name, None, None, None, None)

    @staticmethod
    def is_complete_date(name: str) -> Plan:
        """Fails a row when ``name``'s cell is a complete ISO 8601 date — a missing,
        empty, or partial cell passes.

        Args:
            name: Column whose cells are tested for complete ISO 8601 dates.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _date("is_complete_date", name, None, None, None, None)

    @staticmethod
    def is_incomplete_date(name: str) -> Plan:
        """Fails a row when ``name``'s cell is not a complete ISO 8601 date — a missing,
        empty, or partial cell fails as well.

        Args:
            name: Column whose cells are tested for incomplete ISO 8601 dates.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _date("is_incomplete_date", name, None, None, None, None)

    @staticmethod
    def invalid_date_interval(name: str) -> Plan:
        """Fails a row when ``name``'s cell is not a valid ISO 8601 date interval — a
        missing or empty cell fails as well.

        Args:
            name: Column whose cells are validated as ISO 8601 date intervals.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _date("invalid_date_interval", name, None, None, None, None)

    @staticmethod
    def invalid_duration(name: str, *, negative: bool) -> Plan:
        """Fails a row when ``name``'s populated cell is not a valid ISO 8601 duration;
        ``negative=True`` also admits a leading ``-``.

        A missing cell passes and an empty cell fails.

        Args:
            name: Column whose populated cells are validated as ISO 8601 durations.
            negative: ``True`` also admits a leading ``-`` in the duration.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        if not isinstance(negative, bool):
            raise TypeError(
                f"negative must be a bool, got {type(negative).__name__}"
            )
        return _date("invalid_duration", name, None, None, None, negative)

    @staticmethod
    def external_dictionary(
        name: str,
        *,
        operator: str,
        case_insensitive: bool = False,
        filter_attribute: "str | None" = None,
        filter_value: "str | None" = None,
        filter_id: str | OperationRef | None = None,
    ) -> Plan:
        """Fails a row when ``name``'s cell fails the dictionary lookup ``operator``
        selects — one of the thirteen ``is_valid_loinc_code_reference``,
        ``is_not_valid_loinc_code_reference``,
        ``is_not_valid_{unii,medrt,snomed,meddra,whodrug}_{code,term}_reference``,
        and ``is_not_valid_whodrug_level_reference`` operators.

        A null is a non-match; an empty string is compared as a value. The column must
        be a UTF-8 string type (MedDRA code lookups also accept integers, floats, and
        supported Decimal128 columns).

        ``case_insensitive`` lowercases both sides of a code or term comparison
        (rejected for the WHODrug level lookup); ``filter_attribute``/``filter_value``
        pair a dictionary-side filter — ``"term_type"`` for MedDRA, ``"status"`` or
        ``"version"`` for LOINC — supplied together or not at all. Evaluation requires
        the matching :class:`~core_rs.ExternalDictionary` in the
        :class:`~core_rs.ReferenceData` passed to :meth:`~core_rs.Plan.collect` or
        :func:`~core_rs.evaluate_rule`; a missing family raises ``ValueError`` at
        :meth:`~core_rs.Plan.collect` and reports the rule incomplete.

        ``filter_id`` is the symbolic form — a LOINC code lookup's ``version`` filter
        bound to the ``$id`` or :class:`~core_rs.operations.OperationRef` of a declared
        dictionary-version operation result; it is exclusive with the literal filter
        options and binds only inside a :class:`~core_rs.Rule` — a direct
        :meth:`~core_rs.Plan.collect` on the symbolic leaf raises ``ValueError``.

        Args:
            name: Column whose cells are validated against the external dictionary.
            operator: External-dictionary check operator name.
            case_insensitive: ``True`` lowercases both sides of the comparison.
            filter_attribute: Dictionary attribute selecting the release to compare
                against.
            filter_value: Dictionary attribute value selecting the release to compare
                against.
            filter_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of
                the operation result supplying the filter value.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        if not isinstance(case_insensitive, bool):
            raise TypeError(
                f"case_insensitive must be a bool, got {type(case_insensitive).__name__}"
            )
        filter_id = _operation_id(filter_id)
        for parameter, argument in (
            ("filter_attribute", filter_attribute),
            ("filter_value", filter_value),
            ("filter_id", filter_id),
        ):
            if argument is not None and not isinstance(argument, str):
                raise TypeError(
                    f"{parameter} must be str or None, got {type(argument).__name__}"
                )
        return _dictionary_check(
            name,
            operator,
            case_insensitive=case_insensitive,
            filter_attribute=filter_attribute,
            filter_value=filter_value,
            filter_id=filter_id,
        )

    @staticmethod
    def is_not_latest_available_external_dictionary_version(
        name: str,
        *,
        version: "str | None" = None,
        version_column: "str | None" = None,
        version_id: str | OperationRef | None = None,
    ) -> Plan:
        """Fails a row when the MedDRA version that coded the record was not the latest
        release available at the study start date in ``name`` — the
        ``is_not_latest_available_external_dictionary_version`` operator.

        ``name`` is the start-date text column; the declared version is exactly one of
        ``version`` (a literal text), ``version_column`` (a per-row column), or
        ``version_id`` (the ``$id`` or :class:`~core_rs.operations.OperationRef` of a
        declared ``get_define_external_dictionary_version`` MedDRA operation, which
        binds only inside a :class:`~core_rs.Rule` — a direct
        :meth:`~core_rs.Plan.collect` on the symbolic leaf raises ``ValueError``). A
        null start date selects no release and fails; a malformed date is a type error;
        a null or empty version cell reports ``missing_reference``.

        Args:
            name: Study start-date text column.
            version: Literal MedDRA version text; mutually exclusive with
                ``version_column`` and ``version_id``.
            version_column: Column carrying per-row MedDRA versions; mutually exclusive
                with ``version`` and ``version_id``.
            version_id: ``$id`` string or :class:`~core_rs.operations.OperationRef` of
                the declared version operation result.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the version operand combination is invalid.
        """
        version_id = _operation_id(version_id)
        for parameter, argument in (
            ("version", version),
            ("version_column", version_column),
            ("version_id", version_id),
        ):
            if argument is not None and not isinstance(argument, str):
                raise TypeError(
                    f"{parameter} must be str or None, got {type(argument).__name__}"
                )
        return _meddra_version(
            name,
            version=version,
            version_column=version_column,
            version_id=version_id,
        )

    @staticmethod
    def inconsistent_enumerated_columns(name: str) -> Plan:
        """Fails a row when an adjacent pair of the enumerated column series named by
        ``name`` goes from missing to populated — the later column is populated while
        the earlier one is not.

        ``name`` is the series base (such as ``"TSVAL"``): the series selects, from the
        table's schema, the base column plus every column named ``name`` followed by
        ASCII digits only, ordered base first then by numeric suffix regardless of
        schema order. A series of zero or one columns can never fail; a null,
        empty-string, or ``NaN`` cell counts as missing. A selected column that is not
        ``str``, ``int64``, ``float32``, ``float64``, or supported ``decimal128`` fails
        :meth:`~core_rs.Plan.collect` with ``ValueError``.

        Args:
            name: Series base column name (such as ``"TSVAL"``) selecting the enumerated
                column series.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _enumerated("inconsistent_enumerated_columns", name, None)

    @staticmethod
    def not_in_enumerated_columns(name: str, value: str) -> Plan:
        """Fails a row when no column of the enumerated series named by ``name`` holds a
        non-empty cell exactly equal to ``value`` — case-sensitive, no trimming.

        A row where every cell is missing fails, as does every row when the series
        selects no columns or ``value`` is empty. The series resolves like
        :meth:`~core_rs.Operator.inconsistent_enumerated_columns`; selected columns must
        be string-typed.

        Args:
            name: Series base column name selecting the enumerated column series.
            value: Required member string every series column is compared against.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        if not isinstance(value, str):
            raise TypeError(
                f"value must be str, got {type(value).__name__}"
            )
        return _enumerated("not_in_enumerated_columns", name, value)

    @staticmethod
    def is_unique_set(name: str, keys: Sequence[str] = ()) -> Plan:
        """Fails every row whose ``(name, *keys)`` column tuple occurs exactly once in
        the table — the complement of
        :meth:`~core_rs.Operator.is_not_unique_set`, so duplicated tuples pass and
        singletons fail, with the same key columns, null/``""`` folding, and column
        type requirements.

        Args:
            name: Column whose values form the first component of each uniqueness tuple.
            keys: Ordered column names forming the key tuple; may be empty where noted.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _table(
            "is_unique_set",
            name,
            _columns(keys, "keys"),
            None,
            None,
            None,
            None,
        )

    @staticmethod
    def is_not_unique_set(name: str, keys: Sequence[str] = ()) -> Plan:
        """Fails every row whose ``(name, *keys)`` column tuple repeats anywhere in the
        table — uniqueness state spans all input chunks, so a duplicate in a later
        chunk flags a row in an earlier one.

        ``keys`` may be empty to check ``name`` alone. Null and ``""`` cells fold into
        one missing key component. Every key column must be ``str``, ``int64``,
        ``float32``, ``float64``, or supported ``decimal128`` — a missing column or
        another declared type fails :meth:`~core_rs.Plan.collect` with ``ValueError``.

        Args:
            name: Column whose values form the first component of each uniqueness tuple.
            keys: Ordered column names forming the key tuple; may be empty where noted.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _table(
            "is_not_unique_set",
            name,
            _columns(keys, "keys"),
            None,
            None,
            None,
            None,
        )

    @staticmethod
    def is_not_unique_relationship(
        name: str, columns: Sequence[str]
    ) -> Plan:
        """Fails every row that breaks the 1-to-1 mapping between ``name`` and the
        ``columns`` tuple: a ``name`` cell paired with different tuples, or a tuple
        paired with different ``name`` cells, fails every involved row in either
        direction.

        Rows repeating an identical pair do not collide. ``columns`` must be a non-empty
        sequence of str — an empty one is a ``ValueError``; column requirements match
        :meth:`~core_rs.Operator.is_not_unique_set`.

        Args:
            name: Column whose values are mapped 1-to-1 against the ``columns`` tuple.
            columns: Ordered relationship column names compared against ``name``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the column sequence is empty.
        """
        return _table(
            "is_not_unique_relationship",
            name,
            _columns(columns, "columns"),
            None,
            None,
            None,
            None,
        )

    @staticmethod
    def is_unique_relationship(
        name: str, columns: Sequence[str]
    ) -> Plan:
        """Fails every row that does not break the 1-to-1 mapping between ``name`` and
        the ``columns`` tuple — the complement of
        :meth:`~core_rs.Operator.is_not_unique_relationship`, so rows involved in a
        cardinality conflict pass, with the same operand shape and column requirements.

        Args:
            name: Column whose values are mapped 1-to-1 against the ``columns`` tuple.
            columns: Ordered relationship column names compared against ``name``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the column sequence is empty.
        """
        return _table(
            "is_unique_relationship",
            name,
            _columns(columns, "columns"),
            None,
            None,
            None,
            None,
        )

    @staticmethod
    def present_on_multiple_rows_within(
        name: str, within: str, threshold: int = 1
    ) -> Plan:
        """Fails a row whose ``(name, within)`` value tuple appears more than
        ``threshold`` times across the whole table.

        ``within`` is the grouping column; ``threshold`` is a positive int, default 1. A
        missing (``None`` or ``NaN``) ``name`` or ``within`` cell still counts; ``""``
        stays a distinct value. Column requirements match
        :meth:`~core_rs.Operator.is_not_unique_set`.

        Args:
            name: Column whose values are counted together with ``within``.
            within: Grouping column name — or a sequence of them where the signature
                allows — inside which rows are compared.
            threshold: Positive occurrence-count or length threshold.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``threshold`` is not a positive int in the i64 range.
        """
        return _rows_within(
            "present_on_multiple_rows_within", name, within, threshold
        )

    @staticmethod
    def not_present_on_multiple_rows_within(
        name: str, within: str, threshold: int = 1
    ) -> Plan:
        """Complement of :meth:`~core_rs.Operator.present_on_multiple_rows_within` —
        fails a row whose ``(name, within)`` tuple appears at most ``threshold``
        times, so singleton groups are flagged and over-threshold groups pass.

        Args:
            name: Column whose values are counted together with ``within``.
            within: Grouping column name — or a sequence of them where the signature
                allows — inside which rows are compared.
            threshold: Positive occurrence-count or length threshold.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``threshold`` is not a positive int in the i64 range.
        """
        return _rows_within(
            "not_present_on_multiple_rows_within", name, within, threshold
        )

    @staticmethod
    def has_same_values(name: str) -> Plan:
        """Fails every row when all ``name`` cells in the table are equal — including
        all missing (``None`` or ``NaN``); a ``""`` cell stays a distinct value, so a
        mix of ``""`` and another value passes.

        The column requirements match :meth:`~core_rs.Operator.is_not_unique_set`.

        Args:
            name: Column whose cells are compared for equality across the table.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _table("has_same_values", name, None, None, None, None, None)

    @staticmethod
    def has_different_values(name: str) -> Plan:
        """Fails every row when the ``name`` cells take two or more distinct values —
        the complement of :meth:`~core_rs.Operator.has_same_values`, so uniform,
        single-row, and empty tables pass. Missing (``None`` or ``NaN``) cells fold
        into one value and ``""`` stays distinct.

        The column requirements match :meth:`~core_rs.Operator.is_not_unique_set`.

        Args:
            name: Column whose cells are compared for equality across the table.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _table("has_different_values", name, None, None, None, None, None)

    @staticmethod
    def is_inconsistent_across_dataset(
        name: str,
        keys: Sequence[str],
        *,
        where_populated: bool = False,
        where_populated_columns: Sequence[str] | None = None,
    ) -> Plan:
        """Groups records by the ``keys`` column tuple and fails every participating row
        in a group where ``name`` takes more than one distinct value — a missing
        ``name`` cell counts as a distinct value.

        ``keys`` must be a non-empty sequence of str. ``where_populated=True`` restricts
        participation to rows where ``name`` and every key column are populated;
        ``where_populated_columns`` additionally requires every listed column populated
        and, when given, must be non-empty. Excluded rows pass. Column requirements
        match :meth:`~core_rs.Operator.is_not_unique_set`.

        Args:
            name: Column whose consistency is checked within each ``keys`` group.
            keys: Ordered column names forming the key tuple; may be empty where noted.
            where_populated: ``True`` restricts participation to rows populated in
                ``name`` and every key column.
            where_populated_columns: Additional columns that must be populated for a row
                to participate.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the column sequence is empty.
        """
        if not isinstance(where_populated, bool):
            raise TypeError(
                f"where_populated must be a bool, got {type(where_populated).__name__}"
            )
        populated_columns = (
            None
            if where_populated_columns is None
            else _columns(where_populated_columns, "where_populated_columns")
        )
        return _table(
            "is_inconsistent_across_dataset",
            name,
            _columns(keys, "keys"),
            None,
            None,
            where_populated,
            populated_columns,
        )

    @staticmethod
    def not_contains_all(name: str, *, values: Sequence[str]) -> Plan:
        """Fails every row when the non-empty ``name`` values do not cover every element
        of the required list ``values`` — a whole-table check: one verdict decided
        over all chunks applies to every row.

        ``None`` and ``""`` cells drop out of the observed set; case and whitespace
        compare verbatim. Every element counts, so a duplicated required element or a
        required ``""`` can never be fully matched; an empty ``values`` passes every
        row. The column must be ``str``-typed.

        Args:
            name: Column whose non-empty values form the observed set.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _table_set(
            "not_contains_all", name, _strings(values), None
        )

    @staticmethod
    def contains_all(name: str, *, values: Sequence[str]) -> Plan:
        """Fails every row when the non-empty ``name`` values cover every element of
        the required list ``values`` — the complement of
        :meth:`~core_rs.Operator.not_contains_all`, sharing its whole-table verdict,
        verbatim comparison, and duplicate/empty-element contract: a duplicated
        required element or a required ``""`` can never be fully matched, so either
        fails every row, and an empty ``values`` list fails too.

        Args:
            name: Column whose non-empty values form the observed set.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _table_set(
            "contains_all", name, _strings(values), None
        )

    @staticmethod
    def shares_no_elements_with(
        name: str, *, values=_UNSET, column: str | None = None
    ) -> Plan:
        """Fails every row when the non-empty ``name`` values and the right set share no
        element — a whole-table check: one verdict decided over all chunks applies to
        every row.

        Exactly one of ``values=`` (a sequence of literal strings) or ``column=``
        (another column read across all chunks) is required. ``None`` and ``""`` entries
        drop out of both sets; duplicates and order never matter, so an empty left set
        fails. Both columns must be ``str``-typed.

        Args:
            name: Column whose non-empty values form the left set.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _set_operand("shares_no_elements_with", name, values, column)

    @staticmethod
    def shares_at_least_one_element_with(
        name: str, *, values=_UNSET, column: str | None = None
    ) -> Plan:
        """Fails every row when the non-empty ``name`` values and the right set share
        at least one element — the complement of
        :meth:`~core_rs.Operator.shares_no_elements_with`, sharing its operand shapes
        and whole-table verdict. ``None`` and ``""`` entries drop out of both sets; an
        empty left set passes.

        Args:
            name: Column whose non-empty values form the left set.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _set_operand("shares_at_least_one_element_with", name, values, column)

    @staticmethod
    def shares_exactly_one_element_with(
        name: str, *, values=_UNSET, column: str | None = None
    ) -> Plan:
        """Fails every row when the non-empty ``name`` values and the right set share
        exactly one distinct element — repeated occurrences of the same shared member
        still count once. ``None`` and ``""`` entries drop out of both sets; zero or
        two-or-more shared elements pass.

        Exactly one of ``values=`` (a sequence of literal strings) or ``column=``
        (another column read across all chunks) is required.

        Args:
            name: Column whose non-empty values form the left set.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _set_operand("shares_exactly_one_element_with", name, values, column)

    @staticmethod
    def is_not_ordered_subset_of(
        name: str, *, values=_UNSET, column: str | None = None
    ) -> Plan:
        """Fails every row when the non-empty ``name`` values, in input order, do not
        form an ordered subset of the right sequence — a whole-table check: one
        verdict decided over all chunks applies to every row.

        Exactly one of ``values=`` (a sequence of literal strings) or ``column=``
        (another column read across all chunks) is required. Each right value keeps its
        first match position and each left value must land strictly later than the
        previous one: a left value with no right counterpart fails, as does a repeat
        that cannot advance. ``None`` and ``""`` entries drop out of both sides; an
        empty left set passes. Both columns must be ``str``-typed.

        Args:
            name: Column whose non-empty values form the left sequence.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _set_operand("is_not_ordered_subset_of", name, values, column)

    @staticmethod
    def is_ordered_subset_of(
        name: str, *, values=_UNSET, column: str | None = None
    ) -> Plan:
        """Fails every row when the non-empty ``name`` values, in input order, form an
        ordered subset of the right sequence — the complement of
        :meth:`~core_rs.Operator.is_not_ordered_subset_of`, sharing its first-match
        positions, strict advancement, and ``None``/``""`` handling.

        Exactly one of ``values=`` (a sequence of literal strings) or ``column=``
        (another column read across all chunks) is required.

        Args:
            name: Column whose non-empty values form the left sequence.
            values: Sequence of literal candidate strings compared byte-exactly with no
                trimming.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _set_operand("is_ordered_subset_of", name, values, column)

    @staticmethod
    def is_not_ordered_set(name: str, *, within: str | Sequence[str]) -> Plan:
        r"""Fails every non-empty ``name`` row of a ``within`` group whose input-order
        cells contain a descending adjacent pair — a whole-table check: rows group by
        the ``within`` columns in Arrow input order across all batches.

        A null target cell breaks the comparison but retains its row; null group keys
        form a group and remain distinct from empty-string keys, and an empty ``""``
        target participates in text order. Both sides render as text and compare as
        unsigned decimal numbers when both match ``^[0-9]+(\.[0-9]+)?$``, byte order
        otherwise. ``within`` is one column name or a non-empty sequence of them; every
        column must be ``str``, ``int64``, ``float32``, ``float64``, or supported
        ``decimal128``.

        Raises ``TypeError`` for wrongly typed arguments, ``ValueError`` for an empty
        ``within`` list, an unknown column, or an unsupported column type.

        Args:
            name: Column whose cells are checked for ordering within each ``within``
                group.
            within: Grouping column name — or a sequence of them where the signature
                allows — inside which rows are compared.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        keys = [within] if isinstance(within, str) else _columns(within, "within")
        return _order("is_not_ordered_set", name, keys, None, None, True)

    @staticmethod
    def is_ordered_set(name: str, *, within: str | Sequence[str]) -> Plan:
        """Positive complement of :meth:`~core_rs.Operator.is_not_ordered_set`: fails
        every non-empty ``name`` row of a ``within`` group whose input-order cells
        contain no descending adjacent pair.

        Group formation, null handling, and unsigned-decimal comparison follow
        :meth:`~core_rs.Operator.is_not_ordered_set` exactly.

        Args:
            name: Column whose cells are checked for ordering within each ``within``
                group.
            within: Grouping column name — or a sequence of them where the signature
                allows — inside which rows are compared.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        keys = [within] if isinstance(within, str) else _columns(within, "within")
        return _order("is_ordered_set", name, keys, None, None, True)

    @staticmethod
    def is_ordered_by(name: str, *, order: str = "asc") -> Plan:
        """Fails every non-empty ``name`` row when the whole table's input-order
        cells contain no violating adjacent pair — ordered across the table as one
        group, ascending with ``order="asc"`` and descending with ``order="dsc"``.

        Null and empty ``""`` target cells always pass and break the comparison.
        Both sides render as text and compare as unsigned decimal numbers when both
        match ``^[0-9]+(\\.[0-9]+)?$``, byte order otherwise. The column must be
        ``str``, ``int64``, ``float32``, ``float64``, or supported ``decimal128``.

        Args:
            name: Column whose cells are checked for ordering across the table.
            order: ``"asc"`` or ``"dsc"`` — the row order the table must follow.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If ``order`` is not a string.
            ValueError: If ``order`` is not ``"asc"`` or ``"dsc"``.
        """
        descending = _row_order(order)
        return _ordered_by("is_ordered_by", name, descending)

    @staticmethod
    def is_not_ordered_by(name: str, *, order: str = "asc") -> Plan:
        """Complement of :meth:`~core_rs.Operator.is_ordered_by`: fails every
        non-empty ``name`` row when the whole table's input-order cells contain a
        violating adjacent pair.

        Args:
            name: Column whose cells are checked for ordering across the table.
            order: ``"asc"`` or ``"dsc"`` — the row order the table must follow.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If ``order`` is not a string.
            ValueError: If ``order`` is not ``"asc"`` or ``"dsc"``.
        """
        descending = _row_order(order)
        return _ordered_by("is_not_ordered_by", name, descending)

    @staticmethod
    def target_is_not_sorted_by(
        name: str,
        *,
        within: str | Sequence[str],
        value: Sequence[Mapping[str, str]],
        regex: str | None = None,
        strict_incremental_ordering: bool = False,
    ) -> Plan:
        """Fails a ``name`` row whose cell is inconsistent with the sorted order of
        its ``within`` group by ``value``.

        In the default non-strict mode a row fails when its target order disagrees
        with the comparator order — comparator ties are always consistent, null and
        empty-string comparators place by ``null_position``, and ISO-8601 comparator
        dates whose precisions overlap (``2024-05`` versus ``2024-05-08``) flag the
        rows they touch. With ``strict_incremental_ordering=True`` the target must
        instead equal its exact 1-based rank, so gaps or duplicates are flagged.

        ``value`` is a non-empty sequence of sort-key mappings, each with required
        ``"name"`` and ``"sort_order"`` (``"asc"``/``"desc"``) plus an optional
        ``"null_position"`` (``"first"``/``"last"``, default ``"last"``); null placement
        is independent of direction and ties keep input order. A null, nonmatching, or
        nonparticipating-capture ``name`` cell occupies its rank and passes; every other
        non-integer cell — including a present ``NaN`` — is an evaluation error.
        ``regex``, a Python ``re`` search pattern, extracts the rank text from a ``str``
        ``name`` column and must contain a capture group; without it the whole cell is
        parsed as a decimal integer (optional sign, surrounding whitespace allowed).
        Decimal128 targets must be exact integers after insignificant fractional zeroes
        are removed. Every column must be ``str``, ``int64``, ``float32``, ``float64``,
        or supported ``decimal128``.

        Raises ``TypeError`` for wrongly typed arguments — non-mapping ``value`` entries
        or non-string fields — and ``ValueError`` for a bad shape: missing
        ``"name"``/``"sort_order"``, unknown keys, invalid enum text, an empty
        ``within`` or ``value`` list, a malformed or group-less ``regex``, an unknown
        column, or an unsupported column type.

        Args:
            name: Column whose decimal-integer cells are checked against each row's
                sorted rank.
            within: Grouping column name — or a sequence of them where the signature
                allows — inside which rows are compared.
            value: Non-empty sequence of sort-key mappings with ``"name"``,
                ``"sort_order"``, and optional ``"null_position"`` entries.
            regex: Python ``re`` pattern extracting the compared part — the first
                capture group when present, otherwise the whole first match.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a sort-key mapping is malformed or ``value`` is empty.
        """
        return _target_sorted_by(
            "target_is_not_sorted_by",
            name,
            within,
            value,
            regex,
            strict_incremental_ordering,
        )

    @staticmethod
    def target_is_sorted_by(
        name: str,
        *,
        within: str | Sequence[str],
        value: Sequence[Mapping[str, str]],
        regex: str | None = None,
        strict_incremental_ordering: bool = False,
    ) -> Plan:
        """Positive complement of
        :meth:`~core_rs.Operator.target_is_not_sorted_by`: fails a ``name`` row whose
        cell is consistent with the sorted order of its ``within`` group — in strict
        mode, a row whose target equals its exact 1-based rank.

        Every operand — the ``value`` sort keys, ``regex`` capture, null and
        nonmatching targets, and the ``strict_incremental_ordering`` mode switch —
        follows :meth:`~core_rs.Operator.target_is_not_sorted_by` exactly.

        Args:
            name: Column whose decimal-integer cells are checked against each row's
                sorted rank.
            within: Grouping column name — or a sequence of them where the signature
                allows — inside which rows are compared.
            value: Non-empty sequence of sort-key mappings with ``"name"``,
                ``"sort_order"``, and optional ``"null_position"`` entries.
            regex: Python ``re`` pattern extracting the compared part — the first
                capture group when present, otherwise the whole first match.
            strict_incremental_ordering: ``True`` selects the strict
                incremental-rank mode; the default ``False`` evaluates the
                non-strict sortedness form.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a sort-key mapping is malformed or ``value`` is empty.
        """
        return _target_sorted_by(
            "target_is_sorted_by",
            name,
            within,
            value,
            regex,
            strict_incremental_ordering,
        )

    @staticmethod
    def does_not_have_next_corresponding_record(
        name: str, value: str, within: str, ordering: str
    ) -> Plan:
        """Fails a row that has a next row in its ``within`` group when the current
        row's ``name`` cell does not equal that next row's ``value`` cell — including
        when either side is missing.

        Groups sort by ``ordering`` ascending (strings lexically, numbers numerically,
        nulls last, equal ranks keep input order) and outcomes land on the original
        rows. ``name`` and ``value`` must share a logical domain: string widths
        together, binary float widths together (float32 widening exactly), supported
        decimal128 types together as exact decimal values, or integer. All columns must
        be ``str``, ``int64``, ``float32``, ``float64``, or supported ``decimal128``.

        Args:
            name: Column whose cell is compared with the next row's ``value`` cell.
            value: Column whose next-row cell the current row's ``name`` cell is
                compared against.
            within: Grouping column name — or a sequence of them where the signature
                allows — inside which rows are compared.
            ordering: Column ordering rows within each group.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        for parameter, column in (
            ("value", value),
            ("within", within),
            ("ordering", ordering),
        ):
            if not isinstance(column, str):
                raise TypeError(
                    f"{parameter} must be str, got {type(column).__name__}"
                )
        return _adjacent(
            "does_not_have_next_corresponding_record",
            name,
            value,
            within,
            ordering,
        )

    @staticmethod
    def has_next_corresponding_record(
        name: str, value: str, within: str, ordering: str
    ) -> Plan:
        """Positive complement of
        :meth:`~core_rs.Operator.does_not_have_next_corresponding_record`: fails a row
        that has a next row in its ``within`` group when the current row's ``name``
        cell equals that next row's ``value`` cell. A group-final row always passes.

        Group sorting, logical domains, and missing-cell comparison follow
        :meth:`~core_rs.Operator.does_not_have_next_corresponding_record` exactly.

        Args:
            name: Column whose cell is compared with the next row's ``value`` cell.
            value: Column whose next-row cell the current row's ``name`` cell is
                compared against.
            within: Grouping column name — or a sequence of them where the signature
                allows — inside which rows are compared.
            ordering: Column ordering rows within each group.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        for parameter, column in (
            ("value", value),
            ("within", within),
            ("ordering", ordering),
        ):
            if not isinstance(column, str):
                raise TypeError(
                    f"{parameter} must be str, got {type(column).__name__}"
                )
        return _adjacent(
            "has_next_corresponding_record",
            name,
            value,
            within,
            ordering,
        )

    @staticmethod
    def empty_within_except_last_row(
        name: str, within: str, ordering: str | None = None
    ) -> Plan:
        """Fails a row that has a next row in its ``within`` group when the current
        row's ``name`` cell is missing or empty — ``None``, ``NaN``, or ``""``.

        Groups sort by ``ordering`` like
        :meth:`~core_rs.Operator.does_not_have_next_corresponding_record`; ``None``
        keeps the input order. A group-final row always passes.

        Args:
            name: Column whose cells are tested for missing or empty values.
            within: Grouping column name — or a sequence of them where the signature
                allows — inside which rows are compared.
            ordering: Column ordering rows within each group.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        if not isinstance(within, str):
            raise TypeError(
                f"within must be str, got {type(within).__name__}"
            )
        if ordering is not None and not isinstance(ordering, str):
            raise TypeError(
                f"ordering must be str or None, got {type(ordering).__name__}"
            )
        return _adjacent(
            "empty_within_except_last_row", name, None, within, ordering
        )

    @staticmethod
    def non_empty_within_except_last_row(
        name: str, within: str, ordering: str | None = None
    ) -> Plan:
        """Complement of :meth:`~core_rs.Operator.empty_within_except_last_row`:
        fails a row that has a next row in its ``within`` group when the current
        row's ``name`` cell is present and non-empty. A group-final row always
        passes.

        Args:
            name: Column whose cells are tested for present non-empty values.
            within: Grouping column name — or a sequence of them where the signature
                allows — inside which rows are compared.
            ordering: Column ordering rows within each group.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        if not isinstance(within, str):
            raise TypeError(
                f"within must be str, got {type(within).__name__}"
            )
        if ordering is not None and not isinstance(ordering, str):
            raise TypeError(
                f"ordering must be str or None, got {type(ordering).__name__}"
            )
        return _adjacent(
            "non_empty_within_except_last_row", name, None, within, ordering
        )

    @staticmethod
    def equal_to(
        name: str | OperationRef,
        *,
        column: str | OperationRef | None = None,
        value: pa.Scalar | None = None,
        type_insensitive: bool | str = False,
    ) -> Plan:
        """Fails a row when both operands are present and equal.

        Arrow nulls and empty strings count as absent. Native numeric operands may be
        ``int64``, ``float32``, ``float64``, or supported ``decimal128``; Decimal and
        binary-float types do not meet without conversion. ``type_insensitive`` converts
        both operands at scan time — ``True`` compares text byte-exactly and
        ``"numeric"`` compares through the safe numeric cast.

        Args:
            name: Column name or operation reference (``$id`` string or
                :class:`~core_rs.operations.OperationRef`) producing the values this
                leaf reads.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.
            value: Literal scalar operand compared cell-by-cell; mutually exclusive with
                ``column``.
            type_insensitive: Conversion mode: ``True`` compares as text byte-exactly,
                ``"numeric"`` compares through the safe numeric cast.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _plan("equal_to", name, column, value, type_insensitive)

    @staticmethod
    def not_equal_to(
        name: str | OperationRef,
        *,
        column: str | OperationRef | None = None,
        value: pa.Scalar | None = None,
        type_insensitive: bool | str = False,
    ) -> Plan:
        """Fails a row when exactly one operand is absent or both are present and
        unequal.

        Native numeric operands may be ``int64``, ``float32``, ``float64``, or supported
        ``decimal128``; Decimal and binary-float types do not meet without conversion.
        ``type_insensitive`` converts both operands at scan time — ``True`` compares
        text byte-exactly and ``"numeric"`` compares through the safe numeric cast.

        Args:
            name: Column name or operation reference (``$id`` string or
                :class:`~core_rs.operations.OperationRef`) producing the values this
                leaf reads.
            column: Right-side operand column compared cell-by-cell — or an operation
                reference where the signature allows one; mutually exclusive with
                ``value``.
            value: Literal scalar operand compared cell-by-cell; mutually exclusive with
                ``column``.
            type_insensitive: Conversion mode: ``True`` compares as text byte-exactly,
                ``"numeric"`` compares through the safe numeric cast.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the operand combination is invalid — exactly one of the
                mutually exclusive operands is required.
        """
        return _plan("not_equal_to", name, column, value, type_insensitive)

    @staticmethod
    def less_than(
        name: str | OperationRef,
        *,
        column: str | OperationRef | None = None,
        value: pa.Scalar | None = None,
        type_insensitive: bool | Literal["numeric"] = False,
    ) -> Plan:
        return _plan("less_than", name, column, value, type_insensitive)

    @staticmethod
    def less_than_or_equal_to(
        name: str | OperationRef,
        *,
        column: str | OperationRef | None = None,
        value: pa.Scalar | None = None,
        type_insensitive: bool | Literal["numeric"] = False,
    ) -> Plan:
        return _plan("less_than_or_equal_to", name, column, value, type_insensitive)

    @staticmethod
    def greater_than(
        name: str | OperationRef,
        *,
        column: str | OperationRef | None = None,
        value: pa.Scalar | None = None,
        type_insensitive: bool | Literal["numeric"] = False,
    ) -> Plan:
        return _plan("greater_than", name, column, value, type_insensitive)

    @staticmethod
    def greater_than_or_equal_to(
        name: str | OperationRef,
        *,
        column: str | OperationRef | None = None,
        value: pa.Scalar | None = None,
        type_insensitive: bool | Literal["numeric"] = False,
    ) -> Plan:
        return _plan("greater_than_or_equal_to", name, column, value, type_insensitive)


class BooleanLogic:
    """Boolean group factories.

    Each method returns a :class:`~core_rs.Plan` without evaluating; an empty group is
    rejected when :meth:`~core_rs.Plan.collect` runs.
    """

    @staticmethod
    def all(children: Iterable[Plan]) -> Plan:
        return _all(list(children))

    @staticmethod
    def any(children: Iterable[Plan]) -> Plan:
        return _any(list(children))

    @staticmethod
    def not_(child: Plan) -> Plan:
        """Complement of ``child`` (named ``not_`` because ``not`` is a Python keyword).

        Args:
            child: Child plan to negate.

        Returns:
            A :class:`~core_rs.Plan` representing the unevaluated check.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _not(child)

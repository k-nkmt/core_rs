"""Declare immutable operation references for code-built rules.

This module mirrors a YAML rule's ``Operations`` block. Each function returns a
:class:`~core_rs.operations.OperationRef` identified by a required ``$id``; constructing
the declaration evaluates nothing. Python validates argument shapes, while the engine
validates declaration semantics and references when the owning rule is evaluated.
Earlier operations must appear before later operations that reference their ids.

``domain`` selects the source dataset, ``filter`` supplies byte-exact row match
conditions, and ``group`` supplies ordered grouping key columns. These declarative
constructors are distinct from :class:`~core_rs.Operations`, whose methods evaluate
standalone aggregations immediately.
"""

from collections.abc import Mapping, Sequence

from ._check import _operation_id, _strings
from ._core_rs import OperationRef
from ._operations import _condition_map, _conditions

__all__ = [
    "OperationRef",
    "record_count",
    "distinct",
    "min_date",
    "max_date",
    "max",
    "min",
    "mean",
    "minus",
    "intersect",
    "dy",
    "study_domains",
    "get_column_order_from_dataset",
    "get_countries",
    "get_codelist_attributes",
    "codelist_terms",
    "codelist_extensible",
    "valid_codelist_dates",
    "dataset_names",
    "extract_metadata",
    "define_variable_metadata",
    "domain_is_custom",
    "related_domain_is_custom",
    "domain_label",
    "standard_domains",
    "expected_variables",
    "required_variables",
    "permissible_variables",
    "variable_names",
    "get_dataset_filtered_variables",
    "get_library_class_domains",
    "get_column_order_from_library",
    "get_model_column_order",
    "get_parent_model_column_order",
    "get_model_filtered_variables",
    "row_codelist_attributes",
    "label_referenced_variable_metadata",
    "referenced_domain_variable_names",
    "global_max_variable_length",
    "global_min_variable_length",
    "max_variable_value_length",
    "projected_value_length_max",
    "define_extended_terms_in_ct",
    "define_extensible_codelists",
    "valid_define_external_dictionary_version",
    "valid_external_dictionary_code",
    "valid_external_dictionary_value",
    "variable_exists",
    "variable_is_null",
    "map",
    "split_by",
    "variable_count",
    "get_external_dictionary_version",
    "get_define_external_dictionary_version",
]


def _group(group: str | Sequence[str] | None) -> list[str] | None:
    if group is None:
        return None
    if isinstance(group, str):
        return [group]
    if isinstance(group, bytes) or not isinstance(group, Sequence):
        raise TypeError(
            f"group must be a sequence of str, got {type(group).__name__}"
        )
    return _strings(group)


def record_count(
    id: str,
    *,
    name: str | None = None,
    domain: str | None = None,
    filter: Mapping[str, str] | None = None,
    group: str | Sequence[str] | None = None,
) -> OperationRef:
    """Declare a ``record_count`` operation.

    ``id`` is the ``$``-prefixed result name. ``name`` only checks that the column
    exists; its null cells still count, and omitting it counts every row. Without
    ``group`` the result is a scalar count for the source table. With ordered grouping
    keys, each row receives the size of its key tuple's group, so every row in a
    duplicated key tuple sees the same count. Null key parts are ordinary components,
    distinct from ``""``. Key columns may be strings or the four numeric types; Decimal
    and binary floating-point keys never compare across datasets. ``domain`` selects the
    source dataset and ``filter`` its rows.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Optional column name checked for existence; its null cells still count.
        domain: Source dataset domain selecting the scanned table.
        filter: Mapping of column names to byte-exact row match strings, combined with
            AND.
        group: Grouping key column name, or an ordered sequence of grouping key column
            names.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._record_count(
        id, name, domain=domain, filter=_conditions(filter), group=_group(group)
    )


def distinct(
    id: str,
    *,
    name: str,
    domain: str | None = None,
    filter: Mapping[str, str] | None = None,
    group: str | Sequence[str] | None = None,
) -> OperationRef:
    """Declare a ``distinct`` operation collecting values from ``name``.

    ``id`` is the ``$``-prefixed result name. Text and the four numeric column types are
    supported. Without ``group`` the result is one set a membership leaf reads through
    ``set_id=``; ``Output Variables`` may project a numeric set as a typed list. With
    ordered grouping keys, each row's key tuple selects the set grouped containment
    leaves test. Exactly one grouping key uses the single-grouping-key contract: an
    explicit ``domain`` is required and nonempty ``filter`` is not supported. With two
    or more keys ``domain`` is optional and ``filter`` — including ``""`` match values —
    follows the other grouped operations. These constraints are validated by Rust at
    rule evaluation, not by this constructor.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Column whose non-null values are collected.
        domain: Source dataset domain selecting the scanned table.
        filter: Mapping of column names to byte-exact row match strings, combined with
            AND.
        group: Grouping key column name, or an ordered sequence of grouping key column
            names.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._distinct(
        id, name, domain=domain, filter=_conditions(filter), group=_group(group)
    )


def min_date(
    id: str,
    *,
    name: str,
    domain: str | None = None,
    filter: Mapping[str, str] | None = None,
    group: str | Sequence[str] | None = None,
) -> OperationRef:
    """Declare a ``min_date`` operation over the date column ``name``.

    ``id`` is the ``$``-prefixed result name a date comparison operand
    (``column="$id"``) or an ``Output Variables`` entry references. The result is the
    earliest complete local calendar date, or ``""`` when no cell qualifies. Without
    ``group`` it is scalar; with ordered grouping keys each row receives its key tuple's
    minimum. Null key parts are ordinary components, distinct from ``""``. ``domain``
    selects the source dataset and ``filter`` its rows.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Date column scanned for the earliest date.
        domain: Source dataset domain selecting the scanned table.
        filter: Mapping of column names to byte-exact row match strings, combined with
            AND.
        group: Grouping key column name, or an ordered sequence of grouping key column
            names.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._min_date(
        id, name, domain=domain, filter=_conditions(filter), group=_group(group)
    )


def max_date(
    id: str,
    *,
    name: str,
    domain: str | None = None,
    filter: Mapping[str, str] | None = None,
    group: str | Sequence[str] | None = None,
) -> OperationRef:
    """Declare a ``max_date`` operation — ``min_date`` with the reversed comparison.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Date column scanned for the latest date.
        domain: Source dataset domain selecting the scanned table.
        filter: Mapping of column names to byte-exact row match strings, combined with
            AND.
        group: Grouping key column name, or an ordered sequence of grouping key column
            names.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._max_date(
        id, name, domain=domain, filter=_conditions(filter), group=_group(group)
    )


def max(
    id: str,
    *,
    name: str | OperationRef,
    domain: str | None = None,
    filter: Mapping[str, str] | None = None,
    group: str | Sequence[str] | None = None,
) -> OperationRef:
    """Declare a ``max`` operation over a column or an earlier count.

    ``id`` is the ``$``-prefixed result name a comparison leaf or an
    ``Output Variables`` entry references. For a column ``name``, each row reports the
    largest value — text compares raw and date text is kept as stored — either for the
    whole source or, with ordered grouping keys, for its key tuple's group. A ``name``
    in ``$id`` string or :class:`~core_rs.operations.OperationRef` form instead
    references an earlier grouped ``record_count`` and reports its largest group count.
    That form has no table source. Rust rejects ``domain``, ``group``, and a nonempty
    ``filter`` when the rule is evaluated. An empty filter mapping is equivalent to
    omitting it.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Column name or earlier operation reference whose values are compared.
        domain: Source dataset domain selecting the scanned table.
        filter: Mapping of column names to byte-exact row match strings, combined with
            AND.
        group: Grouping key column name, or an ordered sequence of grouping key column
            names.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._max(
        id,
        _operation_id(name),
        domain=domain,
        filter=_conditions(filter),
        group=_group(group),
    )


def min(
    id: str,
    *,
    name: str,
    domain: str | None = None,
    filter: Mapping[str, str] | None = None,
    group: str | Sequence[str] | None = None,
) -> OperationRef:
    """Declare a ``min`` operation over an ``int64``/``float64`` column.

    ``id`` is the ``$``-prefixed result name a comparison leaf or an
    ``Output Variables`` entry references. Each row reports the smallest value either
    for the whole source or, with ordered grouping keys, for its key tuple's group. Null
    and NaN never compete; no competing value is a typed null.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Column whose smallest non-null value is computed.
        domain: Source dataset domain selecting the scanned table.
        filter: Mapping of column names to byte-exact row match strings, combined with
            AND.
        group: Grouping key column name, or an ordered sequence of grouping key column
            names.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._min(
        id, name, domain=domain, filter=_conditions(filter), group=_group(group)
    )


def mean(
    id: str,
    *,
    name: str,
    domain: str | None = None,
    filter: Mapping[str, str] | None = None,
) -> OperationRef:
    """Declare a scalar ``mean`` operation over a numeric column.

    ``int64``, ``float32``, and ``float64`` inputs produce ``float64``; supported
    ``decimal128(p, s)`` input produces exact decimal output at scale ``38 - (p - s)``.
    ``id`` is the ``$``-prefixed result name a comparison leaf or an
    ``Output Variables`` entry references. Null and NaN never compete; no competing
    value is a typed null of the result type. Grouped means are outside the adopted
    shape. ``domain`` selects the source dataset and ``filter`` its rows.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Numeric column whose arithmetic mean is computed.
        domain: Source dataset domain selecting the scanned table.
        filter: Mapping of column names to byte-exact row match strings, combined with
            AND.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._mean(id, name, domain=domain, filter=_conditions(filter))


def minus(
    id: str,
    *,
    name: str | Sequence[str] | OperationRef,
    subtract: str | Sequence[str] | OperationRef,
    case_sensitive: bool = True,
) -> OperationRef:
    """Declare a ``minus`` list operation.

    ``id`` is the ``$``-prefixed result name a ``contains``/``non_empty`` list check
    reads through ``set_id=`` or an ``Output Variables`` entry references. ``name`` and
    ``subtract`` are each a literal string sequence (a ``$`` inside a sequence stays
    text) or a ``$id`` string/:class:`~core_rs.operations.OperationRef` naming an
    earlier list-producing operation. ``name`` starts the difference and ``subtract``
    values are removed. ``case_sensitive=False`` folds both sides through Unicode
    uppercase and reports the retained ``name`` values folded. Source inputs do not
    apply.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Left column, literal sequence, or earlier operation reference the
            difference is computed from.
        subtract: Column, literal sequence, or earlier operation reference supplying the
            values to remove or keep.
        case_sensitive: Whether matching compares case-sensitively.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._minus(
        id,
        _operation_id(name),
        _operation_id(subtract),
        case_sensitive=case_sensitive,
    )


def intersect(
    id: str,
    *,
    name: str | Sequence[str] | OperationRef,
    subtract: str | Sequence[str] | OperationRef,
    case_sensitive: bool = True,
) -> OperationRef:
    """Declare an ``intersect`` list operation.

    ``name`` and ``subtract`` take the same operand forms as ``minus``. The result keeps
    the ``name`` values also present in ``subtract``, in ``name``'s first-occurrence
    order. The surviving text is the matched ``subtract`` value's — its fold under
    ``case_sensitive=False`` — and each ``subtract`` value matches once.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Left column, literal sequence, or earlier operation reference the
            intersection is computed from.
        subtract: Column, literal sequence, or earlier operation reference supplying the
            values to remove or keep.
        case_sensitive: Whether matching compares case-sensitively.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._intersect(
        id,
        _operation_id(name),
        _operation_id(subtract),
        case_sensitive=case_sensitive,
    )


def dy(id: str, *, name: str) -> OperationRef:
    """Declare a ``dy`` study-day difference operation.

    ``id`` is the ``$``-prefixed result name a comparison leaf ``value`` or an
    ``Output Variables`` entry references. ``name`` is the target date column whose
    joined difference from the matched dataset's ``RFSTDTC`` each pair reports: an
    integer, or ``None`` when either side is absent or fails strict validation. This
    form is adopted only beside a Basic ``Match Datasets`` pairing under record
    sensitivity; source inputs do not apply.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Target date column or operation reference; the reference date comes from
            rule context.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._dy(id, name)


def study_domains(id: str) -> OperationRef:
    """Declare a ``study_domains`` operation — the submitted datasets' unique domains in
    submission order.

    A ``does_not_contain`` list check may read the result through ``set_id=``, or an
    ``Output Variables`` entry may project it as a ``list[str]``.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._study_domains(id)


def get_column_order_from_dataset(id: str) -> OperationRef:
    """Declare a ``get_column_order_from_dataset`` operation — the evaluated dataset's
    declared column names, uppercased in schema order.

    A missing submission schema reports ``missing_schema`` at evaluation.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._get_column_order_from_dataset(id)


def get_countries(id: str, *, codelist: str | None = None) -> OperationRef:
    """Declare a ``get_countries`` operation.

    The result is the sorted ``alpha_3`` codes of the selected bundled codelist:
    ``"ISO 3166"``, ``"GENC"``, or the combined list when ``codelist`` is ``None`` or
    another value. There is no attribute-name selector; the operation always exposes
    ``alpha_3``.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        codelist: Codelist submission value or name selecting the list.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._get_countries(id, codelist=codelist)


def get_codelist_attributes(
    id: str,
    *,
    ct_attribute: str,
    ct_conditions: Sequence[Mapping[str, str | None]] = (),
) -> OperationRef:
    """Declare a ``get_codelist_attributes`` operation.

    ``id`` is the ``$``-prefixed result name a membership leaf reads through ``set_id=``
    or an ``Output Variables`` entry projects as a ``list[str]``. ``ct_attribute`` is
    ``"Term Signification"``, ``"Term CCODE"``, or ``"Codelist Code"``.
    ``ct_conditions`` is a sequence of key/value mappings ANDed per codelist, with the
    same keys as the direct :meth:`~core_rs.Operations.get_codelist_attributes` API; a
    ``None`` value selects a missing key. Attribute and condition names parse natively.
    The CT package selection is supplied by the evaluation's
    :class:`~core_rs.ReferenceData`, not by this declaration.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        ct_attribute: Codelist attribute to read or match.
        ct_conditions: Attribute conditions a codelist must satisfy, combined with AND.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._get_codelist_attributes(
        id,
        ct_attribute,
        [
            pair
            for condition in ct_conditions
            for pair in _condition_map(condition)
        ],
    )


def valid_codelist_dates(
    id: str, *, ct_package_types: Sequence[str] | None = None
) -> OperationRef:
    """Declare a ``valid_codelist_dates`` operation.

    The result is the sorted published dates in the CT package-id catalog, restricted to
    ``ct_package_types``; ``None`` derives the family from the Library IG product and an
    empty sequence yields an empty result. The catalog is a
    :class:`~core_rs.ReferenceData` input.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        ct_package_types: CT package families to select; ``[]`` selects nothing.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._valid_codelist_dates(
        id,
        ct_package_types=(
            _strings(ct_package_types) if ct_package_types is not None else None
        ),
    )


def codelist_terms(
    id: str,
    *,
    codelists: Sequence[str],
    level: str,
    returntype: str,
    ct_package: str | None = None,
) -> OperationRef:
    """Declare a ``codelist_terms`` operation.

    ``id`` is the ``$``-prefixed result name a membership leaf reads or an
    ``Output Variables`` entry projects as a ``list[str]``. ``codelists`` is the
    nonempty sequence of codelist submission values, matched ASCII case-insensitively
    inside the one fixed package; the result keeps the request order, each list's
    declaration order, and duplicate values. ``level`` is ``"codelist"`` or ``"term"``
    and ``returntype`` is ``"code"`` or ``"value"``. ``ct_package`` fixes the package id
    — omitting it requires the evaluation to provide exactly one CT package.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        codelists: Codelist submission values to select.
        level: Hierarchy level selecting terms or codelists.
        returntype: Result value type selecting which codelist field is returned.
        ct_package: Explicit CT package version fixing the lookup.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._codelist_terms(
        id, _strings(codelists), level, returntype, ct_package=ct_package
    )


def codelist_extensible(
    id: str, *, codelist: str, ct_package: str | None = None
) -> OperationRef:
    """Declare a ``codelist_extensible`` operation.

    ``id`` is the ``$``-prefixed result name a Boolean equality leaf or an
    ``Output Variables`` entry reads. ``codelist`` is the codelist submission value
    matched byte-for-byte inside the one fixed package; the result is
    ``True``/``False``, or null when the list's ``extensible`` attribute is absent.
    ``ct_package`` fixes the package id — omitting it requires the evaluation to provide
    exactly one CT package.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        codelist: Codelist submission value or name selecting the list.
        ct_package: Explicit CT package version fixing the lookup.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._codelist_extensible(id, codelist, ct_package=ct_package)


def dataset_names(id: str) -> OperationRef:
    """Declare a ``dataset_names`` operation — the ordered list of submitted dataset
    names.

    A Dataset Metadata Check reads it through a case-insensitive ``prefix``/``suffix``
    membership leaf or carries it onto findings as a ``list[str]`` output.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._dataset_names(id)


def extract_metadata(id: str, *, name: str) -> OperationRef:
    """Declare an ``extract_metadata`` operation.

    ``name`` is ``"dataset_name"`` for scalar text read by a
    ``does_not_equal_string_part`` leaf through ``metadata_id=`` or carried as an
    output, or ``"dataset_size"`` for the integer byte count read like a scalar count.
    Source inputs do not apply.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Metadata attribute name: ``"dataset_name"`` or ``"dataset_size"``.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._extract_metadata(id, name)


def define_variable_metadata(
    id: str, *, name: str, attribute_name: str
) -> OperationRef:
    """Declare a ``define_variable_metadata`` operation.

    ``name`` is the canonical or ``--``-prefixed Define variable and ``attribute_name``
    one of ``"define_variable_name"``, ``"define_variable_label"``,
    ``"define_variable_origin_type"``, ``"define_variable_is_collected"``, or
    ``"define_variable_ccode"``. The collected attribute binds a comparison leaf's
    ``$id`` — for example ``equal_to`` against ``"True"``/``"False"`` text — or an
    output; the text attributes are outputs only. This form is adopted only in a Value
    Check against Define XML Variable.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Variable name matched by exact ``ItemDef.Name``.
        attribute_name: Attribute to read — one of the adopted ``define_variable_*`` or
            variable metadata names.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._define_variable_metadata(
        id, name=name, attribute_name=attribute_name
    )


def domain_is_custom(id: str) -> OperationRef:
    """Declare a ``domain_is_custom`` Boolean operation.

    The operation resolves the target domain against the loaded CDISC Library and
    returns whether that domain is custom.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._domain_is_custom(id)


def domain_label(id: str) -> OperationRef:
    """Declare a ``domain_label`` operation — the target domain's CDISC Library IG label
    as nullable text.

    Source inputs do not apply.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._domain_label(id)


def standard_domains(id: str, *, domain_class: str | None = None) -> OperationRef:
    """Declare a ``standard_domains`` operation, optionally restricted to one Library
    class.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        domain_class: Library class name filtering the domains, matched exactly.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._standard_domains(id, domain_class=domain_class)


def expected_variables(id: str) -> OperationRef:
    """Declare an ``expected_variables`` Library operation for the target domain and
    class.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._expected_variables(id)


def required_variables(id: str) -> OperationRef:
    """Declare a ``required_variables`` Library operation for the target domain and
    class.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._required_variables(id)


def permissible_variables(id: str) -> OperationRef:
    """Declare a ``permissible_variables`` Library operation for the target domain and
    class.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._permissible_variables(id)


def get_column_order_from_library(id: str) -> OperationRef:
    """Declare a ``get_column_order_from_library`` operation.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._get_column_order_from_library(id)


def get_model_column_order(id: str) -> OperationRef:
    """Declare a ``get_model_column_order`` operation.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._get_model_column_order(id)


def get_parent_model_column_order(id: str) -> OperationRef:
    """Declare a ``get_parent_model_column_order`` operation.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._get_parent_model_column_order(id)


def related_domain_is_custom(id: str) -> OperationRef:
    """Declare a ``related_domain_is_custom`` operation over the target entry's explicit
    parent domain.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._related_domain_is_custom(id)


def get_library_class_domains(id: str, *, domain_class=None) -> OperationRef:
    """Declare a ``get_library_class_domains`` operation using exact Library class-name
    matching.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        domain_class: Library class name filtering the domains, matched exactly.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._get_library_class_domains(id, domain_class=domain_class)


def variable_names(id: str) -> OperationRef:
    """Declare a ``variable_names`` operation listing variables declared across the
    target Library IG, in Library order.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._variable_names(id)


def get_dataset_filtered_variables(id: str, *, key_value: str) -> OperationRef:
    """Declare a ``get_dataset_filtered_variables`` operation filtered by the fixed
    Library ``role`` key and intersected with the target dataset schema in Library
    order.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        key_value: ``role`` attribute value a Library variable must carry to be
            selected.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._get_dataset_filtered_variables(id, key_value)


def get_model_filtered_variables(id: str, *, key_value: str) -> OperationRef:
    """Declare a ``get_model_filtered_variables`` operation filtered by the fixed
    Library ``role`` key.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        key_value: ``role`` attribute value a Library variable must carry to be
            selected.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._get_model_filtered_variables(id, key_value)


def row_codelist_attributes(
    id: str,
    *,
    ct_attribute: str,
    ct_conditions: Sequence[Mapping[str, str | None]] = (),
    version_column: str,
    ct_packages: Sequence[str] | None = None,
) -> OperationRef:
    """Declare a row-keyed ``get_codelist_attributes`` operation.

    Each cell of ``version_column`` selects the CT package whose attribute list that
    row's membership leaf reads. ``ct_packages`` supplies the operation-local fallback
    selection used for null, empty, or unregistered version cells. Attribute, condition,
    and package names parse natively.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        ct_attribute: Codelist attribute to read or match.
        ct_conditions: Attribute conditions a codelist must satisfy, combined with AND.
        version_column: Column carrying per-row CT package versions.
        ct_packages: CT package versions available to row-keyed lookup.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._row_codelist_attributes(
        id,
        ct_attribute,
        [pair for condition in ct_conditions for pair in _condition_map(condition)],
        version_column,
        ct_packages=(list(ct_packages) if ct_packages is not None else None),
    )


def label_referenced_variable_metadata(
    id: str, *, name: str, attribute_name: str = "role"
) -> OperationRef:
    """Declare a ``label_referenced_variable_metadata`` row-keyed Library operation.

    ``attribute_name`` is ``"role"`` or ``"name"``.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Column whose per-row label cells select the IG variables.
        attribute_name: Attribute to read — one of the adopted ``define_variable_*`` or
            variable metadata names.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._label_referenced_variable_metadata(id, name, attribute_name)


def referenced_domain_variable_names(
    id: str, *, name: str, domain: str
) -> OperationRef:
    """Declare a ``referenced_domain_variable_names`` row-keyed operation for a Child
    match.

    ``domain`` is the declared child selector.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Column whose per-row cells name the child dataset to inspect.
        domain: Parent domain whose relationship selects the child dataset.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._referenced_domain_variable_names_operation(id, name, domain)


def global_max_variable_length(id: str) -> OperationRef:
    """Declare a ``global_max_variable_length`` operation.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._global_max_variable_length_operation(id)


def global_min_variable_length(id: str) -> OperationRef:
    """Declare a ``global_min_variable_length`` operation.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._global_min_variable_length_operation(id)


def max_variable_value_length(id: str) -> OperationRef:
    """Declare a ``max_variable_value_length`` operation.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._max_variable_value_length_operation(id)


def projected_value_length_max(id: str) -> OperationRef:
    """Declare the fixed projected per-variable measured maximum value length operation
    used by Value Check with Variable Metadata rules.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._projected_value_length_max(id)


def valid_define_external_dictionary_version(
    id: str, *, external_dictionary_type: str
) -> OperationRef:
    """Declare a Boolean operation comparing the Define-declared and loaded versions of
    ``external_dictionary_type`` byte-for-byte.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        external_dictionary_type: External dictionary type or family to read.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._valid_define_external_dictionary_version_operation(
        id, external_dictionary_type
    )


def valid_external_dictionary_code(
    id: str,
    *,
    name: str,
    external_dictionary_type: str,
    dictionary_term_type: "str | None" = None,
    case_sensitive: bool = True,
) -> OperationRef:
    """Declare a ``valid_external_dictionary_code`` operation.

    ``name`` is the physical input column. Each original row reports whether its cell
    matches a code of the ``external_dictionary_type`` dictionary supplied at
    evaluation; null, empty, and unmatched cells are ``false``. MedDRA requires
    ``dictionary_term_type`` in ``LLT``/``PT``/``HLT``/``HLGT``/``SOC``; every other
    family takes none. ``case_sensitive=False`` Unicode-lowercases both sides of the
    comparison. Adopted in a Match-less Record Data rule; a Boolean equality leaf or an
    output references the result by ``id``.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Column whose cells are validated against dictionary codes.
        external_dictionary_type: External dictionary type or family to read.
        dictionary_term_type: Dictionary term type restricting the lookup.
        case_sensitive: Whether matching compares case-sensitively.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._valid_external_dictionary_code_operation(
        id,
        name=name,
        external_dictionary_type=external_dictionary_type,
        dictionary_term_type=dictionary_term_type,
        case_sensitive=case_sensitive,
    )


def valid_external_dictionary_value(
    id: str,
    *,
    name: str,
    external_dictionary_type: str,
    dictionary_term_type: "str | None" = None,
    case_sensitive: bool = True,
) -> OperationRef:
    """Declare a ``valid_external_dictionary_value`` operation — the term lookup sharing
    ``valid_external_dictionary_code``'s contract.

    LOINC has no adopted term lookup.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Column whose cells are validated against dictionary terms.
        external_dictionary_type: External dictionary type or family to read.
        dictionary_term_type: Dictionary term type restricting the lookup.
        case_sensitive: Whether matching compares case-sensitively.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._valid_external_dictionary_value_operation(
        id,
        name=name,
        external_dictionary_type=external_dictionary_type,
        dictionary_term_type=dictionary_term_type,
        case_sensitive=case_sensitive,
    )


def define_extensible_codelists(
    id: str, *, codelists: Sequence[str]
) -> OperationRef:
    """Declare a ``define_extensible_codelists`` operation.

    ``id`` is the ``$``-prefixed result name a membership leaf or an
    ``Output Variables`` entry projects as a ``list[str]``. ``codelists`` is the
    nonempty sequence of Define codelist names matched ASCII case-insensitively; a sole
    ``["ALL"]`` selects every eligible list in document order.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        codelists: Codelist submission values to select.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._define_extensible_codelists_operation(
        id, _strings(codelists)
    )


def define_extended_terms_in_ct(id: str, *, case_sensitive: bool = True) -> OperationRef:
    """Declare a ``define_extended_terms_in_ct`` operation.

    With ``case_sensitive=False`` term comparison folds Unicode case.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        case_sensitive: Whether matching compares case-sensitively.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._define_extended_terms_in_ct_operation(
        id, case_sensitive=case_sensitive
    )


def variable_exists(
    id: str, *, name: str, domain: str | None = None
) -> OperationRef:
    """Declare a ``variable_exists`` operation.

    ``name`` is the canonical or ``--``-prefixed variable whose schema presence the
    Boolean result carries. ``domain`` selects an explicit source dataset; the evaluated
    dataset is the default. This form is adopted only in a Domain Presence Check, where
    a :meth:`~core_rs.DomainCondition.operation_equals` leaf and an output bind it.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Variable name checked for presence in the dataset schema.
        domain: Source dataset domain selecting the scanned table.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._variable_exists(id, name, domain=domain)


def variable_is_null(
    id: str, *, name: str, domain: str | None = None
) -> OperationRef:
    """Declare a ``variable_is_null`` operation.

    The Boolean scalar is true when the selected source table has no such column, no
    rows, or only missing cells. ``domain`` selects an explicit source dataset; the
    evaluated dataset is the default.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Variable name whose cells are inspected for missing values.
        domain: Source dataset domain selecting the scanned table.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._variable_is_null(id, name, domain=domain)


def map(id: str, *, map: Sequence[Mapping[str, str]]) -> OperationRef:
    """Declare a ``map`` operation.

    ``map`` is the nonempty lookup: each mapping carries column-name keys with their
    exact-match string values plus the required ``output`` text. A single item holding
    only ``output`` is a constant assignment; otherwise every item shares one nonempty
    key column set and duplicate key conditions are a definition error. Each original
    row receives the matching item's output — a typed null when a key cell is null or no
    item matches. Adopted in a Match-less Record Data rule; a string comparison leaf or
    an output references the result by ``id``.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        map: Ordered lookup rows mapping input values to outputs.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    entries = []
    for item in map:
        if not isinstance(item, Mapping):
            raise TypeError(
                f"a map item must be a mapping, got {type(item).__name__}"
            )
        entries.append(dict(item))
    return OperationRef._map(id, entries)


def split_by(id: str, *, name: str, delimiter: str) -> OperationRef:
    """Declare a ``split_by`` operation.

    ``name`` is the physical input string column and ``delimiter`` a nonempty literal
    matched byte-exactly — never as a regular expression, including when it contains
    multiple characters. Each original row receives one list in row order; split order,
    duplicates, and empty elements are preserved, an empty input is ``[""]``, and an
    input null is an outer null list. Adopted in a Match-less Record Data rule. A
    case-sensitive ``is_not_contained_by`` leaf with ``value`` equal to ``id`` tests the
    scalar cell against the same row's list, and an output preserves the distinction
    between a null list and a list.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Column whose cells are split per row.
        delimiter: Delimiter string each cell is split on.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    if not isinstance(delimiter, str):
        raise TypeError(
            f"delimiter must be str, got {type(delimiter).__name__}"
        )
    return OperationRef._split_by(id, name=name, delimiter=delimiter)


def variable_count(id: str, *, name: str) -> OperationRef:
    """Declare a ``variable_count`` operation.

    ``name`` is the canonical or ``--``-prefixed variable whose declaration count across
    the submission's schemas the integer result carries. An integer comparison leaf and
    an output bind it in a Record Data rule at dataset sensitivity. Source inputs do not
    apply.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        name: Variable name counted across the submitted dataset schemas.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._variable_count(id, name)


def get_external_dictionary_version(
    id: str, *, external_dictionary_type: str
) -> OperationRef:
    """Declare a ``get_external_dictionary_version`` operation.

    ``external_dictionary_type`` names the registered dictionary family — ``"unii"``,
    ``"medrt"``, ``"snomed"``, ``"meddra"``, ``"whodrug"``, or ``"loinc"``, any ASCII
    case — whose loaded distribution version the result carries. The dictionary is
    resolved once per rule from :class:`~core_rs.ReferenceData` before table loading; a
    missing dictionary or version reports an incomplete result with
    ``missing_reference``. This form is adopted only in a Record Data rule at record
    sensitivity.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        external_dictionary_type: External dictionary type or family to read.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._get_external_dictionary_version(
        id, external_dictionary_type=external_dictionary_type
    )


def get_define_external_dictionary_version(
    id: str, *, external_dictionary_type: str
) -> OperationRef:
    """Declare a ``get_define_external_dictionary_version`` operation — the declared
    Define-XML ``ExternalCodeList`` ``Version`` counterpart of
    ``get_external_dictionary_version``, read from the parsed Define-XML in
    :class:`~core_rs.ReferenceData` with the same family names, context, and error
    contract.

    Args:
        id: ``$``-prefixed result identifier referenced by checks or output variables.
        external_dictionary_type: External dictionary type or family to read.

    Returns:
        A :class:`~core_rs.operations.OperationRef` declaration. Construction evaluates
        nothing.

    Raises:
        TypeError: If a Python argument has an unsupported type.
    """
    return OperationRef._get_define_external_dictionary_version(
        id, external_dictionary_type=external_dictionary_type
    )

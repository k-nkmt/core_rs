"""Evaluate standalone aggregations and metadata queries over Arrow tables.

:class:`~core_rs.Operations` runs the same aggregations available to rule operation
blocks directly against explicit Python inputs — a ``pyarrow.Table`` or
:class:`~core_rs.DomainTable` — without a rule definition or ``$id`` indirection.
Table-reading operations bind referenced columns before scanning rows, so typed
zero-row tables still report missing or mistyped columns. A ``filter`` is a mapping of
column names to byte-exact match strings combined with AND; null cells never match.
List operations such as ``minus`` and ``intersect`` read no table.
"""

from collections.abc import Iterable, Mapping, Sequence
from decimal import Decimal
from typing import TYPE_CHECKING

import pyarrow as pa

from ._check import _strings
from ._core_rs import (
    CtMetadata,
    DefineMetadata,
    ExternalDictionary,
    LibraryMetadata,
    _codelist_attributes,
    _codelist_extensible,
    _codelist_terms,
    _define_extended_terms_in_ct,
    _define_extensible_codelists,
    _valid_define_external_dictionary_version,
    _valid_external_dictionary_code,
    _valid_external_dictionary_value,
    _count,
    _dataset_names,
    _define_variable_metadata,
    _distinct,
    _dy,
    _extract_metadata,
    _get_column_order_from_dataset,
    _get_countries,
    _get_define_external_dictionary_version,
    _get_external_dictionary_version,
    _global_max_variable_length,
    _global_min_variable_length,
    _grouped_distinct,
    _grouped_distinct_by,
    _grouped_max_by,
    _grouped_max_date_by,
    _grouped_min_by,
    _grouped_min_date_by,
    _grouped_record_count_by,
    _intersect,
    _library_domain,
    _library_list,
    _max,
    _max_date,
    _max_variable_value_length,
    _map,
    _split_by,
    _get_dataset_filtered_variables,
    _related_domain_is_custom,
    _mean,
    _min,
    _min_date,
    _minus,
    _study_domains,
    _referenced_domain_variable_names,
    _valid_codelist_dates,
    _variable_count,
    _variable_exists,
    _variable_is_null,
)

if TYPE_CHECKING:
    from . import DomainTable

__all__ = ["Operations"]


def _schema_attribute(schema_metadata: "dict | None", key: bytes) -> "str | None":
    """One recognized Arrow schema metadata attribute — ``None`` when absent or not
    valid UTF-8; an undecodable value is simply unavailable, and only the evaluation
    itself decides whether the attribute was required.
    """
    raw = (schema_metadata or {}).get(key)
    if raw is None:
        return None
    try:
        return raw.decode("utf-8")
    except UnicodeDecodeError:
        return None


def _metadata_schema(schema: pa.Schema) -> pa.Schema:
    """The metadata-only schema view the engine's metadata rules read: field
    names/types/nullability pass through unchanged with only each field's valid UTF-8
    ``label`` kept, and top-level metadata keeps ``name``, ``file_size``,
    ``itemGroupOID``, ``dataset_kind``, ``parent_domain``, ``subclass``, and
    ``data_structure`` only — an invalid
    ``file_size``, ``itemGroupOID``, or ``dataset_kind`` survives as ``b""`` so Rust
    reports invalid rather than missing, while an invalid ``name``,
    ``parent_domain``, or ``label`` is simply unavailable. No record batches are
    involved.
    """
    fields = []
    for field in schema:
        label = _schema_attribute(field.metadata, b"label")
        if label is None:
            fields.append(field.remove_metadata())
        else:
            fields.append(
                field.remove_metadata().with_metadata({b"label": label})
            )
    raw_metadata = schema.metadata or {}
    metadata = {}
    name = _schema_attribute(raw_metadata, b"name")
    if name is not None:
        metadata[b"name"] = name
    raw_size = raw_metadata.get(b"file_size")
    if raw_size is not None:
        size = _schema_attribute(raw_metadata, b"file_size")
        metadata[b"file_size"] = size if size is not None else b""
    raw_oid = raw_metadata.get(b"itemGroupOID")
    if raw_oid is not None:
        oid = _schema_attribute(raw_metadata, b"itemGroupOID")
        metadata[b"itemGroupOID"] = oid if oid is not None else b""
    raw_kind = raw_metadata.get(b"dataset_kind")
    if raw_kind is not None:
        kind = _schema_attribute(raw_metadata, b"dataset_kind")
        metadata[b"dataset_kind"] = kind if kind is not None else b""
    parent = _schema_attribute(raw_metadata, b"parent_domain")
    if parent is not None:
        metadata[b"parent_domain"] = parent
    subclass = _schema_attribute(raw_metadata, b"subclass")
    if subclass is not None:
        metadata[b"subclass"] = subclass
    data_structure = _schema_attribute(raw_metadata, b"data_structure")
    if data_structure is not None:
        metadata[b"data_structure"] = data_structure
    return pa.schema(fields, metadata=metadata)


def _null_typed_schema(schema: pa.Schema) -> pa.Schema:
    """Fallback for a dtype the C schema conversion cannot represent (e.g.
    ``list_view``): every field's name, order, nullability, and already-sanitized
    ``label`` metadata survive with the type reported as null. These types never feed
    a projection — a table check cannot load an unrepresentable dtype anyway, so only
    the field-list pledge comparison sees them.
    """
    return pa.schema(
        [
            pa.field(
                field.name,
                pa.null(),
                nullable=field.nullable,
                metadata=field.metadata,
            )
            for field in schema
        ],
        metadata=schema.metadata,
    )


def _conditions(filter: "Mapping[str, str] | None") -> list[tuple[str, str]]:
    if filter is None:
        return []
    if not isinstance(filter, Mapping):
        raise TypeError(
            f"filter must be a mapping of str to str, got {type(filter).__name__}"
        )
    conditions = []
    for key, value in filter.items():
        if not isinstance(key, str) or not isinstance(value, str):
            raise TypeError("filter keys and values must be str")
        conditions.append((key, value))
    return conditions


def _optional_strings(values: "Iterable[str | None]") -> "list[str | None]":
    """The iterable as a list of ``str``/``None`` items after type validation — the form
    the list operations accept per entry, where ``None`` is a missing item that never
    matches.
    """
    if isinstance(values, (str, bytes)) or not isinstance(values, Iterable):
        raise TypeError(
            f"values must be a sequence of str or None, got {type(values).__name__}"
        )
    items = list(values)
    for item in items:
        if item is not None and not isinstance(item, str):
            raise TypeError(
                f"values entries must be str or None, got {type(item).__name__}"
            )
    return items


def _unwrap_table(table, *, subject: str = "table") -> pa.Table:
    """The physical Arrow table behind a ``pyarrow.Table`` or `DomainTable`."""
    if isinstance(table, pa.Table):
        return table
    from . import DomainTable

    if isinstance(table, DomainTable):
        return table.table
    raise TypeError(
        f"{subject} must be a pyarrow.Table or DomainTable, got {type(table).__name__}"
    )


class Operations:
    """Standalone aggregation over one ``pyarrow.Table`` or
    :class:`~core_rs.DomainTable`, plus the ``minus``/``intersect`` list operations
    over plain string sequences and the bundled ``get_countries`` codelist.

    All referenced columns — the counted or collected ``name``, the ``group`` key, and
    every ``filter`` column — must exist, and except the counted ``name`` (any declared
    type, nulls still counted) must be ``string``/``large_string``. A malformed
    ``filter``, a missing column, or an incompatible dtype raises ``ValueError``; wrong
    Python argument types raise ``TypeError``. ``record_count`` filter values must be
    non-empty; ``distinct`` also accepts ``""`` as an ordinary match value. ``minus``
    and ``intersect`` take two sequences of ``str`` — the left list and the values to
    remove from or keep of it — and ``get_countries`` takes only an optional codelist
    name; none needs a table at all.
    """

    @staticmethod
    def record_count(
        table: "pa.Table | DomainTable",
        *,
        name: str | None = None,
        filter: "Mapping[str, str] | None" = None,
    ) -> int:
        """The number of physical rows matching ``filter``.

        ``name``, when given, must resolve to a column of any declared type and its null
        cells still count. A typed zero-row table returns 0. With no ``name`` or
        ``filter``, a table with no columns still counts all its rows.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Optional column name checked for existence; its null cells still
                count.
            filter: Mapping of column names to byte-exact row match strings, combined
                with AND.

        Returns:
            The matching row count as ``int``; a typed zero-row table returns ``0``.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a referenced column is missing, a declared dtype is
                unsupported, or ``filter`` is malformed.
        """
        return _count(table, name, None, _conditions(filter))

    @staticmethod
    def distinct(
        table: "pa.Table | DomainTable",
        *, name: str, filter: "Mapping[str, str] | None" = None
    ) -> list[str] | list[int] | list[float] | list[Decimal]:
        """The deduplicated non-null values of ``name`` over matching rows —
        ``string``/``large_string`` sources sort byte-wise with case, whitespace, and
        ``""`` preserved verbatim, ``int64``, ``float32``, ``float64``, and supported
        ``decimal128`` sources sort numerically with ``NaN`` dropped like a null and
        ``-0.0`` normalized to ``0.0``.

        Decimal results are exact ``decimal.Decimal`` values in the source scale. ``""``
        is also an ordinary ``filter`` value here: it matches empty cells, never nulls.
        Text results can be passed to a fixed-list membership leaf; a numeric result
        feeds :meth:`~core_rs.Operator.is_contained_by` or ``is_not_contained_by``
        through ``numeric=True``, or an operation ID referenced from a case-sensitive
        whole-cell membership leaf inside a rule.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Column whose non-null values are collected.
            filter: Mapping of column names to byte-exact row match strings, combined
                with AND.

        Returns:
            The sorted distinct non-null values of ``name`` as a typed list.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a referenced column is missing, a declared dtype is
                unsupported, or ``filter`` is malformed.
        """
        return _distinct(table, name, _conditions(filter))

    @staticmethod
    def grouped_distinct(
        table: "pa.Table | DomainTable", *, name: str, group: str
    ) -> dict[str, list[str]]:
        """The sorted distinct non-null values of ``name`` per non-null value of the
        ``group`` column — both must be ``string``/``large_string`` — as a dict keyed
        by every key observed with at least one non-null value.

        Case, whitespace, and ``""`` are preserved verbatim in the values; ``""`` is an
        ordinary group key and a null key never forms a group, so a key seen only with
        null values, or never observed, is absent — ``groups.get(key, [])`` answers with
        the empty list. The key enumeration order is not contractual.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Column whose non-null values are collected per group.
            group: Single grouping key column name; passing a sequence raises
                ``TypeError``.

        Returns:
            Mapping of each observed ``group`` value to its sorted distinct non-null
            values of ``name``.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a referenced column is missing, a declared dtype is
                unsupported, or ``filter`` is malformed.
        """
        if not isinstance(group, str):
            raise TypeError(f"group must be str, got {type(group).__name__}")
        return _grouped_distinct(table, name, group)

    @staticmethod
    def grouped_record_count(
        table: "pa.Table | DomainTable",
        *,
        group: str,
        name: str | None = None,
        filter: "Mapping[str, str] | None" = None,
    ) -> "dict[str | None, int]":
        """The matching-row count per value of the ``string``/ ``large_string``
        ``group`` column, as a dict keyed by every observed key.

        Null group keys form one group under the ``None`` key; ``""`` is an ordinary
        key; ``name`` only checks existence. ``counts.get(key, 0)`` answers for keys the
        table never produced. The key enumeration order is not contractual.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            group: Single grouping key column name; passing a sequence raises
                ``TypeError``.
            name: Optional column name checked for existence; its null cells still
                count.
            filter: Mapping of column names to byte-exact row match strings, combined
                with AND.

        Returns:
            Mapping of each observed ``group`` value to its matching row count.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a referenced column is missing, a declared dtype is
                unsupported, or ``filter`` is malformed.
        """
        if not isinstance(group, str):
            raise TypeError(f"group must be str, got {type(group).__name__}")
        return _count(table, name, group, _conditions(filter))

    @staticmethod
    def dataset_names(tables: "Sequence[pa.Table | DomainTable]") -> list[str]:
        """The distinct ASCII-uppercased ``name`` schema metadata attributes across the
        submitted tables, in first-occurrence order — reads schema metadata only,
        never table rows.

        A missing or undecodable ``name`` makes that entry's name unavailable and raises
        ``ValueError``.

        Args:
            tables: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                objects in submission order.

        Returns:
            The distinct uppercased dataset names in first-occurrence order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a schema metadata attribute is malformed.
        """
        if isinstance(tables, (str, bytes)) or not isinstance(tables, Sequence):
            raise TypeError(
                f"tables must be a sequence of pyarrow.Table or DomainTable, "
                f"got {type(tables).__name__}"
            )
        names = []
        for table in tables:
            table = _unwrap_table(table, subject="tables entries")
            names.append(_schema_attribute(table.schema.metadata, b"name"))
        return list(_dataset_names(names))

    @staticmethod
    def variable_exists(table: "pa.Table | DomainTable", *, name: str) -> bool:
        """Whether the table's schema declares a field named ``name`` — a
        ``--``-prefixed name expands against the ``domain`` schema attribute, and
        every other form compares byte-exactly.

        Reads schema metadata only, so a typed zero-row table still reports presence; a
        missing ``domain`` on a ``--`` name raises ``ValueError``.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Variable name to look up; a ``--``-prefixed name expands against the
                table's ``domain`` attribute.

        Returns:
            ``True`` when the schema declares ``name``.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a ``--``-prefixed name has no table ``domain`` attribute.
        """
        table = _unwrap_table(table)
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return _variable_exists(
            _metadata_schema(table.schema),
            _schema_attribute(table.schema.metadata, b"domain"),
            name,
        )

    @staticmethod
    def variable_is_null(table: "pa.Table | DomainTable", *, name: str) -> bool:
        """Whether every cell of ``name`` is missing.

        A missing column, zero rows, nulls, NaN, empty text, and ASCII-whitespace-only
        text count as missing; zero, false, and other text do not. A ``--``-prefixed
        name expands against the ``domain`` schema attribute.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Variable name whose cells are inspected; a ``--``-prefixed name
                expands against the table's ``domain`` attribute.

        Returns:
            ``True`` when every cell of ``name`` is missing.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a ``--``-prefixed name has no table ``domain`` attribute.
        """
        table = _unwrap_table(table)
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        if name.startswith("--"):
            domain = _schema_attribute(table.schema.metadata, b"domain")
            if domain is None:
                raise ValueError("a -- prefixed name requires a table domain attribute")
            name = domain + name[2:]
        return _variable_is_null(table, name)

    @staticmethod
    def variable_count(
        tables: "Sequence[pa.Table | DomainTable]", *, name: str, target_domain=None
    ) -> int:
        """The number of submitted tables whose schema declares ``name`` — each table
        counts at most once and schema metadata is all that is read.

        A ``--``-prefixed ``name`` is a wildcard over ``<physical name><suffix>``
        matched per table against its ASCII-uppercased ``name`` schema attribute;
        otherwise a ``name`` carrying the nonempty ``target_domain`` as an
        ASCII-case-insensitive prefix strips to the same suffix wildcard, and every
        other ``name`` compares byte-exactly. A missing ``name`` schema attribute on the
        wildcard form, or a missing field list, raises ``ValueError``.

        Args:
            tables: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                objects in submission order.
            name: Variable name counted across the submitted table schemas.
            target_domain: Domain whose variables are counted or selected.

        Returns:
            The number of submitted tables declaring ``name``, each counted at most
            once.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the wildcard form or a table's field list is malformed.
        """
        if isinstance(tables, (str, bytes)) or not isinstance(tables, Sequence):
            raise TypeError(
                f"tables must be a sequence of pyarrow.Table or DomainTable, "
                f"got {type(tables).__name__}"
            )
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        if target_domain is not None and not isinstance(target_domain, str):
            raise TypeError(
                f"target_domain must be str or None, got {type(target_domain).__name__}"
            )
        entries = []
        for index, table in enumerate(tables):
            table = _unwrap_table(table, subject="tables entries")
            metadata = table.schema.metadata
            entries.append(
                (
                    str(index),
                    _schema_attribute(metadata, b"name"),
                    _schema_attribute(metadata, b"domain"),
                    _schema_attribute(metadata, b"dataset_class"),
                    _schema_attribute(metadata, b"file_name"),
                    _metadata_schema(table.schema),
                )
            )
        return _variable_count(entries, target_domain, name)

    @staticmethod
    def study_domains(tables: "Sequence[pa.Table | DomainTable]") -> list[str]:
        """The submitted tables' ``domain`` schema metadata attributes in
        first-appearance order — reads schema metadata only, never table rows.

        A missing or undecodable ``domain`` raises ``ValueError``; an explicitly empty
        domain is an ordinary listed value. A table whose ``dataset_kind`` metadata
        declares a derived kind resolves its ``parent_domain`` instead.

        Args:
            tables: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                objects in submission order.

        Returns:
            The submitted tables' ``domain`` attributes in first-appearance order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a ``domain`` attribute is missing or undecodable.
        """
        if isinstance(tables, (str, bytes)) or not isinstance(tables, Sequence):
            raise TypeError(
                f"tables must be a sequence of pyarrow.Table or DomainTable, "
                f"got {type(tables).__name__}"
            )
        domains = []
        schemas = []
        for table in tables:
            table = _unwrap_table(table, subject="tables entries")
            domains.append(_schema_attribute(table.schema.metadata, b"domain"))
            schemas.append(_metadata_schema(table.schema))
        return list(_study_domains(domains, schemas))

    @staticmethod
    def referenced_domain_variable_names(
        tables: "Sequence[pa.Table | DomainTable]", *, domain: "str | None"
    ) -> list[str]:
        """The declared variable names of the first submitted table whose ``domain``
        schema attribute matches ``domain`` (ASCII case-insensitive) — uppercase,
        deduplicated in declared field order, minus the internal
        ``id``/``source_filename``/ ``source_row_number``/``source_ds``/``__*``
        columns.

        A matching table without a schema is skipped for a later usable one; a
        ``domain`` no table declares — or ``None``/"" — yields an empty list, while
        matches with no usable schema raise ``ValueError``. Reads schema metadata only.

        Args:
            tables: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                objects in submission order.
            domain: Domain matched against each table's ``domain`` schema attribute,
                ASCII case-insensitively.

        Returns:
            The matching table's declared variable names, uppercased and deduplicated in
            field order; ``[]`` when no table matches.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a matching table has no usable schema.
        """
        if isinstance(tables, (str, bytes)) or not isinstance(tables, Sequence):
            raise TypeError(
                f"tables must be a sequence of pyarrow.Table or DomainTable, "
                f"got {type(tables).__name__}"
            )
        if domain is not None and not isinstance(domain, str):
            raise TypeError(f"domain must be str or None, got {type(domain).__name__}")
        entries = []
        for index, table in enumerate(tables):
            table = _unwrap_table(table, subject="tables entries")
            metadata = table.schema.metadata
            entries.append(
                (
                    str(index),
                    _schema_attribute(metadata, b"name"),
                    _schema_attribute(metadata, b"domain"),
                    _schema_attribute(metadata, b"dataset_class"),
                    _schema_attribute(metadata, b"file_name"),
                    _metadata_schema(table.schema),
                )
            )
        return list(_referenced_domain_variable_names(entries, domain))

    @staticmethod
    def get_column_order_from_dataset(table: "pa.Table | DomainTable") -> list[str]:
        """The table's declared column names, ASCII-uppercased, in schema order — reads
        schema metadata only, so a typed zero-row table still reports its declared
        order.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.

        Returns:
            The declared column names, ASCII-uppercased in schema order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        table = _unwrap_table(table)
        return list(_get_column_order_from_dataset(_metadata_schema(table.schema)))

    @staticmethod
    def define_variable_metadata(
        define: DefineMetadata, *, dataset: str, name: str, attribute_name: str
    ) -> "str | bool | None":
        """One ``define_variable_metadata`` attribute read against a parsed
        :class:`~core_rs.DefineMetadata`: ``dataset`` resolves the ``ItemGroupDef``
        case-insensitively, ``name`` the variable by exact ``ItemDef.Name``, and
        ``attribute_name`` is one of the four adopted ``define_variable_*`` names.

        Text attributes return ``str``, ``define_variable_is_collected`` a ``bool``, and
        a declared-but-absent attribute ``None``. An unresolvable or ambiguous dataset,
        an absent variable, and an unadopted attribute raise ``ValueError``.

        Args:
            define: :class:`~core_rs.DefineMetadata` input to query.
            dataset: Define dataset (``ItemGroupDef``) name to inspect, matched
                case-insensitively.
            name: Variable name matched by exact ``ItemDef.Name``.
            attribute_name: Attribute to read — one of the adopted ``define_variable_*``
                or variable metadata names.

        Returns:
            The attribute value — ``str`` for text attributes, ``bool`` for
            ``define_variable_is_collected`` — or ``None`` when declared but absent.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the dataset is unresolvable or ambiguous, the variable is
                absent, or the attribute is unadopted.
        """
        if not isinstance(define, DefineMetadata):
            raise TypeError(
                f"define must be a DefineMetadata, got {type(define).__name__}"
            )
        for label, value in (
            ("dataset", dataset),
            ("name", name),
            ("attribute_name", attribute_name),
        ):
            if not isinstance(value, str):
                raise TypeError(
                    f"{label} must be str, got {type(value).__name__}"
                )
        return _define_variable_metadata(define, dataset, name, attribute_name)

    @staticmethod
    def get_external_dictionary_version(
        dictionary: ExternalDictionary,
    ) -> str:
        """The distribution version carried by ``dictionary`` — the standalone form of a
        rule's ``get_external_dictionary_version`` operation result.

        A loaded dictionary with no distribution version raises ``ValueError``.

        Args:
            dictionary: :class:`~core_rs.ExternalDictionary` input to query.

        Returns:
            The distribution version string carried by the loaded dictionary.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the loaded dictionary carries no distribution version.
        """
        if not isinstance(dictionary, ExternalDictionary):
            raise TypeError(
                f"dictionary must be an ExternalDictionary, got {type(dictionary).__name__}"
            )
        return _get_external_dictionary_version(dictionary)

    @staticmethod
    def get_define_external_dictionary_version(
        define: DefineMetadata, *, dictionary_type: str
    ) -> str:
        """The ``ExternalCodeList`` ``Version`` ``define`` declares for
        ``dictionary_type`` — the standalone form of a rule's
        ``get_define_external_dictionary_version`` result.

        An unknown family name or no declared non-empty version raises ``ValueError``.

        Args:
            define: :class:`~core_rs.DefineMetadata` input to query.
            dictionary_type: External dictionary type or family to read.

        Returns:
            The Define-declared ``ExternalCodeList`` version string.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the family name is unknown or no non-empty version is
                declared.
        """
        if not isinstance(define, DefineMetadata):
            raise TypeError(
                f"define must be a DefineMetadata, got {type(define).__name__}"
            )
        if not isinstance(dictionary_type, str):
            raise TypeError(
                f"dictionary_type must be str, got {type(dictionary_type).__name__}"
            )
        return _get_define_external_dictionary_version(
            define, dictionary_type=dictionary_type
        )

    @staticmethod
    def extract_metadata(table: "pa.Table | DomainTable", *, name: str) -> "str | int":
        """One submission metadata attribute — ``"dataset_name"`` or ``"dataset_size"``
        — read from the table's Arrow schema metadata; rows are never materialized.

        A missing or malformed attribute and an unknown ``name`` raise ``ValueError``.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Metadata attribute name: ``"dataset_name"`` or ``"dataset_size"``.

        Returns:
            The metadata attribute value — ``str`` for ``"dataset_name"``, ``int`` for
            ``"dataset_size"``.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the attribute is missing or malformed, or ``name`` is
                unknown.
        """
        table = _unwrap_table(table)
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return _extract_metadata(
            pa.schema(
                [], metadata=_metadata_schema(table.schema).metadata
            ),
            name,
        )

    @staticmethod
    def minus(name: Sequence[str], subtract: Sequence[str]) -> list[str]:
        """The ``name`` values surviving removal of every ``subtract`` value — a
        standalone list difference that reads no Arrow table.

        Matching is byte-exact: case, whitespace, and ``""`` are ordinary values.
        ``name`` keeps each surviving value's first occurrence in input order, so an
        empty ``subtract`` deduplicates. Either list may be empty — an empty ``name``
        yields ``[]``. Wrong argument types raise ``TypeError``.

        Args:
            name: Left sequence of strings the difference is computed from.
            subtract: Sequence of strings removed from — or intersected with — the left
                values.

        Returns:
            The left values surviving removal of every ``subtract`` value, deduplicated
            in first-occurrence order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _minus(_strings(name), _strings(subtract))

    @staticmethod
    def intersect(
        name: "Sequence[str | None]",
        subtract: "Sequence[str | None]",
        *,
        case_sensitive: bool = True,
    ) -> list[str]:
        """The ``name`` values that also appear in ``subtract``, in left
        first-occurrence order — a standalone list intersection that reads no Arrow
        table.

        ``None`` items never match and ``""`` is an ordinary value.
        ``case_sensitive=False`` folds both sides through Unicode uppercase; the
        surviving text is the matched right value's — verbatim case-sensitively, its
        uppercase fold otherwise. Each right value matches once, so a repeated left
        value drops with the occurrence it consumed. Either list may be empty. Wrong
        argument types raise ``TypeError``.

        Args:
            name: Left sequence of strings the intersection is computed from.
            subtract: Sequence of strings removed from — or intersected with — the left
                values.
            case_sensitive: Whether matching compares case-sensitively.

        Returns:
            The left values also appearing in ``subtract``, in left first-occurrence
            order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        if not isinstance(case_sensitive, bool):
            raise TypeError(
                f"case_sensitive must be bool, got {type(case_sensitive).__name__}"
            )
        return list(
            _intersect(
                _optional_strings(name), _optional_strings(subtract), case_sensitive
            )
        )

    @staticmethod
    def get_countries(*, codelist: "str | None" = None) -> list[str]:
        """The sorted ``alpha_3`` codes of ``codelist`` — ``"ISO 3166"`` selects the ISO
        3166 list and ``"GENC"`` the GENC list; any other value, including ``None``,
        selects their combination.

        Reads no table; the code lists are bundled with the engine. Wrong argument types
        raise ``TypeError``.

        Args:
            codelist: Codelist submission value or name selecting the list.

        Returns:
            The sorted ``alpha_3`` country codes of the selected list or lists.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        if codelist is not None and not isinstance(codelist, str):
            raise TypeError(
                f"codelist must be str or None, got {type(codelist).__name__}"
            )
        return list(_get_countries(codelist))

    @staticmethod
    def min_date(
        table: "pa.Table | DomainTable",
        *,
        name: str,
        filter: "Mapping[str, str] | None" = None,
    ) -> str:
        """The earliest complete local calendar date in ``name`` over
        ``filter``-matching rows — the cell's ``YYYY-MM-DD`` prefix (split at ``T``
        or a space) must be a real calendar date; text after the date part is
        ignored, and partial or impossible dates, ``""``, and nulls never compete.

        ``""`` reports no qualifying cell. ``name`` must be ``string``/``large_string``;
        ``filter`` is a conjunction of byte-exact equality tests where ``""`` is an
        ordinary match value and a null cell never matches.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Date column scanned for the earliest date.
            filter: Mapping of column names to byte-exact row match strings, combined
                with AND.

        Returns:
            The earliest qualifying date as a ``YYYY-MM-DD`` string, or ``""`` when no
            cell qualifies.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a referenced column is missing, a declared dtype is
                unsupported, or ``filter`` is malformed.
        """
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return _min_date(table, name, _conditions(filter))

    @staticmethod
    def max_date(
        table: "pa.Table | DomainTable",
        *,
        name: str,
        filter: "Mapping[str, str] | None" = None,
    ) -> str:
        """The latest complete local calendar date in ``name`` over ``filter``-matching
        rows — the :meth:`~core_rs.Operations.min_date` scan with the reversed
        comparison and the same ``""`` result when no cell qualifies.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Date column scanned for the latest date.
            filter: Mapping of column names to byte-exact row match strings, combined
                with AND.

        Returns:
            The latest qualifying date as a ``YYYY-MM-DD`` string, or ``""`` when no
            cell qualifies.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a referenced column is missing, a declared dtype is
                unsupported, or ``filter`` is malformed.
        """
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return _max_date(table, name, _conditions(filter))

    @staticmethod
    def max(
        table: "pa.Table | DomainTable",
        *,
        name: str,
        filter: "Mapping[str, str] | None" = None,
    ) -> "str | int | float | Decimal | None":
        """The greatest non-null value of ``name`` over ``filter``-matching rows, as a
        typed result — ``int`` for every integer width (unsigned ``uint64`` values
        stay exact), ``float`` for ``float32``/``float64``, exact ``decimal.Decimal``
        for supported ``decimal128``, ``str`` for ``string``/``large_string``
        comparing byte-wise with ``""`` an ordinary value.

        NaN never competes and infinities compare as ordinary numbers; ``None`` reports
        no competing value. Other declared dtypes raise ``ValueError``. ``filter``
        follows :meth:`~core_rs.Operations.min_date`.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Column whose greatest non-null value is computed.
            filter: Mapping of column names to byte-exact row match strings, combined
                with AND.

        Returns:
            The greatest non-null value, typed per the column's dtype, or ``None`` when
            no value competes.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the column's declared dtype is unsupported or ``filter`` is
                malformed.
        """
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return _max(table, name, _conditions(filter))

    @staticmethod
    def min(
        table: "pa.Table | DomainTable",
        *,
        name: str,
        filter: "Mapping[str, str] | None" = None,
    ) -> "int | float | Decimal | None":
        """The smallest non-null value of an ``int64``, ``float32``, ``float64``, or
        supported ``decimal128`` column over ``filter``-matching rows.

        NaN never competes and ``None`` reports no competing value. Other declared
        dtypes raise ``ValueError``. ``filter`` follows
        :meth:`~core_rs.Operations.min_date`.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Column whose smallest non-null value is computed.
            filter: Mapping of column names to byte-exact row match strings, combined
                with AND.

        Returns:
            The smallest non-null value, typed per the column's dtype, or ``None`` when
            no value competes.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the column's declared dtype is unsupported or ``filter`` is
                malformed.
        """
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return _min(table, name, _conditions(filter))

    @staticmethod
    def mean(
        table: "pa.Table | DomainTable",
        *,
        name: str,
        filter: "Mapping[str, str] | None" = None,
    ) -> "float | Decimal | None":
        """The arithmetic mean of an ``int64``, ``float32``, or ``float64`` column over
        ``filter``-matching rows, always as ``float``; a supported ``decimal128``
        column returns an exact ``decimal.Decimal`` at the schema-derived result
        scale.

        Null and NaN never compete, ``None`` reports no competing value, and infinite
        input raises ``ValueError``. Other declared dtypes raise ``ValueError``.
        ``filter`` follows :meth:`~core_rs.Operations.min_date`.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Numeric column whose arithmetic mean is computed.
            filter: Mapping of column names to byte-exact row match strings, combined
                with AND.

        Returns:
            The arithmetic mean as ``float`` — or exact ``decimal.Decimal`` for a
            decimal column — or ``None`` when no value competes.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the column's declared dtype is unsupported, an infinite input
                participates, or ``filter`` is malformed.
        """
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return _mean(table, name, _conditions(filter))

    @staticmethod
    def map(
        table: "pa.Table | DomainTable", *, map: "Sequence[Mapping[str, str]]"
    ) -> "list[str | None]":
        """The per-row mapped outputs of the table in original row order.

        ``map`` is the nonempty lookup: each mapping carries column-name keys with their
        exact-match string values plus the required ``output`` text. A single item
        holding only ``output`` is a constant assignment. Unmatched tuples and null key
        cells produce ``None``; a missing key column raises ``ValueError``.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            map: Ordered lookup rows mapping input values to outputs.

        Returns:
            The mapped output per input row, in original row order; unmapped rows yield
            ``None``.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a key column is missing.
        """
        entries = []
        for item in map:
            if not isinstance(item, Mapping):
                raise TypeError(
                    f"a map item must be a mapping, got {type(item).__name__}"
                )
            entries.append(dict(item))
        return _map(table, entries)

    @staticmethod
    def split_by(
        table: "pa.Table | DomainTable", *, name: str, delimiter: str
    ) -> "list[list[str] | None]":
        """The per-row lists produced by splitting ``name`` on ``delimiter``, in
        original row order.

        The delimiter is a nonempty literal matched byte-exactly — never a regular
        expression, including when it contains multiple characters. Split order,
        duplicates, and empty elements are preserved; an empty input is ``[""]`` and an
        input null is ``None``. A missing column or non-string column raises
        ``ValueError``.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Column whose cells are split per row.
            delimiter: Delimiter string each cell is split on.

        Returns:
            One list of split parts per input row, in original row order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a referenced column is missing, a declared dtype is
                unsupported, or ``filter`` is malformed.
        """
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        if not isinstance(delimiter, str):
            raise TypeError(
                f"delimiter must be str, got {type(delimiter).__name__}"
            )
        return _split_by(table, name, delimiter)

    @staticmethod
    def valid_external_dictionary_code(
        table: "pa.Table | DomainTable",
        dictionary: ExternalDictionary,
        *,
        name: str,
        dictionary_term_type: "str | None" = None,
        case_sensitive: bool = True,
    ) -> "list[bool]":
        """The per-row flags reporting whether each ``name`` cell matches a code of
        ``dictionary``, in original row order.

        MedDRA requires ``dictionary_term_type`` in
        ``LLT``/``PT``/``HLT``/``HLGT``/``SOC``; every other family takes none.
        ``case_sensitive=False`` Unicode-lowercases both sides of the comparison. Null,
        empty, and unmatched cells are ``False`` — a WHODrug ``MULTIPLE`` cell matches.
        Integer, float, and supported Decimal128 columns compare as decimal text only
        for a MedDRA code lookup. A missing column, a column type outside the input
        contract, a lookup shape the family does not support, or a dictionary missing
        files the lookup requires raises ``ValueError``.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            dictionary: :class:`~core_rs.ExternalDictionary` input to query.
            name: Column whose cells are validated against dictionary codes.
            dictionary_term_type: Dictionary term type restricting the lookup.
            case_sensitive: Whether matching compares case-sensitively.

        Returns:
            One Boolean flag per input row, in original row order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the column dtype is unsupported or the dictionary files the
                lookup requires are missing.
        """
        if not isinstance(dictionary, ExternalDictionary):
            raise TypeError(
                f"dictionary must be an ExternalDictionary, got {type(dictionary).__name__}"
            )
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return _valid_external_dictionary_code(
            table, dictionary, name, dictionary_term_type, case_sensitive
        )

    @staticmethod
    def valid_external_dictionary_value(
        table: "pa.Table | DomainTable",
        dictionary: ExternalDictionary,
        *,
        name: str,
        dictionary_term_type: "str | None" = None,
        case_sensitive: bool = True,
    ) -> "list[bool]":
        """The per-row flags reporting whether each ``name`` cell matches a term of
        ``dictionary`` — the term lookup sharing
        :meth:`~core_rs.Operations.valid_external_dictionary_code`'s contract.

        LOINC has no adopted term lookup.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            dictionary: :class:`~core_rs.ExternalDictionary` input to query.
            name: Column whose cells are validated against dictionary terms.
            dictionary_term_type: Dictionary term type restricting the lookup.
            case_sensitive: Whether matching compares case-sensitively.

        Returns:
            One Boolean flag per input row, in original row order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the column dtype is unsupported or the dictionary files the
                lookup requires are missing.
        """
        if not isinstance(dictionary, ExternalDictionary):
            raise TypeError(
                f"dictionary must be an ExternalDictionary, got {type(dictionary).__name__}"
            )
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return _valid_external_dictionary_value(
            table, dictionary, name, dictionary_term_type, case_sensitive
        )

    @staticmethod
    def dy(
        target: "str | None", reference: "str | None"
    ) -> "int | None":
        """The study-day difference of two ISO date texts — the CDISC ``--DY``
        convention: ``target`` minus ``reference`` in days, ``+1`` when ``target``
        falls on or after ``reference``.

        Each side parses ``YYYY``, ``YYYY-MM``, or ``YYYY-MM-DD`` optionally followed by
        a strict ISO time — the local calendar date counts, never a UTC-shifted instant
        — and the comparison truncates both dates to the coarser of the two precisions.
        ``None`` when either side is absent or fails strict validation. Reads no table.

        Args:
            target: Target ISO date text.
            reference: Reference ISO date text.

        Returns:
            The study-day difference as ``int``, or ``None`` when either date is absent
            or invalid.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        for label, value in (("target", target), ("reference", reference)):
            if value is not None and not isinstance(value, str):
                raise TypeError(
                    f"{label} must be str or None, got {type(value).__name__}"
                )
        return _dy(target, reference)

    @staticmethod
    def global_max_variable_length(table: "pa.Table | DomainTable") -> "dict[str, int | None]":
        """The greatest declared ``variable_length`` per ``variable_name`` — a dict in
        lexical name order over the length-summary table shape: every distinct
        non-empty ``variable_name`` cell registers a key — an ``int`` folding the
        greatest non-null ``int64`` length across all chunks, ``None`` when every
        cell was null (``0`` stays ``0``); null and ``""`` names are skipped.

        ``variable_name`` must be ``string``/``large_string`` and ``variable_length``
        ``int64``, both bound before any row is read — a typed zero-chunk table still
        raises ``ValueError`` on a missing or mistyped column.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.

        Returns:
            Mapping of each ``variable_name`` to its greatest declared length, or
            ``None`` for a name with only null lengths.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a required summary column is missing or mistyped.
        """
        table = _unwrap_table(table)
        return dict(_global_max_variable_length(table))

    @staticmethod
    def global_min_variable_length(table: "pa.Table | DomainTable") -> "dict[str, int | None]":
        """The smallest declared ``variable_length`` per ``variable_name`` — the
        :meth:`~core_rs.Operations.global_max_variable_length` shape and binding,
        keeping the minimum.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.

        Returns:
            Mapping of each ``variable_name`` to its smallest declared length, or
            ``None`` for a name with only null lengths.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a required summary column is missing or mistyped.
        """
        table = _unwrap_table(table)
        return dict(_global_min_variable_length(table))

    @staticmethod
    def max_variable_value_length(table: "pa.Table | DomainTable") -> "dict[str, int | None]":
        """The greatest measured ``variable_max_value_length`` per ``variable_name`` —
        the :meth:`~core_rs.Operations.global_max_variable_length` shape and binding
        over the measured-length column.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.

        Returns:
            Mapping of each ``variable_name`` to its greatest measured value length, or
            ``None`` for a name with only null lengths.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a required summary column is missing or mistyped.
        """
        table = _unwrap_table(table)
        return dict(_max_variable_value_length(table))

    @staticmethod
    def grouped_record_count_by(
        table: "pa.Table | DomainTable",
        *,
        group: "Sequence[str]",
        name: "str | None" = None,
        filter: "Mapping[str, str] | None" = None,
    ) -> "dict[tuple[str | int | float | Decimal | None, ...], int]":
        """The matching-row count per composite ``group`` key — a dict keyed by every
        observed key tuple, each part typed per its column: ``str`` for
        ``string``/``large_string``, ``int`` for ``int64``, ``float`` for
        ``float32``/``float64``, exact ``decimal.Decimal`` for supported
        ``decimal128``, ``None`` for a null cell (distinct from ``""``).

        Every observed tuple is present, so a group whose rows all fail ``filter``
        reports ``0`` and only a tuple the table never produced is absent. ``group``
        requires at least one unique column name; ``name`` only checks existence (any
        declared type); ``filter`` follows :meth:`~core_rs.Operations.min_date` but
        rejects ``""`` values. The enumeration order is not contractual.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            group: Ordered sequence of grouping key column names.
            name: Optional column name checked for existence; its null cells still
                count.
            filter: Mapping of column names to byte-exact row match strings, combined
                with AND.

        Returns:
            Mapping of each observed composite key tuple to its matching row count.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a referenced column is missing, a declared dtype is
                unsupported, or ``filter`` is malformed.
        """
        if name is not None and not isinstance(name, str):
            raise TypeError(
                f"name must be str or None, got {type(name).__name__}"
            )
        return dict(
            _grouped_record_count_by(
                table, _strings(group), name, _conditions(filter)
            )
        )

    @staticmethod
    def grouped_distinct_by(
        table: "pa.Table | DomainTable",
        *,
        name: str,
        group: "Sequence[str]",
        filter: "Mapping[str, str] | None" = None,
    ) -> "dict[tuple[str | int | float | Decimal | None, ...], list[str]]":
        """The sorted distinct non-null ``name`` values per composite ``group`` key —
        the :meth:`~core_rs.Operations.grouped_record_count_by` key shape with sorted
        ``list[str]`` values.

        Every observed tuple is present: a group seen only on filtered-out or
        null-valued rows reports ``[]``. ``name`` must be ``string``/``large_string``;
        ``filter`` follows :meth:`~core_rs.Operations.min_date` including ``""``.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Column whose non-null values are collected per group.
            group: Ordered sequence of grouping key column names.
            filter: Mapping of column names to byte-exact row match strings, combined
                with AND.

        Returns:
            Mapping of each observed composite key tuple to its sorted distinct non-null
            values.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a referenced column is missing, a declared dtype is
                unsupported, or ``filter`` is malformed.
        """
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return dict(
            _grouped_distinct_by(
                table, name, _strings(group), _conditions(filter)
            )
        )

    @staticmethod
    def grouped_min_date_by(
        table: "pa.Table | DomainTable",
        *,
        name: str,
        group: "Sequence[str]",
        filter: "Mapping[str, str] | None" = None,
    ) -> "dict[tuple[str | int | float | Decimal | None, ...], str]":
        """The earliest complete local calendar date in ``name`` per composite ``group``
        key — the :meth:`~core_rs.Operations.min_date` cell rule applied per group,
        ``""`` reporting a group with no qualifying cell.

        ``group`` and ``filter`` follow :meth:`~core_rs.Operations.grouped_distinct_by`.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Date column scanned per group.
            group: Ordered sequence of grouping key column names.
            filter: Mapping of column names to byte-exact row match strings, combined
                with AND.

        Returns:
            Mapping of each observed composite key tuple to its earliest qualifying
            date, or ``""``.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a referenced column is missing, a declared dtype is
                unsupported, or ``filter`` is malformed.
        """
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return dict(
            _grouped_min_date_by(
                table, name, _strings(group), _conditions(filter)
            )
        )

    @staticmethod
    def grouped_max_date_by(
        table: "pa.Table | DomainTable",
        *,
        name: str,
        group: "Sequence[str]",
        filter: "Mapping[str, str] | None" = None,
    ) -> "dict[tuple[str | int | float | Decimal | None, ...], str]":
        """The latest complete local calendar date in ``name`` per composite ``group``
        key — the :meth:`~core_rs.Operations.min_date` cell rule with the reversed
        comparison and the same ``""`` group result.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Date column scanned per group.
            group: Ordered sequence of grouping key column names.
            filter: Mapping of column names to byte-exact row match strings, combined
                with AND.

        Returns:
            Mapping of each observed composite key tuple to its latest qualifying date,
            or ``""``.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a referenced column is missing, a declared dtype is
                unsupported, or ``filter`` is malformed.
        """
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return dict(
            _grouped_max_date_by(
                table, name, _strings(group), _conditions(filter)
            )
        )

    @staticmethod
    def grouped_max_by(
        table: "pa.Table | DomainTable",
        *,
        name: str,
        group: "Sequence[str]",
        filter: "Mapping[str, str] | None" = None,
    ) -> "dict[tuple[str | int | float | Decimal | None, ...], str | int | float | Decimal | None]":
        """The greatest non-null value of ``name`` per composite ``group`` key — the
        :meth:`~core_rs.Operations.max` typed result applied per group
        (``int``/``float``/``Decimal``/``str`` per the column's dtype), ``None``
        reporting a group with no competing value.

        ``group`` and ``filter`` follow :meth:`~core_rs.Operations.grouped_distinct_by`.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Column aggregated per group.
            group: Ordered sequence of grouping key column names.
            filter: Mapping of column names to byte-exact row match strings, combined
                with AND.

        Returns:
            Mapping of each observed composite key tuple to its greatest value, or
            ``None``.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a referenced column is missing, a declared dtype is
                unsupported, or ``filter`` is malformed.
        """
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return dict(
            _grouped_max_by(
                table, name, _strings(group), _conditions(filter)
            )
        )

    @staticmethod
    def grouped_min_by(
        table: "pa.Table | DomainTable",
        *,
        name: str,
        group: "Sequence[str]",
        filter: "Mapping[str, str] | None" = None,
    ) -> "dict[tuple[str | int | float | Decimal | None, ...], int | float | Decimal | None]":
        """The smallest non-null ``int64``/``float32``/``float64``/supported
        ``decimal128`` value of ``name`` per composite ``group`` key — ``None``
        reporting a group with no competing value.

        ``group`` and ``filter`` follow :meth:`~core_rs.Operations.grouped_distinct_by`.

        Args:
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            name: Column aggregated per group.
            group: Ordered sequence of grouping key column names.
            filter: Mapping of column names to byte-exact row match strings, combined
                with AND.

        Returns:
            Mapping of each observed composite key tuple to its smallest value, or
            ``None``.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a referenced column is missing, a declared dtype is
                unsupported, or ``filter`` is malformed.
        """
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return dict(
            _grouped_min_by(
                table, name, _strings(group), _conditions(filter)
            )
        )

    @staticmethod
    def domain_is_custom(library: LibraryMetadata, domain: str) -> bool:
        """Whether ``domain`` is no standard IG domain — ``True`` flags a custom domain.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.
            domain: Domain code checked against the standard IG domains.

        Returns:
            ``True`` when ``domain`` is not a standard IG domain.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _library_domain(_require_library(library), domain)[0]

    @staticmethod
    def domain_label(library: LibraryMetadata, domain: str) -> "str | None":
        """The standard IG domain's declared label — ``None`` for a custom domain or a
        missing label.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.
            domain: Domain code whose IG label is read.

        Returns:
            The domain's declared label, or ``None`` for a custom domain or a missing
            label.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _library_domain(_require_library(library), domain)[1]

    @staticmethod
    def standard_domains(
        library: LibraryMetadata, *, domain_class: "str | None" = None
    ) -> list[str]:
        """The IG's domain codes in ordinal order, filtered to ``domain_class`` when
        given — an unknown class yields ``[]``.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.
            domain_class: Library class name filtering the domains, matched exactly.

        Returns:
            The IG domain codes in ordinal order, or ``[]`` for an unknown class.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _library_list(
            _require_library(library), "standard_domains", domain_class=domain_class
        )

    @staticmethod
    def related_domain_is_custom(library: LibraryMetadata, parent_domain: str) -> bool:
        """Whether the explicitly related parent domain is absent from the IG.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.
            parent_domain: Explicitly related parent domain name.

        Returns:
            ``True`` when the related parent domain is absent from the IG.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        if not isinstance(parent_domain, str):
            raise TypeError(
                f"parent_domain must be str, got {type(parent_domain).__name__}"
            )
        return _related_domain_is_custom(_require_library(library), parent_domain)

    @staticmethod
    def get_library_class_domains(
        library: LibraryMetadata, *, domain_class: "str | None" = None
    ) -> list[str]:
        """IG domain codes in ordinal order, filtered by an exact class name when
        supplied; no case or alias normalization applies.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.
            domain_class: Library class name filtering the domains, matched exactly.

        Returns:
            The IG domain codes in ordinal order, optionally filtered to one class.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _library_list(
            _require_library(library), "get_library_class_domains", domain_class=domain_class
        )

    @staticmethod
    def variable_names(library: LibraryMetadata) -> list[str]:
        """Every variable declared across the target Library IG, in IG domain and
        variable order with later duplicates suppressed; model-only variables are not
        included.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.

        Returns:
            Every variable name declared across the target Library IG, in IG order with
            duplicates suppressed.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _library_list(_require_library(library), "variable_names")

    @staticmethod
    def get_dataset_filtered_variables(
        library: LibraryMetadata,
        table: "pa.Table | DomainTable",
        domain: str,
        *,
        key_value: str,
        dataset_class: "str | None" = None,
    ) -> list[str]:
        """The target domain's Library variables whose ``role`` exactly equals
        ``key_value`` and whose expanded names physically exist in ``table``'s
        schema.

        IG variables take priority over same-named model variables; results follow
        Library order rather than schema order. Reads schema metadata only, never row
        values.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.
            table: Input ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                to scan.
            domain: Target domain whose Library variables are filtered.
            key_value: Attribute value a variable must carry to be selected.
            dataset_class: Dataset class selecting the Library lookup; inferred when
                ``None``.

        Returns:
            The matching Library variable names that physically exist in the dataset
            schema.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a referenced column is missing, a declared dtype is
                unsupported, or ``filter`` is malformed.
        """
        table = _unwrap_table(table)
        if not isinstance(domain, str):
            raise TypeError(f"domain must be str, got {type(domain).__name__}")
        if not isinstance(key_value, str):
            raise TypeError(
                f"key_value must be str, got {type(key_value).__name__}"
            )
        return _get_dataset_filtered_variables(
            _require_library(library),
            _metadata_schema(table.schema),
            domain=domain,
            dataset_class=dataset_class,
            key_value=key_value,
        )

    @staticmethod
    def expected_variables(
        library: LibraryMetadata, domain: str, *, dataset_class: "str | None" = None
    ) -> list[str]:
        """The domain's ``core="Exp"`` variable names — IG variables first, then model
        candidates the IG did not already name.

        A model is required only when the IG has no such domain.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.
            domain: Target domain queried in the Library and model.
            dataset_class: Dataset class selecting the Library lookup; inferred when
                ``None``.

        Returns:
            The domain's ``core="Exp"`` variable names in Library order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _library_list(
            _require_library(library),
            "expected_variables",
            domain=domain,
            dataset_class=dataset_class,
        )

    @staticmethod
    def required_variables(
        library: LibraryMetadata, domain: str, *, dataset_class: "str | None" = None
    ) -> list[str]:
        """The domain's ``core="Req"`` variable names, then model candidates whose
        missing ``core`` falls back to STUDYID/USUBJID/DOMAIN plus the expanded
        ``--SEQ``.

        A model is required only when the IG has no such domain.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.
            domain: Target domain queried in the Library and model.
            dataset_class: Dataset class selecting the Library lookup; inferred when
                ``None``.

        Returns:
            The domain's ``core="Req"`` variable names in Library order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _library_list(
            _require_library(library),
            "required_variables",
            domain=domain,
            dataset_class=dataset_class,
        )

    @staticmethod
    def permissible_variables(
        library: LibraryMetadata, domain: str, *, dataset_class: "str | None" = None
    ) -> list[str]:
        """The domain's ``core="Perm"`` variable names — IG variables first, then model
        candidates the IG did not already name.

        No missing-core fallback applies. A model is required only when the IG has no
        such domain.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.
            domain: Target domain queried in the Library and model.
            dataset_class: Dataset class selecting the Library lookup; inferred when
                ``None``.

        Returns:
            The domain's ``core="Perm"`` variable names in Library order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _library_list(
            _require_library(library),
            "permissible_variables",
            domain=domain,
            dataset_class=dataset_class,
        )

    @staticmethod
    def get_column_order_from_library(
        library: LibraryMetadata, domain: str
    ) -> list[str]:
        """The library column order for ``domain``.

        Observational domains with a loaded model use the model's logical order with
        same-named IG metadata and IG-only extras merged in; without a model or
        observational class this falls back to the IG domain's variables in ordinal
        order. ``--``-prefixed names expand against the uppercase domain; an unknown
        domain yields ``[]``. For an Events EC fixture this can be
        ``["STUDYID", "USUBJID", "ECSEQ", "ECDECOD", "ECROUTE", "ECDTC"]``, while a
        non-observational DM fallback is its IG order.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.
            domain: Target domain queried in the Library.

        Returns:
            The domain's Library variable names in Library order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _library_list(
            _require_library(library), "get_column_order_from_library", domain=domain
        )

    @staticmethod
    def get_model_column_order(
        library: LibraryMetadata, domain: str, *, dataset_class: "str | None" = None
    ) -> list[str]:
        """The model's variable names for ``domain`` — the model domain record's
        variables, then under a selected observational class its class variables
        (``--`` expanded) and ``General Observations`` Identifier/Timing roles,
        deduplicated in order.

        Requires the loaded model.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.
            domain: Target domain queried in the model.
            dataset_class: Dataset class selecting the Library lookup; inferred when
                ``None``.

        Returns:
            The model's variable names for the domain, deduplicated in model order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _library_list(
            _require_library(library),
            "get_model_column_order",
            domain=domain,
            dataset_class=dataset_class,
        )

    @staticmethod
    def get_model_filtered_variables(
        library: LibraryMetadata,
        domain: str,
        *,
        key_name: str,
        key_value: str,
        dataset_class: "str | None" = None,
    ) -> list[str]:
        """:meth:`~core_rs.Operations.get_model_column_order`'s list restricted to
        variables whose ``key_name`` attribute equals ``key_value`` — only
        ``key_name="role"`` is adopted.

        Requires the loaded model.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.
            domain: Target domain queried in the model.
            key_name: Library variable attribute to filter on; only ``"role"`` is
                adopted.
            key_value: Attribute value a variable must carry to be selected.
            dataset_class: Dataset class selecting the Library lookup; inferred when
                ``None``.

        Returns:
            The model column order restricted to variables whose attribute matches
            ``key_value``.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _library_list(
            _require_library(library),
            "get_model_filtered_variables",
            domain=domain,
            dataset_class=dataset_class,
            key_name=key_name,
            key_value=key_value,
        )

    @staticmethod
    def get_parent_model_column_order(
        library: LibraryMetadata,
        parent_domain: str,
        *,
        parent_class: "str | None" = None,
    ) -> list[str]:
        """The parent domain's model column order — the parent is explicit here; SUPP/SQ
        derivation belongs to rule evaluation.

        Requires the loaded model.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.
            parent_domain: Explicitly related parent domain name.
            parent_class: Parent domain's model class, when disambiguation is needed.

        Returns:
            The parent domain's model variable names in model order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _library_list(
            _require_library(library),
            "get_parent_model_column_order",
            parent_domain=parent_domain,
            parent_class=parent_class,
        )

    @staticmethod
    def label_referenced_variable_metadata(
        library: LibraryMetadata, label: str, *, attribute_name: str = "role"
    ) -> list[str]:
        """The ``name`` or ``role`` of every IG variable whose label exactly equals
        ``label`` — domains traversed in ordinal order, repeats preserved; a missing
        role contributes nothing.

        Args:
            library: :class:`~core_rs.LibraryMetadata` input to query.
            label: Variable label matched exactly.
            attribute_name: Attribute to read — one of the adopted ``define_variable_*``
                or variable metadata names.

        Returns:
            The ``name`` or ``role`` of every IG variable whose label matches, repeats
            preserved.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _library_list(
            _require_library(library),
            "label_referenced_variable_metadata",
            label=label,
            attribute_name=attribute_name,
        )

    @staticmethod
    def get_codelist_attributes(
        packages: Sequence[CtMetadata],
        *,
        ct_attribute: str,
        ct_conditions: "Sequence[Mapping[str, str | None]]" = (),
    ) -> list[str]:
        """The selected attribute of every codelist satisfying all conditions — the
        packages are already loaded and an empty sequence yields ``[]``, never a
        default fetch.

        ``ct_attribute`` is one of ``"Term Signification"`` (every term's submission
        value), ``"Term CCODE"`` (every term's C-code), or ``"Codelist Code"`` (each
        matching list's C-code, empty-term lists included); ``ct_conditions`` is a
        sequence of ``{key: value}`` clause maps ANDed together, a ``None`` value being
        the explicit null literal. ``TypeError`` for a malformed sequence or a
        non-``CtMetadata`` item, ``ValueError`` for an unknown attribute or condition.

        Args:
            packages: Loaded :class:`~core_rs.CtMetadata` packages to query.
            ct_attribute: Codelist attribute to read or match.
            ct_conditions: Attribute conditions a codelist must satisfy, combined with
                AND.

        Returns:
            The selected attribute of every codelist satisfying all conditions.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If an attribute or condition key is unknown.
        """
        items = _ct_packages(packages)
        conditions = [
            (key, value)
            for condition in ct_conditions
            for key, value in _condition_map(condition)
        ]
        return _codelist_attributes(items, ct_attribute, conditions)

    @staticmethod
    def codelist_terms(
        package: CtMetadata,
        *,
        codelists: Sequence[str],
        level: str,
        returntype: str,
    ) -> list[str]:
        """The term or codelist values of the named codelists in one fixed CT package.

        Names are submission values matched ASCII case-insensitively; the result keeps
        the request order, each list's declaration order, and every duplicate value.
        ``level`` is ``"codelist"`` (one value per list, empty-term lists included) or
        ``"term"`` (every term flattened); ``returntype`` is ``"code"`` (NCI C-codes) or
        ``"value"`` (submission values). ``TypeError`` for a non-``CtMetadata`` package
        or a malformed sequence, ``ValueError`` for an empty ``codelists`` list, an
        unknown level or returntype, a codelist no list carries, or several same-named
        lists.

        Args:
            package: One loaded :class:`~core_rs.CtMetadata` package to query.
            codelists: Codelist submission values to select.
            level: Hierarchy level selecting terms or codelists.
            returntype: Result value type selecting which codelist field is returned.

        Returns:
            The term or codelist values of the named codelists.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If ``codelists`` is empty or a named codelist is absent.
        """
        if not isinstance(package, CtMetadata):
            raise TypeError(
                f"package must be a CtMetadata, got {type(package).__name__}"
            )
        return list(
            _codelist_terms(package, _strings(codelists), level, returntype)
        )

    @staticmethod
    def codelist_extensible(package: CtMetadata, *, codelist: str) -> "bool | None":
        """Whether the named codelist of one fixed CT package is extensible — the
        submission value matched byte-for-byte.

        ``True``/``False`` is the declared flag; ``None`` when the list's ``extensible``
        attribute is absent. ``TypeError`` for a non-``CtMetadata`` package or a
        non-string name, ``ValueError`` for a codelist no list carries or several
        same-named lists.

        Args:
            package: One loaded :class:`~core_rs.CtMetadata` package to query.
            codelist: Codelist submission value or name selecting the list.

        Returns:
            Whether the codelist is extensible, or ``None`` when it is absent.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If no list carries the codelist or several do.
        """
        if not isinstance(package, CtMetadata):
            raise TypeError(
                f"package must be a CtMetadata, got {type(package).__name__}"
            )
        if not isinstance(codelist, str):
            raise TypeError(
                f"codelist must be str, got {type(codelist).__name__}"
            )
        return _codelist_extensible(package, codelist)

    @staticmethod
    def valid_define_external_dictionary_version(
        define: DefineMetadata, dictionary: ExternalDictionary
    ) -> bool:
        """Whether the Define-declared external dictionary version exactly equals the
        loaded dictionary's distribution version.

        ``TypeError`` for incorrectly typed inputs; ``ValueError`` when either side
        carries no version.

        Args:
            define: :class:`~core_rs.DefineMetadata` input to query.
            dictionary: :class:`~core_rs.ExternalDictionary` input to query.

        Returns:
            ``True`` when the declared and loaded versions match byte-for-byte.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If either side cannot produce a version to compare.
        """
        if not isinstance(define, DefineMetadata):
            raise TypeError(
                f"define must be a DefineMetadata, got {type(define).__name__}"
            )
        if not isinstance(dictionary, ExternalDictionary):
            raise TypeError(
                "dictionary must be an ExternalDictionary, "
                f"got {type(dictionary).__name__}"
            )
        return _valid_define_external_dictionary_version(define, dictionary)

    @staticmethod
    def define_extensible_codelists(
        define: DefineMetadata, *, codelists: Sequence[str]
    ) -> list[str]:
        """The ``CodedValue``s of ``def:ExtendedValue="Yes"`` terms in the Define
        document's named, NCI-coded codelists.

        Names are matched ASCII case-insensitively; a sole ``["ALL"]`` walks all
        eligible lists in document order. The result keeps request order, declaration
        order, and duplicate values. ``TypeError`` for a non-``DefineMetadata`` define
        or malformed sequence, ``ValueError`` for an empty request, ``ALL`` mixed with
        names, an unknown or extensionless requested list, or ambiguous same-named
        lists.

        Args:
            define: :class:`~core_rs.DefineMetadata` input to query.
            codelists: Codelist submission values to select.

        Returns:
            The ``CodedValue`` strings of extended terms in the named codelists.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If the request is empty or mixes ``ALL`` with named codelists.
        """
        if not isinstance(define, DefineMetadata):
            raise TypeError(
                f"define must be a DefineMetadata, got {type(define).__name__}"
            )
        return list(_define_extensible_codelists(define, _strings(codelists)))

    @staticmethod
    def define_extended_terms_in_ct(
        define: DefineMetadata,
        packages: Sequence[CtMetadata],
        *,
        case_sensitive: bool = True,
    ) -> list[str]:
        """The sorted, deduplicated ``"<list name> (<list C-code>): <extension>"``
        strings for every Define-XML ``def:ExtendedValue="Yes"`` term whose NCI
        C-coded list carries a matching term in the provided packages — exact
        submission value, a semicolon-split and space-trimmed synonym part, or the
        whole-subpart form for a combined submission value.

        ``case_sensitive=False`` folds Unicode uppercase. ``TypeError`` for a
        non-``DefineMetadata`` define, a non-``bool`` flag, or a malformed package
        sequence; ``ValueError`` for a capacity limit.

        Args:
            define: :class:`~core_rs.DefineMetadata` input to query.
            packages: Loaded :class:`~core_rs.CtMetadata` packages to query.
            case_sensitive: Whether matching compares case-sensitively.

        Returns:
            The sorted ``"<list name> (<list C-code>): <extension>"`` strings.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a capacity limit is exceeded.
        """
        if not isinstance(define, DefineMetadata):
            raise TypeError(
                f"define must be a DefineMetadata, got {type(define).__name__}"
            )
        if not isinstance(case_sensitive, bool):
            raise TypeError(
                f"case_sensitive must be a bool, got {type(case_sensitive).__name__}"
            )
        return _define_extended_terms_in_ct(
            define, _ct_packages(packages), case_sensitive=case_sensitive
        )

    @staticmethod
    def valid_codelist_dates(
        package_ids: Sequence[str],
        *,
        standard: "str | None" = None,
        ct_package_types: "Sequence[str] | None" = None,
    ) -> list[str]:
        """The deduplicated, chronologically sorted publication dates of the listed
        packages whose family is selected — ``ct_package_types`` when given (``[]``
        selects nothing), otherwise ``standard`` mapped to its CT family
        (``"sdtmig"``→``"sdtm"`` and so on).

        ``TypeError`` for a malformed sequence, ``ValueError`` for a malformed id or a
        missing standard.

        Args:
            package_ids: CT package identifiers whose publication dates are collected.
            standard: Standard name mapped to its CT family when ``ct_package_types`` is
                omitted.
            ct_package_types: CT package families to select; ``[]`` selects nothing.

        Returns:
            The deduplicated package publication dates in chronological order.

        Raises:
            TypeError: If a Python argument has an unsupported type.
            ValueError: If a package id is malformed or the standard is missing.
        """
        return _valid_codelist_dates(
            _strings(package_ids),
            standard=standard,
            package_types=(
                None if ct_package_types is None else _strings(ct_package_types)
            ),
        )


def _require_library(library: "LibraryMetadata") -> "LibraryMetadata":
    """The loaded CDISC Library the standalone list queries read — anything else is a
    signature error.
    """
    if not isinstance(library, LibraryMetadata):
        raise TypeError(
            f"library must be a LibraryMetadata, got {type(library).__name__}"
        )
    return library


def _ct_packages(packages: "Sequence[CtMetadata]") -> list:
    """The package sequence as a list after type validation — a string or a
    non-`CtMetadata` item is a signature error.
    """
    if isinstance(packages, (str, bytes)) or not isinstance(packages, Iterable):
        raise TypeError(
            f"packages must be a sequence of CtMetadata, got {type(packages).__name__}"
        )
    items = list(packages)
    for item in items:
        if not isinstance(item, CtMetadata):
            raise TypeError(
                f"packages entries must be CtMetadata, got {type(item).__name__}"
            )
    return items


def _condition_map(
    condition: "Mapping[str, str | None]",
) -> "Iterable[tuple[str, str | None]]":
    """One condition clause map's items — a non-mapping clause or a non-`str`/`None` key
    or value is a signature error.
    """
    if not isinstance(condition, Mapping):
        raise TypeError(
            f"ct_conditions entries must be mappings, got {type(condition).__name__}"
        )
    for key, value in condition.items():
        if not isinstance(key, str) or (value is not None and not isinstance(value, str)):
            raise TypeError("ct_conditions keys must be str and values str or None")
    return condition.items()

"""Evaluate CDISC Open Rules and custom YAML rules against Arrow tables."""

from importlib.metadata import PackageNotFoundError, version as _package_version

try:
    __version__ = _package_version("core_rs")
except PackageNotFoundError:
    __version__ = "0.1.0"

from bisect import bisect_left
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
import os

from pyarrow import Table

from . import operations
from ._check import BooleanLogic, Operator, Plan, _operation_id
from ._core_rs import (
    CtMetadata,
    DefineMetadata,
    DomainCondition,
    ExternalDictionary,
    LibraryMetadata,
    ReferenceData,
    ScopeContext,
    StfMetadata,
    _domain_table,
    _evaluate_built,
    _evaluate_rule,
    _read_dataset,
    _Match,
    _Rule,
    _Scope,
)
from ._operations import (
    Operations,
    _metadata_schema,
    _schema_attribute,
)
from .operations import OperationRef as _OperationRef
from ._result import (
    DatasetFinding,
    DatasetReport,
    DefineDatasetFinding,
    DefineItemOrigin,
    DefinePresenceReport,
    Diagnostic,
    GroupFinding,
    RecordFinding,
    RuleAuthorityReference,
    RuleEvaluationResult,
    RuleMetadata,
    StudyFinding,
    StudyReason,
    StudyReport,
    VariableFinding,
)

__all__ = [
    "BasicMatch",
    "BooleanLogic",
    "CtMetadata",
    "DatasetFinding",
    "DatasetReport",
    "DefineDatasetFinding",
    "DefineItemOrigin",
    "DefineMetadata",
    "DefinePresenceReport",
    "Diagnostic",
    "DomainCondition",
    "DomainTable",
    "domain_table",
    "ExternalDictionary",
    "GroupFinding",
    "LibraryMetadata",
    "Operator",
    "Operations",
    "operations",
    "Plan",
    "RecordFinding",
    "ReferenceData",
    "Rule",
    "RuleAuthorityReference",
    "RuleEvaluationResult",
    "RuleMetadata",
    "Scope",
    "ScopeContext",
    "StfMetadata",
    "StudyFinding",
    "StudyReason",
    "StudyReport",
    "VariableFinding",
    "evaluate_rule",
    "read_dataset",
    "__version__",
]


# Recognized Arrow schema metadata keys, in entry-tuple order
# `(name, domain, dataset_class, file_name)`; all other keys are
# ignored.
_RECOGNIZED_METADATA = (b"name", b"domain", b"dataset_class", b"file_name")


def _entry(index: int, table: Table) -> tuple:
    """The private `(id, name, domain, dataset_class, file_name, schema)` entry for one
    input table, identified by its input position. The schema is the metadata-only
    view — fields plus recognized top-level and ``label`` attributes — the engine's
    metadata rules read.
    """
    schema_metadata = table.schema.metadata
    return (
        str(index),
        *(
            _schema_attribute(schema_metadata, key)
            for key in _RECOGNIZED_METADATA
        ),
        _metadata_schema(table.schema),
    )


def _name_list(value, field: str) -> "list[str] | None":
    """One selector list argument — a non-string sequence of ``str``. ``None`` passes
    through; names themselves validate in Rust.
    """
    if value is None:
        return None
    if isinstance(value, (str, bytes)) or not isinstance(value, Sequence):
        raise TypeError(f"{field} must be a sequence of str, got {type(value).__name__}")
    return list(value)


def _output_list(value) -> list[str] | None:
    names = _name_list(value, "output_variables")
    return None if names is None else [_operation_id(name) for name in names]


def _submission_entries(table: "Sequence[Table | DomainTable]") -> "tuple[list, dict]":
    """Normalize a submission input into entry tuples and the positional ``id → table``
    map — the same shape ``evaluate_rule`` and ``Rule.evaluate`` feed the engine.
    """
    if isinstance(table, (Table, DomainTable)):
        raise TypeError(
            "table must be a sequence of pyarrow.Table or DomainTable; "
            "wrap a single table as [table]"
        )
    if isinstance(table, (str, bytes, Mapping)) or not isinstance(table, Sequence):
        raise TypeError("table must be a sequence of pyarrow.Table or DomainTable")
    entries = []
    tables = {}
    for index, item in enumerate(table):
        if isinstance(item, DomainTable):
            item = item.table
        elif not isinstance(item, Table):
            raise TypeError(
                "submission entries must be pyarrow.Table or DomainTable, "
                f"got {type(item).__name__}"
            )
        entries.append(_entry(index, item))
        tables[str(index)] = item
    return entries, tables


@dataclass(frozen=True)
class DomainTable:
    """An Arrow table together with the source positions of its rows.

    A domain table is produced by :func:`~core_rs.domain_table` when split input
    tables are combined into one logical domain. Row order follows the input sequence,
    and the original Arrow buffers are shared where possible. The table participates
    in the Arrow PyCapsule stream protocol through ``__arrow_c_stream__``, so
    ``pyarrow.table(domain_table)`` converts it to a ``pyarrow.Table`` while preserving
    schema metadata. `core_rs` APIs that accept tables also accept ``DomainTable``
    directly.

    Attributes:
        table: The combined ``pyarrow.Table``.
    """

    table: Table
    _batches: tuple[tuple[int, int, int], ...]

    def __arrow_c_stream__(self, requested_schema=None):
        """Export the combined table through the Arrow PyCapsule stream protocol."""
        return self.table.__arrow_c_stream__(requested_schema=requested_schema)

    def source_row(self, row_number: int) -> tuple[int, int]:
        """Resolve a row in the combined table to its original input position.

        Args:
            row_number: One-based row number in ``table``.

        Returns:
            A ``(input_index, source_row)`` pair. ``input_index`` is the zero-based
            position of the source table in the original input sequence, and
            ``source_row`` is the one-based row number within that source table.

        Raises:
            IndexError: If ``row_number`` is outside the combined table.
        """
        if not 1 <= row_number <= self.table.num_rows:
            raise IndexError("domain table row number is out of range")
        batch = bisect_left(self._batches, row_number, key=lambda entry: entry[0])
        _, input_index, source_start = self._batches[batch]
        previous_end = self._batches[batch - 1][0] if batch else 0
        return input_index, source_start + row_number - previous_end


def read_dataset(path: "str | os.PathLike[str]", *, empty_to_null: bool = True) -> Table:
    """Read a supported dataset file as a ``pyarrow.Table``.

    Supported formats are XPT v5 (``.xpt``), Dataset-JSON v1.0 or v1.1 JSON (``.json``),
    Dataset-JSON v1.1 NDJSON (``.ndjson``), and gzip-compressed Dataset-JSON v1.1 NDJSON
    (``.dsjc``). The returned table preserves the reader's Arrow types, including
    ``float64``, ``int64``, ``float32``, ``decimal128``, ``bool``, and ``string``
    columns. Typed zero-row datasets keep their declared schema.

    Variable metadata such as ``label``, ``length``, and ``targetDataType`` is preserved
    as Arrow field metadata. Dataset metadata is preserved as Arrow schema metadata,
    including ``name``, ``domain``, ``file_name``, ``file_size``, ``itemGroupOID``,
    ``dataset_kind``, and ``parent_domain`` when available. Dataset-JSON ``label``,
    ``studyOID``, and ``metaDataRef`` are also preserved when present. The ``domain``,
    ``dataset_kind``, and ``parent_domain`` entries are derived using the same inventory
    rules as the command-line validator and can be passed directly to
    :func:`~core_rs.evaluate_rule`.

    For Dataset-JSON input, the default ``empty_to_null=True`` converts an exact JSON
    empty string in string-like or decimal columns to Arrow null, matching ``dsjframe``.
    Whitespace-only strings are preserved, and XPT v5 missing-value semantics are
    unchanged. With ``empty_to_null=False``, empty strings in string-like columns remain
    distinct from null, while an empty string in a decimal column is rejected as invalid
    decimal text.

    Args:
        path: Dataset file path as a string or path-like object.
        empty_to_null: Whether exact empty strings in Dataset-JSON string-like or
            decimal columns become Arrow nulls.

    Returns:
        The dataset as a ``pyarrow.Table`` with preserved field and schema metadata.

    Raises:
        TypeError: If ``path`` or ``empty_to_null`` has an unsupported Python type.
        OSError: If the file is missing or unreadable.
        ValueError: If the extension is unsupported or the dataset file is malformed or
            invalid.
    """
    return _read_dataset(os.fspath(path), empty_to_null)


def domain_table(
    tables: "Table | DomainTable | Sequence[Table | DomainTable]",
    *,
    domain: "str | None" = None,
    dataset_class: "str | None" = None,
) -> DomainTable:
    """Combine the tables of one logical domain in input order.

    Explicit ``domain`` and ``dataset_class`` declarations supply missing metadata and
    must agree with metadata already present on the inputs. Existing Arrow buffers are
    shared where possible.

    Args:
        tables: One ``pyarrow.Table`` or :class:`~core_rs.DomainTable`, or a sequence
            of them, belonging to the same logical domain.
        domain: Optional explicit domain metadata.
        dataset_class: Optional explicit dataset-class metadata.

    Returns:
        A :class:`~core_rs.DomainTable` containing the combined rows and their source
        positions.

    Raises:
        TypeError: If ``tables`` is not a table or a sequence of tables.
        ValueError: If explicit metadata conflicts with the supplied inputs or the
            tables cannot form one domain.
    """
    entries, inputs = _submission_entries(
        [tables] if isinstance(tables, (Table, DomainTable)) else tables
    )
    table, batches = _domain_table(entries, inputs, domain, dataset_class)
    return DomainTable(table, tuple(batches))


def _evaluate(
    native_source, table, evaluator, references=None
) -> RuleEvaluationResult:
    """Normalize ``table``, run the native evaluator for one rule source — YAML text or
    a built rule — and wrap the payload.
    """
    entries, tables = _submission_entries(table)
    return RuleEvaluationResult._from(evaluator(native_source, entries, tables, references))


class Scope:
    """Class, domain, use-case, and split-dataset applicability for a code-built rule.

    ``Scope()`` applies to every dataset. Keyword lists select classes and domains by
    canonical name. ``classes_include`` and ``classes_exclude`` are mutually exclusive;
    domain inclusion and exclusion are independent, with exclusion winning. ``ALL`` is
    valid only as the sole entry of its list. Unknown names, empty lists, malformed
    selectors, and unsupported derived selectors are definition errors reported when the
    owning rule is evaluated.

    ``use_cases`` contains ``Use Case`` tokens such as ``INDH``, ``PROD``, ``NONCLIN``,
    or ``ANALYSIS``. They constrain applicability only when evaluation references
    declare a TIG :class:`~core_rs.ScopeContext`; under the default non-TIG context they
    do not filter datasets.

    ``include_split_datasets`` controls declared split datasets. ``True`` widens domain
    inclusion by declared split ``dataset_kind`` metadata, while ``False`` excludes
    declared split datasets. Tables declare ``dataset_kind`` and ``parent_domain``
    through Arrow schema metadata.

    ``subclasses_include``/``subclasses_exclude`` match the declared ``subclass``
    schema metadata exactly; ``data_structures_include``/``data_structures_exclude``
    match the declared ``data_structure`` metadata, such as
    ``SUBJECT LEVEL ANALYSIS DATASET``; ``datasets_include``/``datasets_exclude`` match
    plain names against the dataset ``name`` — falling back to its ``domain`` — and the
    derived tokens (``SUPP--``, ``SQ--``, ``AP--``, ``SPLIT DATASETS``,
    ``AP SPLIT DATASETS``) against the declared kind;
    ``dataset_or_domain_include``/``dataset_or_domain_exclude`` match plain names
    against the dataset ``name``, ``domain``, or ``itemGroupOID``. Exclusion wins over
    inclusion everywhere.
    """

    __slots__ = ("_native",)

    def __init__(
        self,
        *,
        classes_include=None,
        classes_exclude=None,
        domains_include=None,
        domains_exclude=None,
        use_cases=None,
        include_split_datasets=None,
        subclasses_include=None,
        subclasses_exclude=None,
        data_structures_include=None,
        data_structures_exclude=None,
        datasets_include=None,
        datasets_exclude=None,
        dataset_or_domain_include=None,
        dataset_or_domain_exclude=None,
    ) -> None:
        if include_split_datasets is not None and not isinstance(
            include_split_datasets, bool
        ):
            raise TypeError(
                f"include_split_datasets must be bool, "
                f"got {type(include_split_datasets).__name__}"
            )
        self._native = _Scope(
            classes_include=_name_list(classes_include, "classes_include"),
            classes_exclude=_name_list(classes_exclude, "classes_exclude"),
            domains_include=_name_list(domains_include, "domains_include"),
            domains_exclude=_name_list(domains_exclude, "domains_exclude"),
            use_cases=_name_list(use_cases, "use_cases"),
            include_split_datasets=include_split_datasets,
            subclasses_include=_name_list(subclasses_include, "subclasses_include"),
            subclasses_exclude=_name_list(subclasses_exclude, "subclasses_exclude"),
            data_structures_include=_name_list(
                data_structures_include, "data_structures_include"
            ),
            data_structures_exclude=_name_list(
                data_structures_exclude, "data_structures_exclude"
            ),
            datasets_include=_name_list(datasets_include, "datasets_include"),
            datasets_exclude=_name_list(datasets_exclude, "datasets_exclude"),
            dataset_or_domain_include=_name_list(
                dataset_or_domain_include, "dataset_or_domain_include"
            ),
            dataset_or_domain_exclude=_name_list(
                dataset_or_domain_exclude, "dataset_or_domain_exclude"
            ),
        )


def _key_pairs(keys) -> list[tuple[str, str]]:
    """Normalize one Match Datasets key sequence."""
    pairs = []
    if isinstance(keys, (str, bytes)) or not isinstance(keys, Sequence):
        raise TypeError(
            f"keys must be a sequence of (left, right) str pairs, "
            f"got {type(keys).__name__}"
        )
    for pair in keys:
        if (
            isinstance(pair, (str, bytes))
            or not isinstance(pair, Sequence)
            or len(pair) != 2
            or any(not isinstance(side, str) for side in pair)
        ):
            raise TypeError("keys must be a sequence of (left, right) str pairs")
        pairs.append((pair[0], pair[1]))
    return pairs


class BasicMatch:
    """One Match Datasets declaration for a code-built rule.

    A match names the right-side dataset, the ordered ``(left, right)`` join-key column
    pairs, and the join kind. The name resolves against submitted dataset ``name``
    metadata. Shared-key joins use equal names on both sides. Key and match-name
    validation that depends on the rule definition or submission is reported when the
    owning rule is evaluated.

    Use :meth:`~core_rs.BasicMatch.relrec`, :meth:`~core_rs.BasicMatch.supplemental`, or
    :meth:`~core_rs.BasicMatch.child` for relationship, supplemental-qualifier, and
    child-dataset pairings.
    """

    __slots__ = ("_native",)

    def __init__(self, name: str, keys, *, join: str = "inner") -> None:
        self._native = _Match(name, _key_pairs(keys), join)

    @classmethod
    def relrec(cls, *, wildcard: "str | None" = None) -> "BasicMatch":
        """Create a RELREC relationship pairing.

        Args:
            wildcard: ``None`` or ``**`` for the default pattern, ``__`` for the
                explicit placeholder, or a concrete domain such as ``PC`` restricting
                the pairing.

        Returns:
            A :class:`~core_rs.BasicMatch` describing the RELREC pairing. Keys and join
            type are derived by that pairing.

        Raises:
            TypeError: If ``wildcard`` is not a string or ``None``.
        """
        if wildcard is not None and not isinstance(wildcard, str):
            raise TypeError(
                f"wildcard must be str or None, got {type(wildcard).__name__}"
            )
        return cls._wrap(_Match.relrec(wildcard=wildcard))

    @classmethod
    def supplemental(cls, name: str) -> "BasicMatch":
        """Create a supplemental-qualifier pivot.

        Args:
            name: Supplemental dataset name, such as a ``SUPP--`` dataset selector
                resolved by the engine.

        Returns:
            A :class:`~core_rs.BasicMatch` using the fixed ``USUBJID`` key pair.

        Raises:
            TypeError: If ``name`` is not a string.
        """
        if not isinstance(name, str):
            raise TypeError(f"name must be str, got {type(name).__name__}")
        return cls._wrap(_Match.supplemental(name))

    @classmethod
    def child(cls, names, keys) -> "BasicMatch":
        """Create one or more child-dataset pairings.

        Args:
            names: Non-string sequence of child selectors, such as ``SUPP--``,
                ``RELREC``, or ``CO``.
            keys: Explicit shared-key pairs declared by the YAML child form.

        Returns:
            A :class:`~core_rs.BasicMatch` for the child pairing. Join type is derived
            by the child driver.

        Raises:
            TypeError: If ``names`` or ``keys`` has an unsupported Python shape.
        """
        names = _name_list(names, "names")
        return cls._wrap(_Match.child(names, _key_pairs(keys)))

    @classmethod
    def _wrap(cls, native) -> "BasicMatch":
        instance = cls.__new__(cls)
        instance._native = native
        return instance


def _operation_list(value) -> list[_OperationRef]:
    if isinstance(value, (str, bytes)) or not isinstance(value, Sequence):
        raise TypeError(
            f"operations must be a sequence of OperationRef, "
            f"got {type(value).__name__}"
        )
    items = list(value)
    for operation in items:
        if not isinstance(operation, _OperationRef):
            raise TypeError(
                "operations must be a sequence of OperationRef, "
                f"got {type(operation).__name__}"
            )
    return items


def _from_plan(
    *,
    check,
    message,
    sensitivity,
    output_variables,
    rule_id,
    scope,
    basic_match,
    operations,
    metadata,
    grouping_variables=(),
) -> "Rule":
    """The shared constructor behind the `Rule` factories built on a check `Plan`:
    argument-type validation plus the native `_Rule.record_data` call — ``metadata``
    selects the rule kind (`None` Record Data, ``"dataset"``/``"variable"`` the
    metadata checks).
    """
    if not isinstance(check, Plan):
        raise TypeError(f"check must be a Plan, got {type(check).__name__}")
    if scope is not None and not isinstance(scope, Scope):
        raise TypeError(
            f"scope must be a Scope or None, got {type(scope).__name__}"
        )
    if basic_match is not None and not isinstance(basic_match, BasicMatch):
        raise TypeError(
            "basic_match must be a BasicMatch or None, "
            f"got {type(basic_match).__name__}"
        )
    return Rule._wrap(
        _Rule.record_data(
            check=check,
            message=message,
            sensitivity=sensitivity,
            output_variables=_output_list(output_variables),
            rule_id=rule_id,
            scope=scope._native if scope is not None else None,
            basic_match=basic_match._native if basic_match is not None else None,
            operations=_operation_list(operations),
            metadata=metadata,
            grouping_variables=_name_list(grouping_variables, "grouping_variables"),
        )
    )


class Rule:
    """A reusable code-built rule evaluated by the same engine as YAML rules.

    Instances are created with the factory methods for supported rule types.
    Construction stores the definition without evaluating it. Definition validation
    happens on each evaluation, so an invalid rule reports ``error`` or ``unsupported``
    in its :class:`~core_rs.RuleEvaluationResult` rather than raising during
    construction.
    """

    __slots__ = ("_native",)

    def __init__(self) -> None:
        raise TypeError(
            "use a Rule factory method to construct a rule"
        )

    @staticmethod
    def record_data(
        *,
        check: Plan,
        message: str,
        sensitivity: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        basic_match: "BasicMatch | None" = None,
        operations=(),
        grouping_variables=(),
    ) -> "Rule":
        """Build a Record Data rule from a check plan.

        The check tree evaluates submitted rows and must be rooted at a Boolean group
        rather than a bare leaf. At ``group`` sensitivity, failing rows fold into one
        finding per ``grouping_variables`` key. Match Datasets declarations can join
        rows from another dataset, and operation declarations can be referenced through
        their ``$id`` names where the adopted rule shape supports them.

        Args:
            check: :class:`~core_rs.Plan` rooted at a Boolean group.
            message: Finding message.
            sensitivity: ``record``, ``dataset``, or ``group``.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            basic_match: Optional :class:`~core_rs.BasicMatch` join declaration.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations.
            grouping_variables: Grouping key columns for ``group`` sensitivity.

        Returns:
            A reusable :class:`~core_rs.Rule`.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity=sensitivity,
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=basic_match,
            operations=operations,
            metadata=None,
            grouping_variables=grouping_variables,
        )

    @staticmethod
    def dataset_metadata(
        *,
        check: Plan,
        message: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        operations=(),
    ) -> "Rule":
        """Build a Dataset Metadata Check rule.

        The check evaluates dataset-level submission metadata such as ``dataset_name``
        and ``dataset_size`` without loading table rows. The sensitivity is fixed to
        ``dataset``. A target-local ``record_count`` operation may feed a scalar count
        check over the dataset's row total.

        Args:
            check: :class:`~core_rs.Plan` over dataset metadata columns.
            message: Finding message.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations.

        Returns:
            A reusable :class:`~core_rs.Rule`.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity="dataset",
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=operations,
            metadata="dataset",
        )

    @staticmethod
    def variable_metadata(
        *,
        check: Plan,
        message: str,
        sensitivity: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        operations=(),
    ) -> "Rule":
        """Build a Variable Metadata Check rule.

        The check evaluates one projected row per submitted Arrow field, exposing the
        variable name, one-based order, label, size, and data type supported by this
        rule form. Record sensitivity produces one finding per failing variable; dataset
        sensitivity folds them into one dataset finding.

        Args:
            check: :class:`~core_rs.Plan` over variable metadata columns.
            message: Finding message.
            sensitivity: ``record`` or ``dataset``.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations.

        Returns:
            A reusable :class:`~core_rs.Rule`.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity=sensitivity,
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=operations,
            metadata="variable",
        )

    @staticmethod
    def dataset_contents_against_define(
        *,
        check: Plan,
        message: str,
        sensitivity: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        operations=(),
    ) -> "Rule":
        """Build a Dataset Contents Check against Define XML rule.

        The check evaluates the dataset-contents projection, including the ``--TERM``,
        ``--TESTCD``, and ``--TRT`` sentinel contract. Evaluation requires
        :class:`~core_rs.ReferenceData` carrying the parsed Define-XML document.

        Args:
            check: :class:`~core_rs.Plan` over the dataset-contents projection.
            message: Finding message.
            sensitivity: Reporting sensitivity supported by this rule form.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations.

        Returns:
            A reusable :class:`~core_rs.Rule`.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity=sensitivity,
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=operations,
            metadata="dataset_contents_define",
        )

    @staticmethod
    def variable_metadata_against_define(
        *,
        check: Plan,
        message: str,
        sensitivity: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
    ) -> "Rule":
        """Build a Variable Metadata Check against Define XML rule.

        The check evaluates one row per submitted or expected variable, joining Arrow
        schema metadata to the dataset's resolved Define-XML ``ItemGroupDef``. The
        dataset resolves by ``itemGroupOID`` schema metadata first and then by
        case-insensitive dataset name. Evaluation requires
        :class:`~core_rs.ReferenceData` carrying the parsed Define-XML document.

        Args:
            check: :class:`~core_rs.Plan` over submitted and Define variable metadata.
            message: Finding message.
            sensitivity: ``record`` or ``dataset``.
            output_variables: Ordered output column names.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.

        Returns:
            A reusable :class:`~core_rs.Rule`.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity=sensitivity,
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=(),
            metadata="variable_define",
        )

    @staticmethod
    def variable_metadata_against_library(
        *,
        check: Plan,
        message: str,
        sensitivity: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
    ) -> "Rule":
        """Build a Variable Metadata Check against Library Metadata rule.

        The check evaluates one row per submitted variable, joining schema metadata to
        variables resolved through the selected Library implementation guide and model.
        The dataset domain comes from explicit metadata; IG variables take precedence
        over model variables, with documented class and wildcard fallback rules.
        Evaluation requires :class:`~core_rs.ReferenceData` carrying the selected
        library.

        Args:
            check: :class:`~core_rs.Plan` over submitted and Library variable metadata.
            message: Finding message.
            sensitivity: ``record`` or ``dataset``.
            output_variables: Ordered output column names.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.

        Returns:
            A reusable :class:`~core_rs.Rule`.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity=sensitivity,
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=(),
            metadata="variable_library",
        )

    @staticmethod
    def value_against_define_variable(
        *,
        check: Plan,
        message: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        operations=(),
    ) -> "Rule":
        """Build a Value Check against Define XML Variable rule.

        The rule scans submitted cells in a record-sensitivity row space containing the
        variable name, cell value, and one-based row number. Define attributes are
        exposed through compatible typed operations and output columns. Evaluation
        requires :class:`~core_rs.ReferenceData` carrying the parsed Define-XML
        document.

        Args:
            check: :class:`~core_rs.Plan` over the projected cell rows.
            message: Finding message.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations.

        Returns:
            A reusable :class:`~core_rs.Rule` with fixed ``record`` sensitivity.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity="record",
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=operations,
            metadata="cell_define",
        )

    @staticmethod
    def variable_metadata_against_define_library(
        *,
        check: Plan,
        message: str,
        sensitivity: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        operations=(),
    ) -> "Rule":
        """Build a Variable Metadata Check against Define XML and Library Metadata rule.

        The check evaluates the submitted-or-expected variable projection joined to both
        Define-XML and Library metadata. Evaluation requires
        :class:`~core_rs.ReferenceData` carrying both the parsed Define-XML document and
        the selected library.

        Args:
            check: :class:`~core_rs.Plan` over the combined metadata projection.
            message: Finding message.
            sensitivity: Reporting sensitivity supported by this rule form.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations.

        Returns:
            A reusable :class:`~core_rs.Rule`.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity=sensitivity,
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=operations,
            metadata="variable_define_library",
        )

    @staticmethod
    def define_item_metadata(
        *,
        check: Plan,
        message: str,
        sensitivity: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        operations=(),
    ) -> "Rule":
        """Build a Define Item Metadata Check rule.

        The check evaluates the resolved ``ItemGroupDef`` item-reference projection from
        Define-XML. The projection is schema-only unless an operation explicitly reads a
        table. Evaluation requires :class:`~core_rs.ReferenceData` carrying the parsed
        Define-XML document.

        Args:
            check: :class:`~core_rs.Plan` over Define item metadata.
            message: Finding message.
            sensitivity: Reporting sensitivity supported by this rule form.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations.

        Returns:
            A reusable :class:`~core_rs.Rule`.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity=sensitivity,
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=operations,
            metadata="define_item",
        )

    @staticmethod
    def define_item_metadata_against_library(
        *,
        check: Plan,
        message: str,
        sensitivity: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        operations=(),
    ) -> "Rule":
        """Build a Define Item Metadata Check against Library Metadata rule.

        The check joins the Define-XML item-reference projection to Library variable and
        controlled-terminology metadata. Evaluation requires
        :class:`~core_rs.ReferenceData` carrying the parsed Define-XML document and
        selected library.

        Args:
            check: :class:`~core_rs.Plan` over the joined metadata projection.
            message: Finding message.
            sensitivity: Reporting sensitivity supported by this rule form.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations.

        Returns:
            A reusable :class:`~core_rs.Rule`.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity=sensitivity,
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=operations,
            metadata="define_item_library",
        )

    @staticmethod
    def value_against_library_metadata(
        *,
        check: Plan,
        message: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        operations=(),
    ) -> "Rule":
        """Build a Value Check against Library Metadata rule.

        The rule scans cells of variables linked to controlled terminology through
        Library metadata. Unlinked or ambiguously linked variables cannot satisfy the
        adopted codelist conjunction. Evaluation requires the appropriate Library and
        controlled-terminology references.

        Args:
            check: :class:`~core_rs.Plan` over the projected cell rows.
            message: Finding message.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations.

        Returns:
            A reusable :class:`~core_rs.Rule` with fixed ``record`` sensitivity.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity="record",
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=operations,
            metadata="cell_library",
        )

    @staticmethod
    def value_with_dataset_metadata(
        *,
        check: Plan,
        message: str,
        sensitivity: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        operations=(),
    ) -> "Rule":
        """Build a Value Check with Dataset Metadata rule.

        Selector leaves choose submitted schema fields, and value leaves evaluate their
        selected cells together with dataset-level metadata.

        Args:
            check: :class:`~core_rs.Plan` over the projected cell rows.
            message: Finding message.
            sensitivity: Reporting sensitivity supported by this rule form.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations.

        Returns:
            A reusable :class:`~core_rs.Rule`.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity=sensitivity,
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=operations,
            metadata="cell_dataset_metadata",
        )

    @staticmethod
    def value_with_variable_metadata(
        *,
        check: Plan,
        message: str,
        sensitivity: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        operations=(),
        grouping_variables=(),
    ) -> "Rule":
        """Build a Value Check with Variable Metadata rule.

        Selector leaves choose submitted fields by variable metadata, and value leaves
        evaluate their cells or per-variable lengths. Record and documented group forms
        are implemented; unsupported sensitivity shapes are reported at evaluation.

        Args:
            check: :class:`~core_rs.Plan` over the projected cell rows.
            message: Finding message.
            sensitivity: Reporting sensitivity supported by this rule form.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations.
            grouping_variables: Grouping key columns for the adopted grouped form.

        Returns:
            A reusable :class:`~core_rs.Rule`.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity=sensitivity,
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=operations,
            metadata="cell_variable_metadata",
            grouping_variables=grouping_variables,
        )

    @staticmethod
    def value_against_define_vlm(
        *,
        check: Plan,
        message: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        operations=(),
    ) -> "Rule":
        """Build a Value Check against Define XML VLM rule.

        The rule evaluates submitted cells against value-level metadata resolved from
        the parsed Define-XML document. Evaluation requires
        :class:`~core_rs.ReferenceData` carrying that document.

        Args:
            check: :class:`~core_rs.Plan` over the projected cell rows.
            message: Finding message.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations.

        Returns:
            A reusable :class:`~core_rs.Rule` with fixed ``record`` sensitivity.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity="record",
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=operations,
            metadata="cell_define_vlm",
        )

    @staticmethod
    def domain_presence_against_define(
        *,
        check: Plan,
        message: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        operations=(),
    ) -> "Rule":
        """Build a Domain Presence Check against Define XML rule.

        Evaluation is submission-wide and compares the submitted dataset inventory with
        Define-XML ``ItemGroupDef`` declarations. Table bodies are not required for
        presence itself. Evaluation requires :class:`~core_rs.ReferenceData` carrying
        the parsed Define-XML document.

        Args:
            check: :class:`~core_rs.Plan` over the presence projection.
            message: Finding message.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations.

        Returns:
            A reusable :class:`~core_rs.Rule` with fixed ``record`` sensitivity.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity="record",
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=operations,
            metadata="domain_presence_define",
        )

    @staticmethod
    def global_value_with_variable_metadata(
        *,
        check: Plan,
        message: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        operations=(),
        grouping_variables=(),
    ) -> "Rule":
        """Build a Global Value Check with Variable Metadata rule.

        The rule folds per-dataset variable-length summaries into submission-global
        keyed aggregates and reports grouped per-variable results. Its sensitivity is
        fixed to ``group``.

        Args:
            check: :class:`~core_rs.Plan` over the global projection.
            message: Finding message.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations.
            grouping_variables: Grouping key columns for the grouped result.

        Returns:
            A reusable :class:`~core_rs.Rule`.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity="group",
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=operations,
            metadata="global_variable_length",
            grouping_variables=grouping_variables,
        )

    @staticmethod
    def stf_metadata(
        *,
        check: Plan,
        message: str,
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
    ) -> "Rule":
        """Build an STF Metadata Check rule.

        The rule projects file-tag rows from the supplied STF document and evaluates
        once per submission at study sensitivity. Evaluation requires
        :class:`~core_rs.ReferenceData` carrying the parsed STF reference.

        Args:
            check: :class:`~core_rs.Plan` over STF file-tag metadata.
            message: Finding message.
            output_variables: Ordered output column names.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.

        Returns:
            A reusable :class:`~core_rs.Rule` with fixed ``study`` sensitivity.

        Raises:
            TypeError: If a Python argument has an unsupported type.
        """
        return _from_plan(
            check=check,
            message=message,
            sensitivity="study",
            output_variables=output_variables,
            rule_id=rule_id,
            scope=scope,
            basic_match=None,
            operations=(),
            metadata="stf",
        )

    @staticmethod
    def domain_presence(
        *,
        check: DomainCondition,
        message: str,
        sensitivity: str = "dataset",
        output_variables=(),
        rule_id: "str | None" = None,
        scope: "Scope | None" = None,
        operations=(),
    ) -> "Rule":
        """Build a Domain Presence Check rule from a domain-condition tree.

        The condition tree is evaluated against the submission's dataset inventory and
        never reads table rows. At dataset sensitivity, each dataset reports presence
        outcomes. At study sensitivity, the adopted published shape is decided once over
        the whole inventory and reported in :attr:`~core_rs.RuleEvaluationResult.study`.

        Args:
            check: :class:`~core_rs.DomainCondition` tree rooted at a Boolean group.
            message: Finding message.
            sensitivity: ``dataset`` or ``study``.
            output_variables: Ordered output column names or declared operation ids.
            rule_id: Optional identifier copied to the result.
            scope: Optional :class:`~core_rs.Scope`; omitted means all datasets.
            operations: Sequence of :class:`~core_rs.operations.OperationRef`
                declarations whose ids may be used by supported presence leaves and
                outputs.

        Returns:
            A reusable :class:`~core_rs.Rule`.

        Raises:
            TypeError: If ``check``, ``scope``, or an operation declaration has the
                wrong Python type.
            ValueError: If ``sensitivity`` is not ``dataset`` or ``study``.
        """
        if sensitivity not in ("dataset", "study"):
            raise ValueError(
                f"sensitivity must be 'dataset' or 'study', got {sensitivity!r}"
            )
        if not isinstance(check, DomainCondition):
            raise TypeError(
                f"check must be a DomainCondition, got {type(check).__name__}"
            )
        if scope is not None and not isinstance(scope, Scope):
            raise TypeError(
                f"scope must be a Scope or None, got {type(scope).__name__}"
            )
        return Rule._wrap(
            _Rule.domain_presence(
                check=check,
                message=message,
                sensitivity=sensitivity,
                output_variables=_output_list(output_variables),
                rule_id=rule_id,
                scope=scope._native if scope is not None else None,
                operations=_operation_list(operations),
            )
        )

    @classmethod
    def _wrap(cls, native) -> "Rule":
        rule = cls.__new__(cls)
        rule._native = native
        return rule

    def evaluate(
        self,
        table: "Sequence[Table | DomainTable]",
        *,
        references: "ReferenceData | None" = None,
    ) -> RuleEvaluationResult:
        """Evaluate this rule against a submission sequence.

        Every ``pyarrow.Table`` or :class:`~core_rs.DomainTable` in the sequence is a
        submitted dataset, even when the sequence contains one table. Arrow schema
        metadata supplies each entry's ``name``, ``domain``, ``dataset_class``, and
        ``file_name``. Reports align with input order, including excluded ``skip`` and
        undecidable ``incomplete`` entries.

        Args:
            table: Sequence of ``pyarrow.Table`` or :class:`~core_rs.DomainTable`
                entries. Wrap one table as ``[table]``; a bare ``pyarrow.Table`` or
                :class:`~core_rs.DomainTable` raises ``TypeError``.
            references: Optional :class:`~core_rs.ReferenceData` carrying Define-XML,
                Library, controlled-terminology, and other reference inputs.

        Returns:
            A :class:`~core_rs.RuleEvaluationResult` describing execution status,
            reports, findings, and diagnostics.

        Raises:
            TypeError: If an argument or submission entry has the wrong Python type.
            ValueError: If an Arrow stream for an in-scope table cannot be imported or
                read.
        """
        if references is not None and not isinstance(references, ReferenceData):
            raise TypeError(
                "references must be a ReferenceData or None, "
                f"got {type(references).__name__}"
            )
        return _evaluate(
            self._native,
            table,
            _evaluate_built,
            references,
        )


def evaluate_rule(
    rule_yaml: str,
    table: "Sequence[Table | DomainTable]",
    *,
    references: "ReferenceData | None" = None,
    format: str = "cdisc",
) -> RuleEvaluationResult:
    """Evaluate one YAML rule against a whole submission.

    Every ``pyarrow.Table`` or :class:`~core_rs.DomainTable` in the sequence is a
    submitted dataset. Dataset identity metadata is read from Arrow schema metadata
    before rows are loaded. When ``dataset_class`` is absent, the engine completes it
    from supplied references in a shared order: explicit metadata, the table's
    Define-XML class, the table-selected Library IG, then the IG's linked model.
    Tables unresolved by those references remain classless.

    The definition is parsed once, scope decides every entry before any table is read,
    and each dataset is fetched at most once. ``reports[i]`` in the result answers for
    input table ``i``, including excluded ``skip`` and undecidable ``incomplete``
    entries. A typed zero-row table is still a submitted, present table.

    Args:
        rule_yaml: One rule definition as YAML text.
        table: Sequence of ``pyarrow.Table`` or :class:`~core_rs.DomainTable` entries
            forming the submission. Wrap one table as ``[table]``; a bare
            ``pyarrow.Table`` or :class:`~core_rs.DomainTable` raises ``TypeError``.
        references: Optional :class:`~core_rs.ReferenceData` carrying parsed Define-XML,
            Library metadata, controlled terminology, and other references.
        format: ``cdisc`` for the pinned CDISC grammar or ``custom`` for the simplified
            custom-rule grammar.

    Returns:
        A :class:`~core_rs.RuleEvaluationResult`; call
        :meth:`~core_rs.RuleEvaluationResult.to_dict` for an independent plain-container
        representation.

    Raises:
        TypeError: If an argument or submission entry has the wrong Python type.
        ValueError: If an Arrow stream for an in-scope table cannot be imported or
            read.
    """
    if not isinstance(rule_yaml, str):
        raise TypeError(
            f"rule_yaml must be a YAML rule definition str, "
            f"got {type(rule_yaml).__name__}"
        )
    if references is not None and not isinstance(references, ReferenceData):
        raise TypeError(
            "references must be a ReferenceData or None, "
            f"got {type(references).__name__}"
        )
    if not isinstance(format, str):
        raise TypeError(f"format must be str, got {type(format).__name__}")
    if format not in ("cdisc", "custom"):
        raise ValueError(f"format must be 'cdisc' or 'custom', got {format!r}")
    return _evaluate(
        rule_yaml,
        table,
        lambda source, entries, tables, refs: _evaluate_rule(
            source, entries, tables, refs, False, format
        ),
        references,
    )


def _evaluate_rule_with_match_origins(rule_yaml, table, *, references=None):
    """Return the ordinary report and its private matched-row evidence for fixtures."""
    entries, tables = _submission_entries(table)
    payload = _evaluate_rule(rule_yaml, entries, tables, references, True)
    origins = payload.pop("_matched_record_origins")
    return RuleEvaluationResult._from(payload), origins

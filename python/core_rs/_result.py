"""Typed results returned by :func:`core_rs.evaluate_rule`.

Every object is a frozen dataclass — lists become tuples and maps become read-only
``mappingproxy`` views, except a ``minus`` operation's ``list[str]`` output, which stays
a real list (a fresh copy per access, so editing it never mutates the report).
``to_dict`` on any node produces an independent plain ``dict``/``list`` tree; Python
performs representation only, never classification or aggregation.
"""

from collections.abc import Mapping as AbcMapping
from dataclasses import dataclass, field
from types import MappingProxyType
from typing import Iterator, Mapping, Optional, Tuple, Union


def _frozen_map(values: dict) -> Mapping:
    return MappingProxyType({key: _freeze(value) for key, value in values.items()})


def _freeze(value):
    """Convert a native payload node to its immutable storage form."""
    if isinstance(value, dict):
        return _frozen_map(value)
    if isinstance(value, list):
        return tuple(_freeze(item) for item in value)
    return value


@dataclass(frozen=True, eq=False)
class _ListValues(AbcMapping):
    """An output-values map whose marked keys expose real ``list``s — each access
    returns a fresh copy, so editing a returned list never mutates the report.
    """

    data: Mapping
    list_keys: frozenset

    def __getitem__(self, key):
        value = self.data[key]
        return list(value) if key in self.list_keys else value

    def __iter__(self):
        return iter(self.data)

    def __len__(self):
        return len(self.data)


def _output_map(values: dict, *, list_only_key=None) -> Mapping:
    """Freeze an output-values map, keeping real ``list`` values on the keys that carry
    a `minus` result: any list-valued key, or only `list_only_key` when given (a
    Dataset entry's ``value`` field — its ``contributions`` stay tuples).
    """
    if list_only_key is None:
        keys = frozenset(
            key for key, value in values.items() if isinstance(value, list)
        )
    else:
        keys = frozenset(
            key
            for key, value in values.items()
            if key == list_only_key and isinstance(value, list)
        )
    frozen = _frozen_map(values)
    return _ListValues(frozen, keys) if keys else frozen


def _dataset_values(values: dict) -> Mapping:
    """Freeze a Dataset finding's nested output map, exposing a ``list`` only for a
    scalar ``value`` that is one.
    """
    return MappingProxyType(
        {
            key: _output_map(entry, list_only_key="value")
            for key, entry in values.items()
        }
    )


def _plain(value):
    """Convert a stored node back to independent plain containers."""
    if isinstance(value, Mapping):
        return {key: _plain(item) for key, item in value.items()}
    if isinstance(value, (list, tuple)):
        return [_plain(item) for item in value]
    return value


@dataclass(frozen=True)
class Diagnostic:
    """Diagnostic details for a non-success status or skip.

    Attributes:
        code: Stable diagnostic code.
        message: Human-readable diagnostic message.
        path: Optional source path associated with the diagnostic.
        line: Optional one-based source line.
        column: Optional one-based source column.
    """

    code: str
    message: str
    path: Optional[str]
    line: Optional[int]
    column: Optional[int]

    @classmethod
    def _from(cls, payload: "dict | None") -> "Diagnostic | None":
        if payload is None:
            return None
        return cls(
            code=payload["code"],
            message=payload["message"],
            path=payload["path"],
            line=payload["line"],
            column=payload["column"],
        )

    def to_dict(self) -> dict:
        """Return this diagnostic as plain containers.

        Returns:
            An independent ``dict`` with the diagnostic fields.
        """

        return {
            "code": self.code,
            "message": self.message,
            "path": self.path,
            "line": self.line,
            "column": self.column,
        }


@dataclass(frozen=True)
class RecordFinding:
    """One violating row of a record-sensitivity evaluation.

    Attributes:
        row_number: One-based row number in the evaluated dataset.
        values: Immutable mapping from output name to its scalar cell. A ``minus``
            output is exposed as a fresh ``list`` on each access.
        variable_name: Scanned variable name when the rule reports one; otherwise
            ``None``.
        source_input_index: Zero-based source input position when a combined-domain
            finding needs one; otherwise ``None``.
    """

    row_number: int
    values: Mapping
    variable_name: "str | None" = None
    source_input_index: "int | None" = None

    def to_dict(self) -> dict:
        """Return this finding as plain containers.

        Returns:
            An independent ``dict`` with row and output values. Optional keys are
            omitted when their values are absent.
        """

        result = {"row_number": self.row_number, "values": _plain(self.values)}
        if self.variable_name is not None:
            result["variable_name"] = self.variable_name
        if self.source_input_index is not None:
            result["source_input_index"] = self.source_input_index
        return result


@dataclass(frozen=True)
class DefineItemOrigin:
    """Define-XML provenance of a Define item metadata finding.

    Attributes:
        item_group_oid: OID of the ``ItemGroupDef`` containing the item reference.
        item_oid: OID of the resolved ``ItemDef``.
    """

    item_group_oid: str
    item_oid: str

    def to_dict(self) -> dict:
        """Return this origin as plain containers.

        Returns:
            An independent ``dict`` with both Define-XML OIDs.
        """

        return {
            "item_group_oid": self.item_group_oid,
            "item_oid": self.item_oid,
        }


@dataclass(frozen=True)
class VariableFinding:
    """One failing variable of a variable or Define item metadata evaluation.

    Attributes:
        variable_name: Name of the failing variable.
        variable_order_number: One-based variable order in the evaluated projection.
        values: Immutable mapping from output name to its scalar cell. A ``minus``
            output is exposed as a fresh ``list`` on each access.
        define_origin: Optional :class:`~core_rs.DefineItemOrigin` for a Define item
            metadata finding.
    """

    variable_name: str
    variable_order_number: int
    values: Mapping
    define_origin: "DefineItemOrigin | None" = None

    def to_dict(self) -> dict:
        """Return this finding as plain containers.

        Returns:
            An independent ``dict`` with variable identity and output values.
            ``define_origin`` is omitted when absent.
        """

        result = {
            "variable_name": self.variable_name,
            "variable_order_number": self.variable_order_number,
            "values": _plain(self.values),
        }
        if self.define_origin is not None:
            result["define_origin"] = self.define_origin.to_dict()
        return result


@dataclass(frozen=True)
class DatasetFinding:
    """The whole-dataset finding of a dataset-sensitivity evaluation.

    Attributes:
        failing_row_numbers: Tuple of one-based failing row numbers.
        values: Immutable nested mapping of output values and source positions. A scalar
            ``minus`` output value is exposed as a fresh ``list`` on each access.
        variable_findings: Failing variable details for variable-metadata dataset
            findings.
        matched_rows: Optional ``(left, right)`` one-based row pairs for Match Datasets
            findings; ``right`` is ``None`` for an unmatched left-join row.
        matched_input_indices: Optional right-side input positions corresponding to
            ``matched_rows``.
        failing_sources: Optional ``(input_index, row_number)`` source positions for
            failing rows.
        matched_sources: Optional source-position pairs for matched rows.
    """

    failing_row_numbers: Tuple[int, ...]
    values: Mapping
    variable_findings: Tuple[VariableFinding, ...] = ()
    matched_rows: "Tuple[Tuple[int, int | None], ...]" = ()
    matched_input_indices: "Tuple[int | None, ...]" = ()
    failing_sources: Tuple[Tuple[int, int], ...] = ()
    matched_sources: "Tuple[Tuple[Tuple[int, int], Tuple[int, int] | None], ...]" = ()

    def to_dict(self) -> dict:
        """Return this finding as plain containers.

        Returns:
            An independent ``dict`` with row numbers, output values, and any present
            match or variable details.
        """

        result = {
            "failing_row_numbers": list(self.failing_row_numbers),
            "values": _plain(self.values),
        }
        if self.matched_rows:
            result["matched_rows"] = [list(pair) for pair in self.matched_rows]
        if self.matched_input_indices:
            result["matched_input_indices"] = list(self.matched_input_indices)
        if self.failing_sources:
            result["failing_sources"] = [list(source) for source in self.failing_sources]
        if self.matched_sources:
            result["matched_sources"] = _plain(self.matched_sources)
        if self.variable_findings:
            result["variable_findings"] = [
                finding.to_dict() for finding in self.variable_findings
            ]
        return result


@dataclass(frozen=True)
class GroupFinding:
    """One grouping-key finding of a group-sensitivity evaluation.

    Attributes:
        key: Immutable mapping from each declared grouping variable to its key cell.
            Missing cells are ``None`` and remain distinct from empty strings.
        contributors: Row-level findings sharing this key in original row order.
        variable_contributors: Variable-level contributors for schema-projection groups
            that have no data rows.
    """

    key: Mapping
    contributors: Tuple[RecordFinding, ...]
    variable_contributors: Tuple[VariableFinding, ...] = ()

    def to_dict(self) -> dict:
        """Return this finding as plain containers.

        Returns:
            An independent ``dict`` with the key and contributors.
            ``variable_contributors`` is omitted when empty.
        """

        result = {
            "key": _plain(self.key),
            "contributors": [finding.to_dict() for finding in self.contributors],
        }
        if self.variable_contributors:
            result["variable_contributors"] = [
                finding.to_dict() for finding in self.variable_contributors
            ]
        return result


@dataclass(frozen=True)
class DatasetReport:
    """Evaluation report for one physical input or assembled domain.

    Attributes:
        name: Dataset name metadata, or ``None`` when absent.
        domain: Domain metadata, or ``None`` when absent.
        dataset_class: Dataset-class metadata, or ``None`` when absent or unresolved.
        file_name: File-name metadata, or ``None`` when absent.
        status: Execution status for this dataset report.
        outcome: Rule verdict such as ``pass`` or ``fail``, or ``None`` when no verdict
            applies.
        diagnostic: Optional :class:`~core_rs.Diagnostic` explaining a non-success
            status or skip.
        finding_count: Number of findings, or ``None`` when findings do not apply.
        findings: Tuple of :class:`~core_rs.RecordFinding`,
            :class:`~core_rs.GroupFinding`, :class:`~core_rs.VariableFinding`, or
            :class:`~core_rs.DatasetFinding` objects.
        source_input_indices: Zero-based positions of source inputs combined into this
            report.
        source_input_index: Zero-based position of the single source input when one is
            tracked directly.
    """

    name: Optional[str]
    domain: Optional[str]
    dataset_class: Optional[str]
    file_name: Optional[str]
    status: str
    outcome: Optional[str]
    diagnostic: Optional[Diagnostic]
    finding_count: Optional[int]
    findings: Tuple[
        Union[RecordFinding, GroupFinding, VariableFinding, DatasetFinding], ...
    ]
    source_input_indices: tuple[int, ...] = ()
    source_input_index: int | None = None

    def to_dict(self) -> dict:
        """Return this report as plain containers.

        Returns:
            An independent ``dict`` with report metadata, status, diagnostic, and
            findings. Optional source keys are omitted when absent.
        """

        result = {
            "name": self.name,
            "domain": self.domain,
            "dataset_class": self.dataset_class,
            "file_name": self.file_name,
            "status": self.status,
            "outcome": self.outcome,
            "diagnostic": None if self.diagnostic is None else self.diagnostic.to_dict(),
            "finding_count": self.finding_count,
            "findings": [finding.to_dict() for finding in self.findings],
        }
        if self.source_input_indices:
            result["source_input_indices"] = list(self.source_input_indices)
        if self.source_input_index is not None:
            result["source_input_index"] = self.source_input_index
        return result


@dataclass(frozen=True)
class DefineDatasetFinding:
    """One flagged Define-XML dataset declaration in a domain-presence evaluation.

    Attributes:
        item_group_oid: OID of the flagged ``ItemGroupDef``.
        dataset_name: Define dataset name.
        source_input_index: Zero-based submitted input position when a dataset matched,
            or ``None`` when absent.
        values: Immutable mapping from output name to its scalar cell.
    """

    item_group_oid: str
    dataset_name: str
    source_input_index: Optional[int]
    values: Mapping

    def to_dict(self) -> dict:
        """Return this finding as plain containers.

        Returns:
            An independent ``dict`` with the Define identity, source position, and
            output values.
        """

        return {
            "item_group_oid": self.item_group_oid,
            "dataset_name": self.dataset_name,
            "source_input_index": self.source_input_index,
            "values": _plain(self.values),
        }


@dataclass(frozen=True)
class StudyReason:
    """Structured reason a study-level finding fired.

    Attributes:
        code: Stable reason code.
        domain: Missing domain for a ``missing_domain`` reason, when applicable.
        tags: Missing STF file tags when applicable.
        domains: Related domain names when applicable.
        terms: Related terms when applicable.
    """

    code: str
    domain: Optional[str] = None
    tags: tuple[str, ...] = ()
    domains: tuple[str, ...] = ()
    terms: tuple[str, ...] = ()

    def to_dict(self) -> dict:
        """Return this reason as plain containers.

        Returns:
            An independent ``dict`` containing the reason code and any present detail
            keys.
        """

        result = {"code": self.code}
        if self.domain is not None:
            result["domain"] = self.domain
        if self.tags:
            result["tags"] = list(self.tags)
        if self.domains:
            result["domains"] = list(self.domains)
        if self.terms:
            result["terms"] = list(self.terms)
        return result


@dataclass(frozen=True)
class StudyFinding:
    """The single finding of a study-sensitivity evaluation.

    Attributes:
        message: Rule outcome message.
        reason: :class:`~core_rs.StudyReason` describing why the finding fired.
        values: Immutable nested mapping of output values and source input positions.
    """

    message: str
    reason: StudyReason
    values: Mapping

    def to_dict(self) -> dict:
        """Return this finding as plain containers.

        Returns:
            An independent ``dict`` with the message, reason, and output values.
        """

        return {
            "message": self.message,
            "reason": self.reason.to_dict(),
            "values": _plain(self.values),
        }


@dataclass(frozen=True)
class StudyReport:
    """Rule-wide result of a study-sensitivity Domain Presence Check.

    Attributes:
        status: Execution status for the study-wide evaluation.
        outcome: Rule verdict, or ``None`` when no verdict applies.
        diagnostic: Optional :class:`~core_rs.Diagnostic` explaining a non-success
            status.
        finding: Optional :class:`~core_rs.StudyFinding`; at most one is reported.
    """

    status: str
    outcome: Optional[str]
    diagnostic: Optional[Diagnostic]
    finding: Optional[StudyFinding]

    def to_dict(self) -> dict:
        """Return this report as plain containers.

        Returns:
            An independent ``dict`` with status, outcome, diagnostic, and finding
            fields.
        """

        return {
            "status": self.status,
            "outcome": self.outcome,
            "diagnostic": None if self.diagnostic is None else self.diagnostic.to_dict(),
            "finding": None if self.finding is None else self.finding.to_dict(),
        }


@dataclass(frozen=True)
class DefinePresenceReport:
    """Rule-wide result of a Domain Presence Check against Define XML.

    Attributes:
        status: Execution status for the submission-wide presence evaluation.
        outcome: Rule verdict, or ``None`` when no verdict applies.
        diagnostic: Optional :class:`~core_rs.Diagnostic` explaining a non-success
            status.
        finding_count: Number of findings, or ``None`` when findings do not apply.
        findings: Tuple of :class:`~core_rs.DefineDatasetFinding` objects.
    """

    status: str
    outcome: Optional[str]
    diagnostic: Optional[Diagnostic]
    finding_count: Optional[int]
    findings: Tuple[DefineDatasetFinding, ...]

    def to_dict(self) -> dict:
        """Return this report as plain containers.

        Returns:
            An independent ``dict`` with status, outcome, diagnostic, count, and
            findings.
        """

        return {
            "status": self.status,
            "outcome": self.outcome,
            "diagnostic": None if self.diagnostic is None else self.diagnostic.to_dict(),
            "finding_count": self.finding_count,
            "findings": [finding.to_dict() for finding in self.findings],
        }


@dataclass(frozen=True)
class RuleAuthorityReference:
    """One `Authorities` organization/standard/reference combination.

    Attributes:
        organization: The `Organization` name, such as ``CDISC``, ``FDA``, or ``PMDA``.
        standard: The standard `Name`.
        standard_version: The standard `Version`.
        substandard: The standard `Substandard`, or ``None`` when absent.
        rule_identifier_id: The reference's `Rule Identifier.Id`, or ``None``.
        rule_identifier_version: The reference's `Rule Identifier.Version`, or ``None``.
    """

    organization: str
    standard: str
    standard_version: str
    substandard: Optional[str] = None
    rule_identifier_id: Optional[str] = None
    rule_identifier_version: Optional[str] = None

    def to_dict(self) -> dict:
        """Return the reference as a plain ``dict``."""
        return {
            "organization": self.organization,
            "standard": self.standard,
            "standard_version": self.standard_version,
            "substandard": self.substandard,
            "rule_identifier_id": self.rule_identifier_id,
            "rule_identifier_version": self.rule_identifier_version,
        }


@dataclass(frozen=True)
class RuleMetadata:
    """Structured rule metadata decoded alongside the definition.

    Attributes:
        core_version: The decoded `Core.Version`, or ``None`` when absent.
        core_status: The decoded `Core.Status`, or ``None`` when absent.
        executability: The decoded `Executability`, or ``None`` when absent.
        authorities: Tuple of :class:`RuleAuthorityReference` entries in document order.
        source_sha256: Lowercase hex SHA-256 of the raw YAML source text, or ``None``
            for code-built rules.
        definition_sha256: Lowercase hex SHA-256 of the canonicalized executable
            definition, or ``None`` for code-built rules and documents without any
            executable root key.
    """

    core_version: Optional[str] = None
    core_status: Optional[str] = None
    executability: Optional[str] = None
    authorities: Tuple[RuleAuthorityReference, ...] = ()
    source_sha256: Optional[str] = None
    definition_sha256: Optional[str] = None

    @classmethod
    def _from(cls, payload: "dict | None") -> "RuleMetadata":
        if not payload:
            return cls()
        return cls(
            core_version=payload.get("core_version"),
            core_status=payload.get("core_status"),
            executability=payload.get("executability"),
            authorities=tuple(
                RuleAuthorityReference(
                    organization=entry["organization"],
                    standard=entry["standard"],
                    standard_version=entry["standard_version"],
                    substandard=entry.get("substandard"),
                    rule_identifier_id=entry.get("rule_identifier_id"),
                    rule_identifier_version=entry.get("rule_identifier_version"),
                )
                for entry in payload.get("authorities", ())
            ),
            source_sha256=payload.get("source_sha256"),
            definition_sha256=payload.get("definition_sha256"),
        )

    def to_dict(self) -> dict:
        """Return the metadata as a plain ``dict``."""
        return {
            "core_version": self.core_version,
            "core_status": self.core_status,
            "executability": self.executability,
            "authorities": [entry.to_dict() for entry in self.authorities],
            "source_sha256": self.source_sha256,
            "definition_sha256": self.definition_sha256,
        }


@dataclass(frozen=True)
class RuleEvaluationResult:
    """Top-level result of evaluating one rule.

    Attributes:
        rule_id: Rule identifier copied from the definition, or ``None`` when absent.
        sensitivity: Rule sensitivity, or ``None`` when unavailable.
        message: Rule outcome message, or ``None`` when unavailable.
        status: Rule-level execution status.
        diagnostic: Optional :class:`~core_rs.Diagnostic` explaining definition or
            execution failure.
        reports: Tuple of :class:`~core_rs.DatasetReport` objects in input order.
        define_presence: Optional :class:`~core_rs.DefinePresenceReport` for Domain
            Presence Check against Define XML rules.
        study: Optional :class:`~core_rs.StudyReport` for study-sensitivity Domain
            Presence Check rules.
    """

    rule_id: Optional[str]
    sensitivity: Optional[str]
    message: Optional[str]
    status: str
    diagnostic: Optional[Diagnostic]
    reports: Tuple[DatasetReport, ...]
    define_presence: "DefinePresenceReport | None" = None
    study: "StudyReport | None" = None
    rule_metadata: RuleMetadata = field(default_factory=RuleMetadata, compare=False)

    @classmethod
    def _from(cls, payload: dict) -> "RuleEvaluationResult":
        def variable_finding(node: dict) -> VariableFinding:
            origin = node.get("define_origin")
            return VariableFinding(
                variable_name=node["variable_name"],
                variable_order_number=node["variable_order_number"],
                values=_output_map(node["values"]),
                define_origin=(
                    None if origin is None else DefineItemOrigin(**origin)
                ),
            )

        def finding(node: dict):
            if "contributors" in node and "key" in node:
                return GroupFinding(
                    key=_output_map(node["key"]),
                    contributors=tuple(
                        RecordFinding(
                            row_number=contributor["row_number"],
                            values=_output_map(contributor["values"]),
                            variable_name=contributor.get("variable_name"),
                            source_input_index=contributor.get("source_input_index"),
                        )
                        for contributor in node["contributors"]
                    ),
                    variable_contributors=tuple(
                        variable_finding(contributor)
                        for contributor in node.get("variable_contributors", ())
                    ),
                )
            if "row_number" in node:
                return RecordFinding(
                    row_number=node["row_number"],
                    values=_output_map(node["values"]),
                    variable_name=node.get("variable_name"),
                    source_input_index=node.get("source_input_index"),
                )
            if "variable_name" in node:
                return variable_finding(node)
            return DatasetFinding(
                failing_row_numbers=tuple(node["failing_row_numbers"]),
                values=_dataset_values(node["values"]),
                matched_rows=tuple(
                    (left, right)
                    for left, right in node.get("matched_rows", ())
                ),
                matched_input_indices=tuple(node.get("matched_input_indices", ())),
                failing_sources=tuple(tuple(source) for source in node.get("failing_sources", ())),
                matched_sources=tuple(
                    (tuple(left), None if right is None else tuple(right))
                    for left, right in node.get("matched_sources", ())
                ),
                variable_findings=tuple(
                    variable_finding(variable)
                    for variable in node.get("variable_findings", ())
                ),
            )

        reports = tuple(
            DatasetReport(
                name=report["name"],
                domain=report["domain"],
                dataset_class=report["dataset_class"],
                file_name=report["file_name"],
                status=report["status"],
                outcome=report["outcome"],
                diagnostic=Diagnostic._from(report["diagnostic"]),
                finding_count=report["finding_count"],
                findings=tuple(finding(node) for node in report["findings"]),
                source_input_indices=tuple(report.get("source_input_indices", ())),
                source_input_index=report.get("source_input_index"),
            )
            for report in payload["reports"]
        )
        presence_node = payload.get("define_presence")
        define_presence = None
        if presence_node is not None:
            define_presence = DefinePresenceReport(
                status=presence_node["status"],
                outcome=presence_node["outcome"],
                diagnostic=Diagnostic._from(presence_node["diagnostic"]),
                finding_count=presence_node["finding_count"],
                findings=tuple(
                    DefineDatasetFinding(
                        item_group_oid=node["item_group_oid"],
                        dataset_name=node["dataset_name"],
                        source_input_index=node["source_input_index"],
                        values=_output_map(node["values"]),
                    )
                    for node in presence_node["findings"]
                ),
            )
        study_node = payload.get("study")
        study = None
        if study_node is not None:
            finding_node = study_node["finding"]
            finding = None
            if finding_node is not None:
                finding = StudyFinding(
                    message=finding_node["message"],
                    reason=StudyReason(
                        code=finding_node["reason"]["code"],
                        domain=finding_node["reason"].get("domain"),
                        tags=tuple(finding_node["reason"].get("tags", ())),
                        domains=tuple(finding_node["reason"].get("domains", ())),
                        terms=tuple(finding_node["reason"].get("terms", ())),
                    ),
                    values=_dataset_values(finding_node["values"]),
                )
            study = StudyReport(
                status=study_node["status"],
                outcome=study_node["outcome"],
                diagnostic=Diagnostic._from(study_node["diagnostic"]),
                finding=finding,
            )
        return cls(
            rule_id=payload["rule_id"],
            sensitivity=payload["sensitivity"],
            message=payload["message"],
            status=payload["status"],
            diagnostic=Diagnostic._from(payload["diagnostic"]),
            reports=reports,
            define_presence=define_presence,
            study=study,
            rule_metadata=RuleMetadata._from(payload.get("rule_metadata")),
        )

    @property
    def study_finding(self) -> "StudyFinding | None":
        """Return the study-level finding when one was reported.

        Returns:
            The :class:`~core_rs.StudyFinding`, or ``None`` when the result has no study
            report or finding.
        """
        return None if self.study is None else self.study.finding

    def iter_findings(
        self,
    ) -> (
        "Iterator[tuple[int | tuple[int, ...], RecordFinding | GroupFinding | VariableFinding | DatasetFinding]]"
    ):
        """Iterate over dataset findings with their source positions.

        Yields: ``(source, finding)`` pairs. ``source`` is a zero-based input index for
        an ordinary input or a tuple of indices for an assembled domain, and ``finding``
        is the corresponding typed finding object.
        """
        for index, report in enumerate(self.reports):
            source = report.source_input_indices or (
                index if report.source_input_index is None else report.source_input_index
            )
            for finding in report.findings:
                yield source, finding

    def to_dict(self) -> dict:
        """Return the complete result as plain containers.

        Returns:
            An independent ``dict`` tree containing the rule summary, dataset reports,
            and optional rule-wide reports. Nested tuples and immutable mappings are
            converted to ordinary lists and dictionaries.
        """

        result = {
            "rule_id": self.rule_id,
            "sensitivity": self.sensitivity,
            "message": self.message,
            "status": self.status,
            "diagnostic": None if self.diagnostic is None else self.diagnostic.to_dict(),
            "reports": [report.to_dict() for report in self.reports],
        }
        if self.define_presence is not None:
            result["define_presence"] = self.define_presence.to_dict()
        if self.study is not None:
            result["study"] = self.study.to_dict()
        return result

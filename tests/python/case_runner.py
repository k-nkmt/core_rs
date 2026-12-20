"""Run a specification case through the public Python API."""

import pyarrow as pa

from core_rs import (
    BasicMatch,
    DomainCondition,
    Operations,
    Rule,
    Scope,
    evaluate_rule,
)
from core_rs import operations as ops

from cases.direct import Boolean, Comparison, DirectCase, OperatorCall, Presence
from cases.model import Case
from cases.operations import StandaloneCase
from cases.programmatic import ProgrammaticCase


def _batch(batch: dict) -> pa.RecordBatch:
    return pa.record_batch({
        name: values if isinstance(values, pa.Array) else pa.array(values)
        for name, values in batch.items()
    })


def tables_of(case: Case) -> dict[str, pa.Table]:
    """The case's input batches as ``pyarrow.Table`` objects per dataset."""
    return {
        dataset_id: pa.Table.from_batches([_batch(batch) for batch in batches])
        for dataset_id, batches in case.tables.items()
    }


def table_with_attributes(
    table: pa.Table,
    *,
    name=None,
    domain=None,
    dataset_class=None,
    file_name=None,
    dataset_kind=None,
    parent_domain=None,
    subclass=None,
    data_structure=None,
    item_group_oid=None,
) -> pa.Table:
    metadata = dict(table.schema.metadata or {})
    metadata.update(
        {
            field: value
            for field, value in (
                ("name", name),
                ("domain", domain),
                ("dataset_class", dataset_class),
                ("file_name", file_name),
                ("dataset_kind", dataset_kind),
                ("parent_domain", parent_domain),
                ("subclass", subclass),
                ("data_structure", data_structure),
                ("itemGroupOID", item_group_oid),
            )
            if value is not None
        }
    )
    return table.replace_schema_metadata(metadata)


def submission(tables: dict, *entries: dict) -> list[pa.Table]:
    """Attach fixture attributes to each Arrow table in inventory order."""
    result = []
    for entry in entries:
        table = tables.get(entry["dataset_id"])
        if table is None:
            # Metadata-only presence cases do not use row data.
            table = pa.table({"DOMAIN": pa.array([], type=pa.string())})
        attributes = {key: value for key, value in entry.items() if key != "dataset_id"}
        result.append(table_with_attributes(table, **attributes))
    return result


def _entries(case: Case) -> list[dict]:
    return case.inventory if case.inventory is not None else [case.target]


def submission_of(case: Case) -> list[pa.Table]:
    """The case's tables with fixture attributes, in inventory order."""
    return submission(tables_of(case), *_entries(case))


def expected_projection(case: Case) -> dict:
    """Express the pinned expectations in the public report layout."""
    expected = dict(case.expected)
    diagnostic = expected.get("diagnostic")
    if diagnostic is not None and diagnostic.get("path") in {"Scope.Classes", "Scope.Domains"}:
        code = "missing_scope_attribute" if expected["status"] == "incomplete" else "out_of_scope"
        expected["diagnostic"] = {**diagnostic, "code": code}
    if "record_findings" in expected:
        records = expected["record_findings"]
        if records:
            expected["message"] = records[0]["message"]
            expected["sensitivity"] = "record"
        expected["record_findings"] = [
            {"row_number": f["origin"]["global_row"] + 1, "values": f["values"]}
            for f in records
        ]
    dataset = expected.get("dataset_finding")
    if dataset is not None:
        expected["message"] = dataset["message"]
        expected["sensitivity"] = "dataset"
        positions = {entry["dataset_id"]: i for i, entry in enumerate(_entries(case))}
        values = {}
        for name, output in dataset["values"].items():
            if "source_dataset_id" in output:
                source = output["source_dataset_id"]
                values[name] = {
                    "value": output["value"],
                    "source_input_index": None if source is None else positions[source],
                }
            else:
                values[name] = {
                    "value": output["value"],
                    "contributions": [
                        {
                            "value": contribution["value"],
                            "row_numbers": [
                                row["global_row"] + 1 for row in contribution["rows"]
                            ],
                        }
                        for contribution in output["contributions"]
                    ],
                }
        expected["dataset_finding"] = {
            "failing_row_numbers": [row["global_row"] + 1 for row in dataset["failing_rows"]],
            "values": values,
        }
    return expected


def build_check(check: Comparison | Presence | OperatorCall | Boolean):
    """Build the public `Plan` for a direct-check expression."""
    from core_rs import BooleanLogic, Operator

    if isinstance(check, Presence):
        return getattr(Operator, check.operator)(check.name)
    if isinstance(check, OperatorCall):
        return getattr(Operator, check.operator)(
            check.name, *check.args, **check.kwargs
        )
    if isinstance(check, Comparison):
        operator = getattr(Operator, check.operator)
        if check.column is not None:
            return operator(name=check.name, column=check.column)
        return operator(name=check.name, value=pa.scalar(check.value))
    children = [build_check(child) for child in check.children]
    if check.operator == "not_":
        (child,) = children
        return BooleanLogic.not_(child)
    return getattr(BooleanLogic, check.operator)(children)


def build_domain(check: Presence | Boolean) -> DomainCondition:
    """Build the public `DomainCondition` for a domain-check model —
    `Presence`/`Boolean` only."""
    if isinstance(check, Presence):
        return getattr(DomainCondition, check.operator)(check.name)
    children = [build_domain(child) for child in check.children]
    if check.operator == "not_":
        (child,) = children
        return DomainCondition.not_(child)
    return getattr(DomainCondition, check.operator)(children)


def build_rule(case: ProgrammaticCase) -> Rule:
    """The code-built sibling of `case.case`'s YAML rule."""
    if case.rule_type == "domain_presence_check":
        return Rule.domain_presence(
            check=build_domain(case.check),
            message=case.message,
            output_variables=list(case.outputs),
            rule_id=case.rule_id,
            scope=Scope(**case.scope) if case.scope is not None else None,
        )
    basic_match = None
    if case.basic_match is not None:
        name, keys, join = case.basic_match
        basic_match = BasicMatch(name, keys, join=join)
    return Rule.record_data(
        check=build_check(case.check),
        message=case.message,
        sensitivity=case.sensitivity,
        output_variables=list(case.outputs),
        rule_id=case.rule_id,
        scope=Scope(**case.scope) if case.scope is not None else None,
        basic_match=basic_match,
        operations=[
            getattr(ops, method)(operation_id, **kwargs)
            for method, operation_id, kwargs in case.operations
        ],
    )


def observed(case: Case) -> dict:
    """Return the report fields the case specifies, preserving finding order."""
    result = evaluate_rule(case.rule, submission_of(case)).to_dict()
    return report_projection(result, case)


def programmatic_observed(case: ProgrammaticCase) -> dict:
    """The same projection, evaluated through the code-built sibling."""
    return report_projection(
        build_rule(case).evaluate(submission_of(case.case)).to_dict(),
        case.case,
    )


def report_projection(result: dict, case: Case) -> dict:
    """Project an evaluated payload onto the fields `case` specifies."""
    entries = _entries(case)
    if result["status"] == "accepted":
        if len(result["reports"]) != len(entries):
            raise AssertionError("expected one report per input table")
        target_index = next(
            index for index, entry in enumerate(entries)
            if entry["dataset_id"] == case.target["dataset_id"]
        )
        report = result["reports"][target_index]
    else:
        report = {
            "status": result["status"],
            "outcome": None,
            "diagnostic": result["diagnostic"],
            "findings": [],
        }
    diagnostic = report["diagnostic"]
    findings = report["findings"]
    is_dataset = result["sensitivity"] == "dataset"
    if is_dataset and len(findings) > 1:
        raise AssertionError("expected at most one Dataset finding per table")
    expected = expected_projection(case)
    diagnostic_keys = expected.get("diagnostic") or ("path",)
    projection = {
        "status": report["status"],
        "outcome": report["outcome"],
        "diagnostic": (
            None if diagnostic is None else {key: diagnostic[key] for key in diagnostic_keys}
        ),
        "sensitivity": result["sensitivity"],
        "message": result["message"],
        "record_findings": [] if is_dataset else findings,
        "dataset_finding": findings[0] if is_dataset and findings else None,
    }
    return {key: projection[key] for key in expected}


def direct_observed(case: DirectCase) -> tuple[str, ...]:
    """Run the direct check without a YAML rule or a dataset identity."""
    table = pa.Table.from_batches([_batch(batch) for batch in case.batches])
    if case.domain is not None:
        table = table.replace_schema_metadata(
            {b"domain": case.domain.encode("utf-8")}
        )
    return tuple(build_check(case.check).collect(table).to_pylist())


def standalone_observed(case: StandaloneCase):
    """Run the `Operations` method over the case's one table — or
    with no table at all for `table is None` operations."""
    operation = getattr(Operations, case.method)
    if case.table is None:
        return operation(**case.kwargs)
    table = pa.Table.from_batches([_batch(batch) for batch in case.table])
    return operation(table, **case.kwargs)

"""Specification cases."""

from . import fixtures
from .helpers import expected_findings, rule
from .model import Case

_VALUE_IS_LITERAL_RULE = fixtures.COMPARISON_RULE

_DS_BATCHES = fixtures.DS_BATCHES


CASES = {
    "parameters.prefix": Case(
        rule=rule(
            "  all:\n"
            "    - {name: DOMAIN, operator: prefix_matches_regex,"
            " prefix: 2, value: (AP|ap)}\n"
        ),
        target={"dataset_id": "example"},
        tables={"example": [{"DOMAIN": ["AP01", "ap02", "FA03", None]}]},
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                {
                    "dataset_id": "example",
                    "message": "matched",
                    "origin": {
                        "batch_ordinal": 0,
                        "row_in_batch": 0,
                        "global_row": 0,
                    },
                    "values": {},
                },
                {
                    "dataset_id": "example",
                    "message": "matched",
                    "origin": {
                        "batch_ordinal": 0,
                        "row_in_batch": 1,
                        "global_row": 1,
                    },
                    "values": {},
                },
            ],
        },
    ),
    "parameters.suffix": Case(
        rule=rule(
            "  all:\n"
            "    - {name: QNAM, operator: suffix_matches_regex,"
            " suffix: 2, value: '\\d\\d'}\n"
        ),
        target={"dataset_id": "example"},
        tables={"example": [{"QNAM": ["AB12", "CD1X", None]}]},
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                {
                    "dataset_id": "example",
                    "message": "matched",
                    "origin": {
                        "batch_ordinal": 0,
                        "row_in_batch": 0,
                        "global_row": 0,
                    },
                    "values": {},
                }
            ],
        },
    ),
    "parameters.value_is_literal.value_is_literal_true": Case(
        rule=_VALUE_IS_LITERAL_RULE,
        target={"dataset_id": "DS", "domain": "DS"},
        tables={"DS": _DS_BATCHES},
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                {
                    "dataset_id": "DS",
                    "message": "matched",
                    "origin": {
                        "batch_ordinal": 0,
                        "row_in_batch": 0,
                        "global_row": 0,
                    },
                    "values": {"IDVAR": "VISIT"},
                }
            ],
        },
    ),
    "parameters.value_is_literal.value_is_literal_omitted": Case(
        rule=_VALUE_IS_LITERAL_RULE.replace(", value_is_literal: true", ""),
        target={"dataset_id": "DS", "domain": "DS"},
        tables={"DS": _DS_BATCHES},
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                {
                    "dataset_id": "DS",
                    "message": "matched",
                    "origin": {
                        "batch_ordinal": 2,
                        "row_in_batch": 0,
                        "global_row": 1,
                    },
                    "values": {"IDVAR": "VISITNUM"},
                }
            ],
        },
    ),
    "parameters.id": Case(
        rule=rule(
            "  all:\n    - {name: $n, operator: greater_than, value: 1}\n",
            body="Operations:\n  - {id: $n, operator: record_count}\n",
            sensitivity="Dataset",
            outputs="[$n]",
        ),
        target={"dataset_id": "example"},
        tables={"example": [{"K": ["a", "b"]}]},
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [],
            "dataset_finding": {
                "dataset_id": "example",
                "message": "matched",
                "failing_rows": [],
                "values": {
                    "$n": {
                        "value": 2,
                        "contributions": [],
                        "source_dataset_id": "example",
                    }
                },
            },
        },
    ),
    "parameters.domain": Case(
        rule=rule(
            "  all:\n"
            "    - {name: ACTARMCD, operator:"
            " is_not_contained_by, value: $armcd_list}\n",
            body="Operations:\n"
            "  - {id: $armcd_list, operator: distinct,"
            " name: ARMCD, domain: TA}\n",
            domains="{Include: [DM]}",
            outputs="[ACTARMCD]",
        ),
        target={"dataset_id": "dm", "domain": "DM"},
        inventory=[
            {"dataset_id": "dm", "domain": "DM"},
            {"dataset_id": "ta", "domain": "TA"},
        ],
        tables={
            "dm": [{"ACTARMCD": ["X", "Y"]}],
            "ta": [{"ARMCD": ["Y"]}],
        },
        expected=expected_findings("dm", [0], values={"ACTARMCD": "X"}),
    ),
    "parameters.filter": Case(
        rule=rule(
            "  all:\n    - {name: $n, operator: equal_to, value: 1}\n",
            body="Operations:\n"
            "  - {id: $n, operator: record_count,"
            " filter: {TSPARMCD: TRT}}\n",
            sensitivity="Dataset",
            outputs="[$n]",
        ),
        target={"dataset_id": "ts"},
        tables={"ts": [{"TSPARMCD": ["TRT", "OTHER", None]}]},
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [],
            "dataset_finding": {
                "dataset_id": "ts",
                "message": "matched",
                "failing_rows": [],
                "values": {
                    "$n": {
                        "value": 1,
                        "contributions": [],
                        "source_dataset_id": "ts",
                    }
                },
            },
        },
    ),
}

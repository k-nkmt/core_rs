"""Specification cases."""

from . import fixtures
from .helpers import expected_findings, finding, rule
from .model import Case

_AGE_TABLE = {"example": [{"AGE": [-1, 0, 1, None]}]}

_DS_BATCHES = fixtures.DS_BATCHES
_VALUE_IS_LITERAL_RULE = fixtures.COMPARISON_RULE


CASES = {
    "operators.equal_to": Case(
        rule=_VALUE_IS_LITERAL_RULE,
        target={"dataset_id": "DS", "domain": "DS"},
        tables={"DS": _DS_BATCHES},
        expected=expected_findings("DS", [0], values={"IDVAR": "VISIT"}),
    ),
    "operators.not_equal_to": Case(
        rule=rule(
            "  all:\n    - {name: IDVAR, operator: not_equal_to, value: VISIT}\n",
            outputs="[IDVAR]",
        ),
        target={"dataset_id": "example"},
        tables={
            "example": [
                {
                    "IDVAR": ["A", "B", None],
                    "VISIT": ["X", "B", "C"],
                }
            ]
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                finding("example", 0, values={"IDVAR": "A"}),
                finding("example", 2, values={"IDVAR": None}),
            ],
        },
    ),
    "operators.equal_to_case_insensitive": Case(
        rule=rule(
            "  all:\n    - {name: LBSCAT, operator: equal_to_case_insensitive, value: LBDECOD}\n",
            outputs="[LBSCAT]",
        ),
        target={"dataset_id": "example"},
        tables={
            "example": [
                {
                    "LBSCAT": ["INFECTIONS", "OTHER", None, "OTHER "],
                    "LBDECOD": ["infections", "INFECTIONS", "", "other"],
                }
            ]
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                finding("example", 0, values={"LBSCAT": "INFECTIONS"}),
            ],
        },
    ),
    "operators.not_equal_to_case_insensitive": Case(
        rule=rule(
            "  all:\n    - {name: MBSTRESC, operator: not_equal_to_case_insensitive, value: 'NO GROWTH', value_is_literal: true}\n",
            outputs="[MBSTRESC]",
        ),
        target={"dataset_id": "example"},
        tables={
            "example": [
                {"MBSTRESC": ["no growth", "ESCHERICHIA COLI", None]}
            ]
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                finding("example", 1, values={"MBSTRESC": "ESCHERICHIA COLI"}),
                finding("example", 2, values={"MBSTRESC": None}),
            ],
        },
    ),
    "operators.greater_than": Case(
        rule=rule("  all:\n    - {name: AGE, operator: greater_than, value: 0}\n"),
        target={"dataset_id": "example"},
        tables=_AGE_TABLE,
        expected=expected_findings("example", [2]),
    ),
    "operators.greater_than_or_equal_to": Case(
        rule=rule(
            "  all:\n    - {name: AGE, operator: greater_than_or_equal_to, value: 0}\n"
        ),
        target={"dataset_id": "example"},
        tables=_AGE_TABLE,
        expected=expected_findings("example", [1, 2]),
    ),
    "operators.less_than": Case(
        rule=rule("  all:\n    - {name: AGE, operator: less_than, value: 0}\n"),
        target={"dataset_id": "example"},
        tables=_AGE_TABLE,
        expected=expected_findings("example", [0]),
    ),
    "operators.less_than_or_equal_to": Case(
        rule=rule(
            "  all:\n    - {name: AGE, operator: less_than_or_equal_to, value: 0}\n"
        ),
        target={"dataset_id": "example"},
        tables=_AGE_TABLE,
        expected=expected_findings("example", [0, 1]),
    ),
    "operators.less_than_type_insensitive_numeric": Case(
        rule=rule(
            "  all:\n    - {name: A, operator: less_than, value: B, type_insensitive: numeric}\n"
        ),
        target={"dataset_id": "example"},
        tables={"example": [{"A": ["10", "2", "bad", ""], "B": ["2", "10", "5", "5"]}]},
        expected=expected_findings("example", [1]),
    ),
    "operators.empty": Case(
        rule=rule("  all:\n    - {name: IDVAR, operator: empty}\n"),
        target={"dataset_id": "example"},
        tables={"example": [{"IDVAR": ["VISIT", None, ""]}]},
        expected=expected_findings("example", [1, 2]),
    ),
    "operators.non_empty": Case(
        rule=rule("  all:\n    - {name: IDVAR, operator: non_empty}\n"),
        target={"dataset_id": "example"},
        tables={"example": [{"IDVAR": ["VISIT", None, ""]}]},
        expected=expected_findings("example", [0]),
    ),
}

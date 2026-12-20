"""Specification cases: the four membership operators."""

from .helpers import expected_findings, rule
from .model import Case

_TABLE = {"example": [{"ARM": ["Ab", "AB", "Ab ", "X", "", None]}]}

_OPERATORS = [
    ("is_contained_by.is_contained_by", "is_contained_by", [0]),
    ("is_not_contained_by", "is_not_contained_by", [1, 2, 3, 4, 5]),
    ("is_contained_by_case_insensitive", "is_contained_by_case_insensitive", [0, 1]),
    (
        "is_not_contained_by_case_insensitive",
        "is_not_contained_by_case_insensitive",
        [2, 3, 4, 5],
    ),
]

CASES = {
    f"membership.{suffix}": Case(
        rule=rule(
            "  all:\n"
            f"    - name: ARM\n"
            f"      operator: {operator}\n"
            "      value: [Ab, Ab, '']\n"
        ),
        target={"dataset_id": "example"},
        tables=_TABLE,
        expected=expected_findings("example", rows),
    )
    for suffix, operator, rows in _OPERATORS
}

# `distinct` set reference, rendered inside the `is_contained_by` section.
CASES["membership.is_contained_by.distinct_set_reference"] = Case(
    rule=rule(
        "  all:\n"
        "    - name: ACTARMCD\n"
        "      operator: is_contained_by\n"
        "      value: $armcd_list\n",
        outputs="[ACTARMCD]",
        body="Operations:\n"
        "  - domain: TA\n"
        "    id: $armcd_list\n"
        "    name: ARMCD\n"
        "    operator: distinct\n",
        domains="{Include: [DM]}",
    ),
    target={"dataset_id": "dm-id", "domain": "DM", "dataset_class": "SPECIAL PURPOSE"},
    inventory=[
        {"dataset_id": "dm-id", "domain": "DM", "dataset_class": "SPECIAL PURPOSE"},
        {"dataset_id": "ta-id", "domain": "TA"},
    ],
    tables={
        "dm-id": [{"ACTARMCD": ["A", "B", None]}],
        "ta-id": [{"ARMCD": ["A", "A", None]}],
    },
    expected=expected_findings("dm-id", [0], values={"ACTARMCD": "A"}),
)

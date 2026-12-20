"""Specification cases: the adopted regular-expression operators."""

from .helpers import expected_findings, rule
from .model import Case

_LEAF = "{name: IDVAR, operator: %s, %s value: AB}"
_WIDTH = {
    "prefix_matches_regex": "prefix: 2,",
    "not_prefix_matches_regex": "prefix: 2,",
    "suffix_matches_regex": "suffix: 2,",
    "not_suffix_matches_regex": "suffix: 2,",
    "not_prefix_matches_regex_case_insensitive": "prefix: 2,",
}
_TABLE = {
    "example": [
        {
            "IDVAR": [
                "ABxx",
                "abxx",
                "xxAB",
                "A",
                "",
                None,
            ]
        }
    ]
}
_OPERATORS = [
    ("matches_regex", [0, 2]),
    ("not_matches_regex", [1, 3, 4]),
    ("prefix_matches_regex", [0]),
    ("not_prefix_matches_regex", [1, 2]),
    ("suffix_matches_regex", [2]),
    ("not_suffix_matches_regex", [0, 1]),
    ("matches_regex_case_insensitive", [0, 1, 2]),
    ("not_prefix_matches_regex_case_insensitive", [2]),
]

CASES = {
    f"regex.{operator}": Case(
        rule=rule(
            "  all:\n    - " + (_LEAF % (operator, _WIDTH.get(operator, ""))) + "\n"
        ),
        target={"dataset_id": "example"},
        tables=_TABLE,
        expected=expected_findings("example", rows),
    )
    for operator, rows in _OPERATORS
}

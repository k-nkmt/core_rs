"""Specification cases."""

from .helpers import expected_findings, rule
from .model import Case


CASES = {
    "presence.exists.present_column": Case(
        rule=rule("  all:\n    - {name: K, operator: exists}\n"),
        target={"dataset_id": "example"},
        tables={"example": [{"K": ["A", "B"]}]},
        expected=expected_findings("example", [0, 1]),
    ),
    "presence.exists.absent_column": Case(
        rule=rule("  all:\n    - {name: MISSING, operator: exists}\n"),
        target={"dataset_id": "example"},
        tables={"example": [{"K": ["A", "B"]}]},
        expected={
            "status": "succeeded",
            "outcome": "pass",
            "record_findings": [],
        },
    ),
    "presence.not_exists.absent_column": Case(
        rule=rule("  all:\n    - {name: MISSING, operator: not_exists}\n"),
        target={"dataset_id": "example"},
        tables={"example": [{"K": ["A", "B"]}]},
        expected=expected_findings("example", [0, 1]),
    ),
    "presence.not_exists.present_column": Case(
        rule=rule("  all:\n    - {name: K, operator: not_exists}\n"),
        target={"dataset_id": "example"},
        tables={"example": [{"K": ["A", "B"]}]},
        expected={
            "status": "succeeded",
            "outcome": "pass",
            "record_findings": [],
        },
    ),
}

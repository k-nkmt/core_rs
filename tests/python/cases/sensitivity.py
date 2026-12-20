"""Specification cases."""

from .helpers import expected_findings, rule
from .model import Case


CASES = {
    "sensitivity.record": Case(
        rule=rule("  all:\n    - {name: FLAG, operator: equal_to, value: 1}\n"),
        target={"dataset_id": "example"},
        tables={"example": [{"FLAG": [0, 1]}]},
        expected=expected_findings("example", [1]),
    ),
    "sensitivity.dataset": Case(
        rule=rule(
            "  all:\n    - {name: FLAG, operator: equal_to, value: 1}\n",
            sensitivity="Dataset",
            outputs="[TEXT]",
        ),
        target={"dataset_id": "example"},
        tables={
            "example": [
                {"FLAG": [0, 1], "TEXT": ["A,B", "C\\D"]},
                {"FLAG": [0, 1, 0], "TEXT": ["A,B", "Z", "Z"]},
            ]
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [],
            "dataset_finding": {
                "dataset_id": "example",
                "message": "matched",
                "failing_rows": [
                    {"batch_ordinal": 0, "row_in_batch": 1, "global_row": 1},
                    {"batch_ordinal": 1, "row_in_batch": 1, "global_row": 3},
                ],
                "values": {
                    "TEXT": {
                        "value": r"A\,B, C\\D, Z",
                        "contributions": [
                            {
                                "value": "A,B",
                                "rows": [
                                    {
                                        "batch_ordinal": 0,
                                        "row_in_batch": 0,
                                        "global_row": 0,
                                    },
                                    {
                                        "batch_ordinal": 1,
                                        "row_in_batch": 0,
                                        "global_row": 2,
                                    },
                                ],
                            },
                            {
                                "value": "C\\D",
                                "rows": [
                                    {
                                        "batch_ordinal": 0,
                                        "row_in_batch": 1,
                                        "global_row": 1,
                                    },
                                ],
                            },
                            {
                                "value": "Z",
                                "rows": [
                                    {
                                        "batch_ordinal": 1,
                                        "row_in_batch": 1,
                                        "global_row": 3,
                                    },
                                    {
                                        "batch_ordinal": 1,
                                        "row_in_batch": 2,
                                        "global_row": 4,
                                    },
                                ],
                            },
                        ],
                    }
                },
            },
        },
    ),
}

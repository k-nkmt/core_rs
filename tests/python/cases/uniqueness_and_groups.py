"""Specification cases: the table-wide uniqueness and consistency operators."""

from .helpers import finding, rule
from .model import Case

_IETESTCD = ["EXCL09", "INCL01", "EXCL05", "EXCL09", "INCL02", "EXCL10", "EXCL10"]
_TIVERS = [
    "ORIGINAL",
    "ORIGINAL",
    "AMENDMENT 1",
    "ORIGINAL",
    "AMENDMENT 1",
    "AMENDMENT 1",
    "AMENDMENT 1",
]

_ARM = ["PLACEBO", "PLACEBO", "ACTIVE", "ACTIVE", "OPEN LABEL", "SCREEN FAILURE"]
_ARMCD = ["PBO", "PBO", "ACT", "ACT2", "ACT2", "SCR"]

CASES = {
    "uniqueness.is_not_unique_set": Case(
        rule=rule(
            "  all:\n"
            "    - name: IETESTCD\n"
            "      operator: is_not_unique_set\n"
            "      value: TIVERS\n",
            outputs="[IETESTCD, TIVERS]",
        ),
        target={"dataset_id": "ti"},
        tables={
            "ti": [{"IETESTCD": _IETESTCD, "TIVERS": _TIVERS}],
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                finding(
                    "ti",
                    row,
                    values={
                        "IETESTCD": _IETESTCD[row],
                        "TIVERS": _TIVERS[row],
                    },
                )
                for row in (0, 3, 5, 6)
            ],
        },
    ),
    "uniqueness.is_not_unique_relationship": Case(
        rule=rule(
            "  all:\n"
            "    - name: ARM\n"
            "      operator: is_not_unique_relationship\n"
            "      value: ARMCD\n",
            outputs="[ARM, ARMCD]",
        ),
        target={"dataset_id": "dm"},
        tables={
            "dm": [{"ARM": _ARM, "ARMCD": _ARMCD}],
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                finding(
                    "dm",
                    row,
                    values={"ARM": _ARM[row], "ARMCD": _ARMCD[row]},
                )
                for row in (2, 3, 4)
            ],
        },
    ),
}

CASES.update(
    {
        "consistency.has_same_values": Case(
            rule=rule(
                "  all:\n"
                "    - name: MHCAT\n"
                "      operator: non_empty\n"
                "    - name: MHCAT\n"
                "      operator: has_same_values\n",
                sensitivity="Dataset",
                outputs="[MHCAT]",
            ),
            target={"dataset_id": "mh"},
            tables={
                "mh": [{"MHCAT": ["GENERAL"]}, {"MHCAT": ["GENERAL"]}],
            },
            expected={
                "status": "succeeded",
                "outcome": "fail",
                "record_findings": [],
                "dataset_finding": {
                    "dataset_id": "mh",
                    "message": "matched",
                    "failing_rows": [
                        {"batch_ordinal": 0, "row_in_batch": 0, "global_row": 0},
                        {"batch_ordinal": 1, "row_in_batch": 0, "global_row": 1},
                    ],
                    "values": {
                        "MHCAT": {
                            "value": "GENERAL",
                            "contributions": [
                                {
                                    "value": "GENERAL",
                                    "rows": [
                                        {
                                            "batch_ordinal": 0,
                                            "row_in_batch": 0,
                                            "global_row": 0,
                                        },
                                        {
                                            "batch_ordinal": 1,
                                            "row_in_batch": 0,
                                            "global_row": 1,
                                        },
                                    ],
                                }
                            ],
                        }
                    },
                },
            },
        ),
        "consistency.is_inconsistent_across_dataset": Case(
            rule=rule(
                "  all:\n"
                "    - name: --ELTM\n"
                "      operator: is_inconsistent_across_dataset\n"
                "      value: [DOMAIN, VISITNUM]\n"
                "      where_populated_columns: [PCTPT, --ELTM]\n",
                outputs="[--ELTM]",
            ),
            target={"dataset_id": "pc", "domain": "PC"},
            tables={
                "pc": [
                    {
                        "DOMAIN": ["PC", "PC", "PC", "PC"],
                        "VISITNUM": [1, 1, 1, 1],
                        "PCELTM": ["4H", "8H", None, "8H"],
                        "PCTPT": ["T1", "T1", "T1", ""],
                    }
                ],
            },
            expected={
                "status": "succeeded",
                "outcome": "fail",
                "record_findings": [
                    finding("pc", 0, values={"PCELTM": "4H"}),
                    finding("pc", 1, values={"PCELTM": "8H"}),
                ],
            },
        ),
    }
)

CASES.update(
    {
        "uniqueness.present_on_multiple_rows_within": Case(
            rule=rule(
                "  all:\n"
                "    - name: DSCAT\n"
                "      operator: equal_to\n"
                "      value: DISPOSITION EVENT\n"
                "      value_is_literal: true\n"
                "    - name: DSCAT\n"
                "      operator: present_on_multiple_rows_within\n"
                "      within: USUBJID\n"
                "    - name: EPOCH\n"
                "      operator: empty\n",
                outputs="[DSCAT, EPOCH]",
            ),
            target={"dataset_id": "ds", "domain": "DS"},
            tables={
                "ds": [
                    {
                        "USUBJID": ["S1", "S1", "S1"],
                        "DSCAT": [
                            "DISPOSITION EVENT",
                            "DISPOSITION EVENT",
                            "OTHER",
                        ],
                        "EPOCH": [None, "SCREENING", None],
                    }
                ],
            },
            expected={
                "status": "succeeded",
                "outcome": "fail",
                "record_findings": [
                    finding(
                        "ds",
                        0,
                        values={"DSCAT": "DISPOSITION EVENT", "EPOCH": None},
                    )
                ],
            },
        ),
        "uniqueness.not_present_on_multiple_rows_within": Case(
            rule=rule(
                "  all:\n"
                "    - name: RELID\n"
                "      operator: not_present_on_multiple_rows_within\n"
                "      within: USUBJID\n",
                outputs="[RELID]",
            ),
            target={"dataset_id": "relrec", "domain": "RELREC"},
            tables={
                "relrec": [
                    {
                        "RELID": ["AEDS", "AECM1", "AECM1"],
                        "USUBJID": [None, "CDISC001", "CDISC001"],
                    }
                ],
            },
            expected={
                "status": "succeeded",
                "outcome": "fail",
                "record_findings": [
                    finding("relrec", 0, values={"RELID": "AEDS"})
                ],
            },
        ),
    }
)

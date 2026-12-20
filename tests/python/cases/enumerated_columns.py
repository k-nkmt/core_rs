"""Specification cases: the two enumerated-column operators."""

from pathlib import Path

from .helpers import expected_findings, finding, rule
from .model import Case

_FIXTURES = Path(__file__).resolve().parents[2] / "fixtures" / "enumerated_columns"

ENUMERATED_CONSISTENCY_RULE = (_FIXTURES / "enumerated_column_consistency.yaml").read_text().rstrip("\n")

_TS_TARGET = {"dataset_id": "ts", "domain": "TS", "dataset_class": "TRIAL DESIGN"}

_TS_ROWS = [
    ("G1", "INDICATION", "OBJECTIVE A", "DETAIL A", None),
    ("G2", "INDICATION", None, "DETAIL B", None),
    ("G3", "INDICATION", "OBJECTIVE C", "", "PINF"),
]


def _ts_finding(row):
    group, parm, value, _, _ = _TS_ROWS[row]
    return finding(
        "ts",
        row,
        values={"TSGRPID": group, "TSPARMCD": parm, "TSVAL": value},
        message="An earlier enumerated TSVAL column is empty while a later one is populated.",
    )


CASES = {
    "enumerated_columns.enumerated_column_consistency": Case(
        rule=ENUMERATED_CONSISTENCY_RULE,
        target=_TS_TARGET,
        tables={
            "ts": [
                {
                    "TSGRPID": [group for group, *_ in _TS_ROWS],
                    "TSPARMCD": [parm for _, parm, *_ in _TS_ROWS],
                    "TSVAL": [value for *_, value, _, _ in _TS_ROWS],
                    "TSVAL1": [suffix for *_, suffix, _ in _TS_ROWS],
                    "TSVALNF": [text for *_, text in _TS_ROWS],
                }
            ]
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [_ts_finding(1)],
        },
    ),
    "enumerated_columns.core_002097": Case(
        rule=rule(
            "  all:\n"
            "    - name: RACE\n"
            "      operator: not_in_enumerated_columns\n"
            "      value: BLACK OR AFRICAN AMERICAN\n"
            "      value_is_literal: true\n"
        ),
        target={"dataset_id": "dm", "domain": "DM"},
        tables={
            "dm": [
                {
                    "RACE": [
                        "MULTIPLE",
                        "MULTIPLE",
                        "BLACK OR AFRICAN AMERICAN",
                        None,
                    ],
                    "RACE1": ["BLACK OR AFRICAN AMERICAN", "WHITE", None, ""],
                    "RACE2": ["WHITE", None, None, None],
                }
            ]
        },
        expected=expected_findings("dm", [1, 3]),
    ),
}

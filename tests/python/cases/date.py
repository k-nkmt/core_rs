"""Specification cases: the eleven adopted date operators."""

from pathlib import Path

from .helpers import finding
from .model import Case

_FIXTURES = Path(__file__).resolve().parents[2] / "fixtures" / "date"
_DURATION_FIXTURES = Path(__file__).resolve().parents[2] / "fixtures" / "duration_and_interval"

ISO_DATE_FORMAT_RULE = (_FIXTURES / "iso_date_format.yaml").read_text()
DATE_ORDERING_RULE = (_FIXTURES / "date_ordering_check.yaml").read_text()


def _duration_fixture(name):
    text = (_DURATION_FIXTURES / name).read_text()
    return "\n".join(line.rstrip() for line in text.splitlines())


DURATION_FORMAT_RULE = _duration_fixture("positive_duration_format.yaml")
INTERVAL_FORMAT_RULE = _duration_fixture("evaluation_interval_format.yaml")

_TS_TARGET = {"dataset_id": "ts", "domain": "TS", "dataset_class": "TRIAL DESIGN"}
_DM_TARGET = {"dataset_id": "dm", "domain": "DM", "dataset_class": "SPECIAL PURPOSE"}
_QS_TARGET = {"dataset_id": "qs", "domain": "QS"}

_TS_ROWS = [
    ("DCUTDTC", "2023-02-30"),
    ("DCUTDTC", "2023-02-25"),
    ("AGEMAX", "99"),
    ("DCUTDTC", "2003-12/2004-01"),
    ("DCUTDTC", "2023-01-32"),
    ("DCUTDTC", None),
    ("DCUTDTC", ""),
]


def _ts_findings(rows):
    return [
        finding(
            "ts",
            row,
            values={
                "TSPARMCD": _TS_ROWS[row][0],
                "TSVAL": _TS_ROWS[row][1],
            },
            message="TSVAL is not a valid ISO 8601 date for the parameter.",
        )
        for row in rows
    ]


_RF_ROWS = [
    ("2019-03-20", "2018-02-20T09:40"),
    ("2018-02-20T09:41", "2018-02-20T09:40"),
    ("2018-02-21T09:50", "2018-02-20"),
    ("2018-02-20T8:00", "2018-02-20"),
]


def _rf_findings(rows):
    return [
        finding(
            "dm",
            row,
            values={
                "RFICDTC": _RF_ROWS[row][0],
                "RFXSTDTC": _RF_ROWS[row][1],
            },
            message="RFICDTC is later than RFXSTDTC.",
        )
        for row in rows
    ]


_AGEMIN_ROWS = [
    ("AGEMIN", "04/01/2015"),
    ("AGEMIN", "100"),
    ("AGEMIN", "string"),
    ("AGEMIN", "-P18Y"),
    ("AGEMIN", "P40Y"),
    ("AGEMIN", None),
    ("AGEMAX", "-P1D"),
    ("DCUTDTC", "44532"),
]


def _agemin_findings(rows):
    return [
        finding(
            "ts",
            row,
            values={
                "TSVAL": _AGEMIN_ROWS[row][1],
                "TSPARMCD": _AGEMIN_ROWS[row][0],
            },
            message="TSVAL is not a positive ISO 8601 duration for the parameter.",
        )
        for row in rows
    ]


_EVLINT_VALUES = [
    "-P2",
    "-2W",
    "2013-12-15T10:00",
    "2013-12-15T10:00/-P2",
    "2W/2013-12-15T10:00",
    "-P2/4W",
]


def _evlint_findings(rows):
    return [
        finding(
            "qs",
            row,
            values={
                "QSEVLINT": _EVLINT_VALUES[row],
            },
            message="--EVLINT is not a valid ISO 8601 duration or interval.",
        )
        for row in rows
    ]


CASES = {
    "date.iso_date_format": Case(
        rule=ISO_DATE_FORMAT_RULE,
        target=_TS_TARGET,
        tables={
            "ts": [
                {
                    "TSPARMCD": [parm for parm, _ in _TS_ROWS],
                    "TSVAL": [value for _, value in _TS_ROWS],
                }
            ]
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": _ts_findings([0, 4, 5, 6]),
        },
    ),
    "date.date_ordering": Case(
        rule=DATE_ORDERING_RULE,
        target=_DM_TARGET,
        tables={
            "dm": [
                {
                    "RFICDTC": [left for left, _ in _RF_ROWS],
                    "RFXSTDTC": [right for _, right in _RF_ROWS],
                }
            ]
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": _rf_findings([0, 1, 2]),
        },
    ),
    "date.duration_format": Case(
        rule=DURATION_FORMAT_RULE,
        target=_TS_TARGET,
        tables={
            "ts": [
                {
                    "TSPARMCD": [parm for parm, _ in _AGEMIN_ROWS],
                    "TSVAL": [value for _, value in _AGEMIN_ROWS],
                }
            ]
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": _agemin_findings([0, 1, 2, 3]),
        },
    ),
    "date.interval_format": Case(
        rule=INTERVAL_FORMAT_RULE,
        target=_QS_TARGET,
        tables={
            "qs": [
                {
                    "QSEVLINT": _EVLINT_VALUES,
                }
            ]
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": _evlint_findings(range(6)),
        },
    ),
}

"""Specification cases: the two adjacent-row operators."""

from .helpers import finding, rule
from .model import Case

_SE_TARGET = {"dataset_id": "se", "domain": "SE", "dataset_class": "EVENTS"}

_USUBJID = ["A", "B", "A", "C", "B", "D", "D", "E", "E"]
_SESTDTC = [
    "2012-11-30",
    "2013-01-01",
    "2012-11-23",
    "2012-01-01",
    "2012-12-31",
    None,
    "2014-01-01",
    "2015-01-01",
    "2015-01-01",
]
_SEENDTC = [
    None,
    "2013-01-02",
    "2012-11-29",
    "",
    "",
    None,
    "2014-01-01",
    None,
    "2015-01-01",
]

_SE_TABLE = [{"USUBJID": _USUBJID, "SESTDTC": _SESTDTC, "SEENDTC": _SEENDTC}]


def _se_finding(row):
    return finding(
        "se",
        row,
        values={"SEENDTC": _SEENDTC[row]},
    )


CASES = {
    "adjacent_rows.next_corresponding_record": Case(
        rule=rule(
            "  all:\n"
            "    - name: SEENDTC\n"
            "      operator: does_not_have_next_corresponding_record\n"
            "      ordering: SESTDTC\n"
            "      value: SESTDTC\n"
            "      within: USUBJID\n",
            outputs="[SEENDTC]",
        ),
        target=_SE_TARGET,
        tables={"se": _SE_TABLE},
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [_se_finding(row) for row in (2, 4, 6, 7)],
        },
    ),
    "adjacent_rows.empty_within_except_last_row": Case(
        rule=rule(
            "  all:\n"
            "    - name: SEENDTC\n"
            "      operator: empty_within_except_last_row\n"
            "      ordering: SESTDTC\n"
            "      value: USUBJID\n",
            outputs="[SEENDTC]",
        ),
        target=_SE_TARGET,
        tables={"se": _SE_TABLE},
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [_se_finding(row) for row in (4, 7)],
        },
    ),
}

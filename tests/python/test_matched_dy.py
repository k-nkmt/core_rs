"""Public ``evaluate_rule`` acceptance smoke tests for the joined
``dy`` operation — a lone ``dy`` beside a Basic ``Match Datasets``
projecting the per-pair ``Int64`` study-day difference of a target
date column against the matched table's ``RFSTDTC`` (the
CORE-900001 shape)."""

import unittest

import pyarrow as pa

from core_rs import (
    BasicMatch,
    BooleanLogic,
    Operator,
    Rule,
    evaluate_rule,
)
from core_rs import operations as ops

from case_runner import submission

RULE_YAML = """\
Core: {Id: CORE-900001, Version: "1", Status: Draft}
Description: dy check
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Check:
  all:
    - name: --DY
      operator: non_empty
    - name: --DTC
      operator: is_complete_date
    - name: RFSTDTC
      operator: is_complete_date
    - name: --DY
      operator: not_equal_to
      value: $value_dy_algorithm
Match Datasets:
  - Keys:
      - USUBJID
    Name: DM
Operations:
  - id: $value_dy_algorithm
    name: --DTC
    operator: dy
Outcome:
  Message: bad day
  Output Variables:
    - $value_dy_algorithm
    - --DY
    - RFSTDTC
Rule Type: Record Data
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Sensitivity: Record
"""

EX = {"dataset_id": "ex-id", "domain": "EX", "dataset_class": "EVENTS"}
DM = {"dataset_id": "dm-id", "name": "DM", "domain": "DM"}


def ex_table():
    return pa.table(
        {
            "USUBJID": pa.array(["A", "B"], type=pa.string()),
            "EXDTC": pa.array(["2020-01-06", "2020-02-04"], type=pa.string()),
            "EXDY": pa.array([6, 4], type=pa.int64()),
        }
    )


def dm_table():
    return pa.table(
        {
            "USUBJID": pa.array(["A", "B"], type=pa.string()),
            "RFSTDTC": pa.array(["2020-01-02", "2020-02-01"], type=pa.string()),
        }
    )


def tables(ex):
    return submission({"ex-id": ex, "dm-id": dm_table()}, EX, DM)


class MatchedDy(unittest.TestCase):
    def test_yaml_joined_dy(self):
        ex, dm = evaluate_rule(RULE_YAML, tables(ex_table())).reports
        self.assertEqual((ex.status, ex.outcome), ("succeeded", "fail"))
        # `dy("2020-01-06", "2020-01-02") = 5` against `EXDY = 6`;
        # `B` computes the matching `dy = 4` and passes.
        self.assertEqual(len(ex.findings), 1)
        finding = ex.findings[0]
        self.assertEqual(finding.row_number, 1)
        self.assertEqual(finding.values["$value_dy_algorithm"], 5)
        self.assertEqual(finding.values["EXDY"], 6)
        self.assertEqual(finding.values["RFSTDTC"], "2020-01-02")

    def test_yaml_pass_and_to_dict(self):
        ex = pa.table(
            {
                "USUBJID": pa.array(["A"], type=pa.string()),
                "EXDTC": pa.array(["2020-01-06"], type=pa.string()),
                "EXDY": pa.array([5], type=pa.int64()),
            }
        )
        ex, _ = evaluate_rule(RULE_YAML, tables(ex)).reports
        self.assertEqual(ex.outcome, "pass")
        self.assertEqual(ex.findings, ())
        self.assertEqual(ex.to_dict()["findings"], [])

    def test_code_built_dy(self):
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.non_empty("EXDY"),
                    Operator.is_complete_date("EXDTC"),
                    Operator.is_complete_date("RFSTDTC"),
                    Operator.not_equal_to("EXDY", column="$value_dy_algorithm"),
                ]
            ),
            message="bad day",
            sensitivity="record",
            basic_match=BasicMatch(
                "DM", [("USUBJID", "USUBJID")], join="inner"
            ),
            operations=[
                ops.dy("$value_dy_algorithm", name="--DTC")
            ],
            output_variables=["$value_dy_algorithm", "EXDY"],
        )
        ex, dm = rule.evaluate(tables(ex_table())).reports
        self.assertEqual((ex.status, ex.outcome), ("succeeded", "fail"))
        self.assertEqual(len(ex.findings), 1)
        self.assertEqual(ex.findings[0].values["$value_dy_algorithm"], 5)

    def test_dy_without_match_is_unsupported(self):
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.not_equal_to(
                        "EXDY", column="$value_dy_algorithm"
                    )
                ]
            ),
            message="bad day",
            sensitivity="record",
            operations=[
                ops.dy("$value_dy_algorithm", name="--DTC")
            ],
        )
        result = rule.evaluate(tables(ex_table()))
        self.assertIsNotNone(result.diagnostic)


if __name__ == "__main__":
    unittest.main()

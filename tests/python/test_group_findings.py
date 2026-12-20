"""`Sensitivity: Group` findings through the public Python API —
reduced CORE-900001: a `Record Data` rule with `Grouping_Variables`
coalesces each row failure under its declared key tuple, `null` keys
group together apart from empty text, and `to_dict` round-trips the
`GroupFinding` shape."""

import unittest

import pyarrow as pa

from core_rs import BooleanLogic, GroupFinding, Operator, Rule, evaluate_rule

from case_runner import table_with_attributes


RULE_YAML = """\
Core: {Id: TESTGROUP1, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Group
Grouping_Variables: [TSGRPID]
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: value mismatch
  Output Variables: [TSGRPID, TSPARMCD, TSVAL]
Check:
  all:
    - name: TSPARMCD
      operator: equal_to
      value: PCLAS
      value_is_literal: true
    - name: TSVAL
      operator: empty
"""


def ts_table(rows):
    return table_with_attributes(
        pa.table(
            {
                "TSGRPID": pa.array([row[0] for row in rows], type=pa.string()),
                "TSPARMCD": pa.array([row[1] for row in rows], type=pa.string()),
                "TSVAL": pa.array([row[2] for row in rows], type=pa.string()),
            }
        ),
        name="TS",
        domain="TS",
    )


class GroupFindings(unittest.TestCase):
    def test_grouped_failures_coalesce_by_key(self):
        table = ts_table(
            [
                ("A", "PCLAS", None),
                ("A", "STYPE", "x"),
                (None, "PCLAS", None),
                ("", "PCLAS", None),
                ("A", "PCLAS", ""),
            ]
        )
        result = evaluate_rule(RULE_YAML, [table])
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(result.sensitivity, "group")
        self.assertEqual(len(report.findings), 3)
        group_a, group_null, group_empty = report.findings
        self.assertIsInstance(group_a, GroupFinding)
        self.assertEqual(group_a.key, {"TSGRPID": "A"})
        self.assertEqual(
            [f.row_number for f in group_a.contributors], [1, 5]
        )
        self.assertEqual(group_null.key, {"TSGRPID": None})
        self.assertEqual([f.row_number for f in group_null.contributors], [3])
        self.assertEqual(group_empty.key, {"TSGRPID": ""})
        self.assertEqual([f.row_number for f in group_empty.contributors], [4])
        self.assertEqual(result.message, "value mismatch")
        self.assertEqual(
            group_a.contributors[0].values,
            {"TSGRPID": "A", "TSPARMCD": "PCLAS", "TSVAL": None},
        )

    def test_group_finding_to_dict(self):
        table = ts_table([("A", "PCLAS", None), ("A", "PCLAS", None)])
        report = evaluate_rule(RULE_YAML, [table]).reports[0]
        (finding,) = report.findings
        self.assertEqual(
            finding.to_dict(),
            {
                "key": {"TSGRPID": "A"},
                "contributors": [
                    {
                        "row_number": 1,
                        "values": {
                            "TSGRPID": "A",
                            "TSPARMCD": "PCLAS",
                            "TSVAL": None,
                        },
                    },
                    {
                        "row_number": 2,
                        "values": {
                            "TSGRPID": "A",
                            "TSPARMCD": "PCLAS",
                            "TSVAL": None,
                        },
                    },
                ],
            },
        )

    def test_code_built_group_rule(self):
        rule = Rule.record_data(
            check=BooleanLogic.all([Operator.empty("TSVAL")]),
            message="value mismatch",
            sensitivity="group",
            output_variables=["TSPARMCD", "TSVAL"],
            grouping_variables=["TSGRPID"],
        )
        table = ts_table(
            [("A", "P", None), ("B", "P", "x"), ("A", "P", None)]
        )
        (report,) = rule.evaluate([table]).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (group,) = report.findings
        self.assertEqual(group.key, {"TSGRPID": "A"})
        self.assertEqual([f.row_number for f in group.contributors], [1, 3])
        self.assertEqual(
            group.contributors[0].values, {"TSPARMCD": "P", "TSVAL": None}
        )

    def test_record_sensitivity_keeps_row_findings(self):
        yaml = RULE_YAML.replace("Sensitivity: Group", "Sensitivity: Record")
        table = ts_table([("A", "PCLAS", None), ("A", "PCLAS", None)])
        report = evaluate_rule(yaml, [table]).reports[0]
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual([f.row_number for f in report.findings], [1, 2])
        self.assertFalse(isinstance(report.findings[0], GroupFinding))


if __name__ == "__main__":
    unittest.main()

    def test_float32_and_decimal_grouping_keys(self):
        yaml = RULE_YAML.replace("Grouping_Variables: [TSGRPID]", "Grouping_Variables: [G]")
        for arrow_type, values in [
            (pa.float32(), [0.0, -0.0, float("nan"), None]),
            (
                pa.decimal128(10, 2),
                [__import__("decimal").Decimal("1.20"), __import__("decimal").Decimal("1.2"), None],
            ),
        ]:
            with self.subTest(type=str(arrow_type)):
                rows = len(values)
                table = table_with_attributes(
                    pa.table(
                        {
                            "G": pa.array(values, type=arrow_type),
                            "TSPARMCD": pa.array(["PCLAS"] * rows),
                            "TSVAL": pa.array([None] * rows),
                        }
                    ),
                    name="TS",
                    domain="TS",
                )
                report = evaluate_rule(yaml, [table]).reports[0]
                self.assertEqual(report.status, "succeeded")
                if arrow_type == pa.float32():
                    # +0.0 and -0.0 coalesce; NaN and null are both the
                    # missing key.
                    self.assertEqual(len(report.findings), 2)
                    self.assertEqual(report.findings[0].key["G"], 0.0)
                    self.assertEqual(
                        [f.row_number for f in report.findings[0].contributors], [1, 2]
                    )
                    self.assertIsNone(report.findings[1].key["G"])
                else:
                    # Decimal scale spellings of the same value coalesce;
                    # null remains the missing key.
                    self.assertEqual(len(report.findings), 2)
                    self.assertEqual(str(report.findings[0].key["G"]), "1.2")
                    self.assertEqual(
                        [f.row_number for f in report.findings[0].contributors], [1, 2]
                    )
                    self.assertIsNone(report.findings[1].key["G"])

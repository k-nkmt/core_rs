import json
import sys
import tempfile
import unittest
from decimal import Decimal
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))

import pyarrow as pa

from core_rs import evaluate_rule
from case_runner import table_with_attributes
from check_published_fixtures import report, result_for_json, scalar_for_json


RULE_YAML = """\
Core: {Id: TESTDECIMAL, Version: "1", Status: Draft}
Description: decimal output test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [EX]}
Outcome:
  Message: populated dose
  Output Variables: [DOSE]
Check:
  all:
    - name: DOSE
      operator: non_empty
"""


class DecimalOutput(unittest.TestCase):
    def test_decimal_output_is_exact_decimal_not_context_rounded(self):
        scale2 = pa.decimal128(38, 2)
        table = table_with_attributes(
            pa.table({"DOSE": pa.array([None, Decimal("0.00"), Decimal("1.20")], type=scale2)}),
            name="EX",
            domain="EX",
        )
        (report_result,) = evaluate_rule(RULE_YAML, [table]).reports
        self.assertEqual(report_result.status, "succeeded")
        values = [finding.values["DOSE"] for finding in report_result.findings]
        self.assertEqual(values, [Decimal("0.00"), Decimal("1.20")])
        self.assertEqual([value.as_tuple().exponent for value in values], [-2, -2])
        self.assertEqual(
            report_result.to_dict()["findings"][1]["values"]["DOSE"], Decimal("1.20")
        )

        precise = Decimal("12.345678901234567890")
        precise_table = table_with_attributes(
            pa.table({"DOSE": pa.array([precise], type=pa.decimal128(38, 18))}),
            name="EX",
            domain="EX",
        )
        precise_report = evaluate_rule(RULE_YAML, [precise_table]).reports[0]
        precise_value = precise_report.findings[0].values["DOSE"]
        self.assertEqual(precise_value, precise)
        self.assertEqual(str(precise_value), "12.345678901234567890")
        self.assertEqual(precise_value.as_tuple().exponent, -18)

    def test_jsonl_converts_only_result_decimals_to_canonical_text(self):
        result = {
            "reports": [
                {
                    "status": "succeeded",
                    "findings": [
                        {"values": {"A": Decimal("1.000000000000000001"), "B": Decimal("1.20")}}
                    ]
                }
            ]
        }
        rendered = result_for_json(result)
        self.assertEqual(
            rendered["reports"][0]["findings"][0]["values"],
            {"A": "1.000000000000000001", "B": "1.2"},
        )
        self.assertIsInstance(result["reports"][0]["findings"][0]["values"]["A"], Decimal)

        row = {
            "rule_id": "R",
            "case_id": "C",
            "execution": "succeeded",
            "result": result,
            "conformance": {"status": "different", "reason": "", "differences": [
                {"field": "x", "expected": Decimal("1.20"), "actual": Decimal("1.2")}
            ]},
            "upstream": {"status": "not_comparable", "reason": "", "differences": []},
            "strict": {"status": "not_compared"},
        }
        metadata = {"subset": True, "engine": "e", "fixture": "f", "runner": "r",
                    "command": "test"}
        with tempfile.TemporaryDirectory() as directory:
            report([row], Path(directory), metadata)
            written = json.loads((Path(directory) / "cases.jsonl").read_text(encoding="utf-8"))
        self.assertEqual(
            written["result"]["reports"][0]["findings"][0]["values"]["A"],
            "1.000000000000000001",
        )
        self.assertEqual(
            written["conformance"]["differences"][0]["expected"],
            scalar_for_json(Decimal("1.20")),
        )


if __name__ == "__main__":
    unittest.main()

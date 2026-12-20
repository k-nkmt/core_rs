import unittest

import pyarrow as pa

from core_rs import evaluate_rule

from case_runner import submission, table_with_attributes
from cases.fixtures import MS_MB_PRESENCE_RULE, MS_TARGET as TARGET


# The pinned CORE-900001 rule (CG0191), verbatim.
RECORD_RULE = """\
Core:
  Id: TESTRULE01
  Version: "1"
  Status: Draft
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: value mismatch
Check:
  all:
    - name: IDVAR
      operator: equal_to
      value: VISIT
      value_is_literal: true
"""


class DomainPresenceTest(unittest.TestCase):
    def test_ms_only_reports_scalar_outputs(self):
        result = evaluate_rule(MS_MB_PRESENCE_RULE, submission({}, TARGET))
        self.assertEqual(result.sensitivity, "dataset")
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(report.finding_count, 1)
        (finding,) = report.findings
        self.assertEqual(finding.failing_row_numbers, ())
        self.assertEqual(
            dict(finding.values),
            {
                "MS": {"value": "ms.xpt", "source_input_index": 0},
                "MB": {"value": None, "source_input_index": None},
            },
        )

    def test_missing_identity_attribute_is_incomplete(self):
        result = evaluate_rule(
            MS_MB_PRESENCE_RULE,
            [table_with_attributes(
                pa.table({}), domain="MS", dataset_class="FINDINGS"
            )],
        )
        self.assertEqual(result.status, "accepted")
        (report,) = result.reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_attribute")
        self.assertEqual(report.findings, ())

    def test_record_data_loads_the_target_table(self):
        table = pa.table({"IDVAR": pa.array(["VISIT", "OTHER"], type=pa.string())})
        result = evaluate_rule(RECORD_RULE, [table])
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual([f.row_number for f in report.findings], [1])

    def test_entry_and_table_types_are_validated(self):
        with self.assertRaises(TypeError):
            evaluate_rule(MS_MB_PRESENCE_RULE, {"ms.xpt": pa.table({})})
        with self.assertRaises(TypeError):
            evaluate_rule(MS_MB_PRESENCE_RULE, [pa.table({}), None])
        with self.assertRaises(TypeError):
            evaluate_rule(MS_MB_PRESENCE_RULE, ["not a table"])


if __name__ == "__main__":
    unittest.main()

import unittest

import pyarrow as pa

from core_rs import evaluate_rule

from case_runner import table_with_attributes


RULE = """\
Core:
  Id: TESTRULE01
  Version: "1"
  Status: Draft
Description: Check a term in a findings dataset
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [FINDINGS]}
  Domains: {Include: [LB]}
Outcome:
  Message: Term matched
  Output Variables: [--TERM, SCORE]
Check:
  all:
    - name: --TERM
      operator: equal_to
      value: VISIT
      value_is_literal: true
"""

SCHEMA = pa.schema([("LBTERM", pa.string()), ("SCORE", pa.int64())])


def evaluate(table, rule=RULE):
    return evaluate_rule(
        rule,
        [table_with_attributes(table, domain="LB", dataset_class="FINDINGS")],
    )


class RuleEvaluationTest(unittest.TestCase):
    def test_record_findings_preserve_batch_origins_and_types(self):
        batches = [
            pa.record_batch([["VISIT"], [None]], schema=SCHEMA),
            pa.record_batch([[], []], schema=SCHEMA),
            pa.record_batch([["OTHER", "VISIT"], [7, 42]], schema=SCHEMA),
        ]
        result = evaluate(pa.Table.from_batches(batches))
        self.assertEqual(result.status, "accepted")
        self.assertEqual(result.sensitivity, "record")
        self.assertEqual(result.message, "Term matched")
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(report.finding_count, 2)
        self.assertEqual(
            [finding.row_number for finding in report.findings], [1, 3]
        )
        self.assertEqual(
            [dict(finding.values) for finding in report.findings],
            [{"LBTERM": "VISIT", "SCORE": None}, {"LBTERM": "VISIT", "SCORE": 42}],
        )

    def test_pass_and_empty_table_with_schema(self):
        for table, outcome in [
            (pa.table([["OTHER"], [1]], schema=SCHEMA), "pass"),
            (pa.Table.from_batches([], schema=SCHEMA), "skip"),
        ]:
            with self.subTest(outcome=outcome):
                report = evaluate(table).reports[0]
                self.assertEqual((report.status, report.outcome), ("succeeded", outcome))
                self.assertEqual(report.findings, ())
                if outcome == "skip":
                    self.assertEqual(report.diagnostic.code, "empty_input")

    def test_rule_error_is_reported_with_id_and_source_position(self):
        rule = RULE.replace("Message: Term matched", "Message: null")
        result = evaluate(pa.table([["VISIT"], [1]], schema=SCHEMA), rule)

        self.assertEqual(result.status, "error")
        self.assertEqual(result.rule_id, "TESTRULE01")
        self.assertIsNone(result.sensitivity)
        self.assertEqual(result.reports, ())
        self.assertEqual(result.diagnostic.code, "invalid_definition")
        self.assertEqual(result.diagnostic.path, "Outcome.Message")
        self.assertGreater(result.diagnostic.line, 0)
        self.assertGreater(result.diagnostic.column, 0)

    def test_definition_and_scope_are_checked_before_arrow_import(self):
        table = pa.table([["VISIT"], [1]], schema=SCHEMA).append_column(
            "UNUSED", pa.array([[1]], type=pa.list_view(pa.int64()))
        )
        malformed = RULE.replace("Message: Term matched", "Message: null")
        for rule, domain, dataset_class, status, outcome, path in [
            (malformed, "AE", "FINDINGS", "error", None, "Outcome.Message"),
            (RULE, "AE", None, "succeeded", "skip", "Scope.Domains"),
            (RULE, "LB", None, "succeeded", "skip", "Scope.Classes"),
        ]:
            with self.subTest(path=path):
                result = evaluate_rule(
                    rule,
                    [table_with_attributes(
                        table, domain=domain, dataset_class=dataset_class
                    )],
                )
                if status == "error":
                    self.assertEqual(result.status, "error")
                    self.assertEqual(result.diagnostic.path, path)
                    self.assertEqual(result.reports, ())
                else:
                    (report,) = result.reports
                    self.assertEqual((report.status, report.outcome), (status, outcome))
                    self.assertEqual(report.diagnostic.path, path)

        with self.assertRaisesRegex(ValueError, "cannot import Arrow stream"):
            evaluate(table)

    def test_rejects_non_table_argument(self):
        with self.assertRaisesRegex(TypeError, "pyarrow.Table"):
            evaluate_rule(RULE, {"LBTERM": ["VISIT"]})

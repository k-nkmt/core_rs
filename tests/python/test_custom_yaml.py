"""Simplified custom YAML decoding and evaluation."""

import unittest

import pyarrow as pa

from core_rs import Operator, ReferenceData, evaluate_rule
from case_runner import table_with_attributes


def outcome_yaml(extra=""):
    return extra + """Check:
  all:
    - {name: LOCAL_OUTCOME, operator: from_outcome}
Outcome:
  Message: Custom check failed
"""


CHECK_BODY = """Check:
  all:
    - any:
        - name: TSVCDREF
          operator: equal_to
          value: CDISC
          value_is_literal: true
        - name: TSVCDREF
          operator: equal_to
          value: CDISC CT
          value_is_literal: true
    - name: TSVCDVER
      operator: is_not_contained_by
      value: $valid_dates
Operations:
  - ct_package_types: [SDTM]
    id: $valid_dates
    operator: valid_codelist_dates
Outcome:
  Message: not a published date
  Output Variables: [TSVCDVER, TSVCDREF]
"""

CUSTOM_DATES_RULE = 'Core: {Id: CT-761, Version: "1", Status: Draft}\n' + CHECK_BODY
CDISC_DATES_RULE = """Core: {Id: CT-761, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
""" + CHECK_BODY + """Rule Type: Record Data
Scope:
  Classes: {Include: [TRIAL DESIGN]}
  Domains: {Include: [TS]}
Sensitivity: Record
"""


def ts_table():
    schema = pa.schema(
        {"TSVCDREF": pa.string(), "TSVCDVER": pa.string()},
        metadata={b"domain": b"TS", b"dataset_class": b"TRIAL DESIGN"},
    )
    return pa.Table.from_arrays(
        [
            pa.array(["CDISC", "CDISC"], type=pa.string()),
            pa.array(["2025-03-28", "1999-01-01"], type=pa.string()),
        ],
        schema=schema,
    )


class CustomYamlTests(unittest.TestCase):
    def test_format_argument_is_validated(self):
        with self.assertRaises(TypeError):
            evaluate_rule("Check: {}", [], format=None)
        with self.assertRaises(ValueError):
            evaluate_rule("Check: {}", [], format="yaml")

    def test_record_defaults_match_explicit_sensitivity(self):
        table = pa.table({"LOCAL_OUTCOME": ["pass", "fail"]})
        implicit = evaluate_rule(outcome_yaml(), [table], format="custom")
        explicit = evaluate_rule(
            outcome_yaml("Rule Type: Record Data\nSensitivity: Record\n"),
            [table],
            format="custom",
        )
        self.assertEqual(implicit.to_dict(), explicit.to_dict())
        (report,) = implicit.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual([finding.row_number for finding in report.findings], [2])

    def test_int64_outcomes_match_text_outcomes(self):
        numeric = pa.table({"LOCAL_OUTCOME": pa.array([0, 1, None], type=pa.int64())})
        text = pa.table({"LOCAL_OUTCOME": ["pass", "fail", "skip"]})
        check = Operator.from_outcome("LOCAL_OUTCOME")
        self.assertEqual(check.collect(numeric).to_pylist(), ["pass", "fail", "skip"])
        for table in (numeric, text):
            (report,) = evaluate_rule(outcome_yaml(), [table], format="custom").reports
            self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
            self.assertEqual([finding.row_number for finding in report.findings], [2])

    def test_non_record_rule_type_requires_sensitivity(self):
        prefix = "Rule Type: Dataset Metadata Check\n"
        body = """Check:
  all:
    - {name: dataset_name, operator: non_empty}
Outcome: {Message: x}
"""
        missing = evaluate_rule(prefix + body, [pa.table({"A": [1]})], format="custom")
        self.assertEqual(missing.status, "error")
        self.assertEqual(missing.diagnostic.code, "invalid_definition")
        self.assertEqual(missing.diagnostic.path, "Sensitivity")

        explicit = evaluate_rule(
            prefix + "Sensitivity: Dataset\n" + body,
            [pa.table({"A": [1]})],
            format="custom",
        )
        self.assertEqual(explicit.status, "accepted")

    def test_custom_from_outcome_uses_scope_across_tables(self):
        scope = """Scope:
  Classes: {Include: [FINDINGS]}
  Domains: {Exclude: [QS]}
"""
        yaml = outcome_yaml(scope)
        bad = table_with_attributes(
            pa.table({"LOCAL_OUTCOME": ["pass", "bad"]}),
            domain="LB",
            dataset_class="FINDINGS",
        )
        missing = table_with_attributes(
            pa.table({"OTHER": ["x"]}), domain="LB", dataset_class="FINDINGS"
        )
        good = table_with_attributes(
            pa.table({"LOCAL_OUTCOME": ["pass"]}),
            domain="LB",
            dataset_class="FINDINGS",
        )
        excluded = table_with_attributes(
            pa.table({"OTHER": ["x"]}), domain="QS", dataset_class="FINDINGS"
        )
        result = evaluate_rule(yaml, [bad, missing, good, excluded], format="custom")
        self.assertEqual(
            [(report.status, report.outcome) for report in result.reports],
            [("error", None), ("incomplete", None), ("succeeded", "pass"), ("succeeded", "skip")],
        )
        self.assertIn("row 2", result.reports[0].diagnostic.message)
        self.assertEqual(result.reports[3].diagnostic.code, "out_of_scope")

    def test_dataset_label_is_a_valid_physical_outcome_column(self):
        yaml = """Check:
  all:
    - {name: dataset_label, operator: from_outcome}
Outcome: {Message: x}
"""
        table = pa.table({"dataset_label": ["pass", "fail"]})
        (report,) = evaluate_rule(yaml, [table], format="custom").reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual([finding.row_number for finding in report.findings], [2])

    def test_metadata_outcome_leaf_is_unsupported_before_projection_types(self):
        yaml = """Rule Type: Dataset Metadata Check
Sensitivity: Dataset
Check:
  all:
    - {name: dataset_size, operator: from_outcome}
Outcome: {Message: x}
"""
        result = evaluate_rule(yaml, [pa.table({"dataset_size": [1]})], format="custom")
        self.assertEqual(result.status, "unsupported")
        self.assertEqual(result.diagnostic.code, "unsupported_definition")
        self.assertEqual(result.diagnostic.path, "Check")

    def test_invalid_from_outcome_arguments_are_definition_errors(self):
        yaml = """Check:
  all:
    - {name: LOCAL_OUTCOME, operator: from_outcome, value: pass}
Outcome: {Message: x}
"""
        result = evaluate_rule(yaml, [pa.table({"LOCAL_OUTCOME": ["pass"]})], format="custom")
        self.assertEqual(result.status, "error")
        self.assertEqual(result.diagnostic.code, "invalid_definition")
        self.assertEqual(result.diagnostic.path, "Check.all[0].value")

    def test_original_source_positions_are_preserved(self):
        yaml = """Check:
  all:
    - {name: LOCAL_OUTCOME, operator: from_outcome}
Outcome: {Message: x}
Unknown: true
"""
        result = evaluate_rule(yaml, [], format="custom")
        self.assertEqual(result.status, "error")
        self.assertEqual((result.diagnostic.line, result.diagnostic.column), (5, 10))

    def test_reference_equivalence_and_missing_reference(self):
        references = ReferenceData(ct_catalog=["sdtmct-2025-03-28"])
        table = ts_table()
        custom = evaluate_rule(
            CUSTOM_DATES_RULE, [table], references=references, format="custom"
        )
        cdisc = evaluate_rule(
            CDISC_DATES_RULE, [table], references=references, format="cdisc"
        )
        self.assertEqual(custom.to_dict(), cdisc.to_dict())
        (report,) = custom.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(report.findings[0].row_number, 2)

        missing = evaluate_rule(CUSTOM_DATES_RULE, [table], format="custom")
        (report,) = missing.reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_reference")


if __name__ == "__main__":
    unittest.main()

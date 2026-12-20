"""User-computed outcome columns in direct checks and code-built rules."""

import unittest

import pyarrow as pa

from core_rs import BasicMatch, BooleanLogic, Operator, Rule, Scope, evaluate_rule
from core_rs import operations as ops

from case_runner import table_with_attributes
from cases.helpers import rule as yaml_rule


def outcome_rule(check=None, **kwargs):
    return Rule.record_data(
        check=check or BooleanLogic.all([Operator.from_outcome("LOCAL_OUTCOME")]),
        message="user outcome failed",
        sensitivity="record",
        **kwargs,
    )


class UserOutcomeDirect(unittest.TestCase):
    def test_exact_tags_and_large_utf8(self):
        table = pa.table(
            {
                "LOCAL_OUTCOME": pa.array(
                    ["pass", "fail", "skip"], type=pa.large_string()
                )
            }
        )
        self.assertEqual(
            Operator.from_outcome("LOCAL_OUTCOME").collect(table).to_pylist(),
            ["pass", "fail", "skip"],
        )

    def test_prefixed_name_expands_in_direct_collection(self):
        table = table_with_attributes(
            pa.table({"AEOUT": ["pass", "fail"]}), domain="AE"
        )
        self.assertEqual(
            Operator.from_outcome("--OUT").collect(table).to_pylist(),
            ["pass", "fail"],
        )

    def test_invalid_input_is_not_skip(self):
        for table in (
            pa.table({"OTHER": ["pass"]}),
            pa.table({"LOCAL_OUTCOME": pa.array([], type=pa.float64())}),
            pa.table({"LOCAL_OUTCOME": ["pass", "PASS"]}),
            pa.table({"LOCAL_OUTCOME": pa.array(["pass", None])}),
        ):
            with self.subTest(table=table.schema):
                with self.assertRaises(ValueError):
                    Operator.from_outcome("LOCAL_OUTCOME").collect(table)


class UserOutcomeRules(unittest.TestCase):
    def test_record_rule_reads_original_rows(self):
        table = pa.table({"LOCAL_OUTCOME": ["pass", "fail", "skip"]})
        (report,) = outcome_rule().evaluate([table]).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual([finding.row_number for finding in report.findings], [2])

    def test_prefixed_name_expands_against_the_target_domain(self):
        rule = outcome_rule(
            check=BooleanLogic.all([Operator.from_outcome("--OUT")])
        )
        table = table_with_attributes(
            pa.table({"AEOUT": ["pass", "fail"]}), domain="AE"
        )
        (report,) = rule.evaluate([table]).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual([finding.row_number for finding in report.findings], [2])

    def test_dataset_label_is_a_valid_physical_outcome_column(self):
        table = pa.table({"dataset_label": ["pass", "fail"]})
        rule = outcome_rule(
            check=BooleanLogic.all([Operator.from_outcome("dataset_label")])
        )
        (report,) = rule.evaluate([table]).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual([finding.row_number for finding in report.findings], [2])

    def test_dataset_and_group_sensitivities_use_existing_reporting(self):
        table = pa.table(
            {
                "LOCAL_OUTCOME": ["fail", "fail", "pass"],
                "GRP": ["A", "A", "B"],
            }
        )
        dataset = Rule.record_data(
            check=BooleanLogic.all([Operator.from_outcome("LOCAL_OUTCOME")]),
            message="user outcome failed",
            sensitivity="dataset",
        )
        (report,) = dataset.evaluate([table]).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(report.findings[0].failing_row_numbers, (1, 2))

        group = Rule.record_data(
            check=BooleanLogic.all([Operator.from_outcome("LOCAL_OUTCOME")]),
            message="user outcome failed",
            sensitivity="group",
            grouping_variables=["GRP"],
        )
        (report,) = group.evaluate([table]).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(finding.key, {"GRP": "A"})
        self.assertEqual(
            [contributor.row_number for contributor in finding.contributors], [1, 2]
        )

    def test_composes_with_operations(self):
        check = BooleanLogic.all(
            [
                Operator.from_outcome("LOCAL_OUTCOME"),
                Operator.equal_to("$n", value=pa.scalar(3)),
            ]
        )
        rule = outcome_rule(check=check, operations=[ops.record_count("$n")])
        table = pa.table({"LOCAL_OUTCOME": ["fail", "pass", "fail"]})
        (report,) = rule.evaluate([table]).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual([finding.row_number for finding in report.findings], [1, 3])

    def test_all_skip_uses_the_existing_skip_reporting_contract(self):
        for values in (pa.array(["skip", "skip"]), pa.nulls(2, type=pa.int64())):
            with self.subTest(dtype=values.type):
                table = pa.table({"LOCAL_OUTCOME": values})
                (report,) = outcome_rule().evaluate([table]).reports
                self.assertEqual((report.status, report.outcome), ("succeeded", "skip"))
                self.assertEqual(report.diagnostic.code, "row_skipped")
                self.assertEqual(report.findings, ())

    def test_missing_domain_uses_existing_prefixed_name_binding(self):
        rule = outcome_rule(
            check=BooleanLogic.all([Operator.from_outcome("--OUT")])
        )
        (report,) = rule.evaluate([pa.table({"AEOUT": ["pass"]})]).reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_attribute")
        self.assertIn("--OUT", report.diagnostic.message)

    def test_presence_guard_does_not_hide_invalid_values(self):
        check = BooleanLogic.all(
            [
                Operator.not_exists("LOCAL_OUTCOME"),
                Operator.from_outcome("LOCAL_OUTCOME"),
            ]
        )
        rule = outcome_rule(check=check)
        table = pa.table({"LOCAL_OUTCOME": ["bad"]})
        (report,) = rule.evaluate([table]).reports
        self.assertEqual(report.status, "error")
        self.assertEqual(report.diagnostic.code, "evaluation_error")
        self.assertIn("row 1", report.diagnostic.message)

    def test_input_errors_are_per_table_and_other_tables_continue(self):
        rule = outcome_rule()
        bad = pa.table({"LOCAL_OUTCOME": ["pass", "bad"]})
        missing = pa.table({"OTHER": ["x"]})
        wrong_type = pa.table({"LOCAL_OUTCOME": pa.array([], type=pa.float64())})
        good = pa.table({"LOCAL_OUTCOME": ["pass"]})
        result = rule.evaluate([bad, missing, wrong_type, good])
        self.assertEqual(result.status, "accepted")
        self.assertEqual(
            [(report.status, report.outcome) for report in result.reports],
            [("error", None), ("incomplete", None), ("incomplete", None), ("succeeded", "pass")],
        )
        for report in result.reports[:3]:
            self.assertEqual(report.diagnostic.code, "evaluation_error")
            self.assertEqual(report.findings, ())
        self.assertIn("row 2", result.reports[0].diagnostic.message)
        self.assertIn("LOCAL_OUTCOME", result.reports[1].diagnostic.message)
        self.assertIn("LOCAL_OUTCOME", result.reports[2].diagnostic.message)

        batches = [
            pa.record_batch([pa.array(["pass"])], names=["LOCAL_OUTCOME"]),
            pa.record_batch([pa.array(["pass", "bad"])], names=["LOCAL_OUTCOME"]),
        ]
        (report,) = rule.evaluate([pa.Table.from_batches(batches)]).reports
        self.assertEqual(report.status, "error")
        self.assertIn("row 3", report.diagnostic.message)

    def test_invalid_integer_is_reported_with_its_row_across_batches(self):
        batches = [
            pa.record_batch({"LOCAL_OUTCOME": pa.array([1, None], type=pa.int64())}),
            pa.record_batch({"LOCAL_OUTCOME": pa.array([0, 2], type=pa.int64())}),
        ]
        table = pa.Table.from_batches(batches)
        check = Operator.from_outcome("LOCAL_OUTCOME")
        with self.assertRaisesRegex(ValueError, "row 4 contains invalid value 2"):
            check.collect(table)
        (report,) = outcome_rule().evaluate([table]).reports
        self.assertEqual((report.status, report.outcome), ("error", None))
        self.assertEqual(report.diagnostic.code, "evaluation_error")
        self.assertIn("row 4 contains invalid value 2", report.diagnostic.message)
        self.assertEqual(report.findings, ())

    def test_out_of_scope_table_skips_without_the_column(self):
        rule = outcome_rule(
            scope=Scope(classes_include=["FINDINGS"], domains_exclude=["QS"])
        )
        table = table_with_attributes(
            pa.table({"OTHER": ["x"]}), domain="QS", dataset_class="FINDINGS"
        )
        (report,) = rule.evaluate([table]).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "skip"))
        self.assertEqual(report.diagnostic.code, "out_of_scope")

    def test_invalid_names_are_definition_errors(self):
        for name in ("$outcome", "DM.LOCAL_OUTCOME", ""):
            with self.subTest(name=name):
                rule = outcome_rule(
                    check=BooleanLogic.all([Operator.from_outcome(name)])
                )
                result = rule.evaluate([pa.table({"LOCAL_OUTCOME": ["pass"]})])
                self.assertEqual(result.status, "error")
                self.assertEqual(result.diagnostic.code, "invalid_definition")

    def test_match_study_and_metadata_contexts_are_unsupported(self):
        check = BooleanLogic.all([Operator.from_outcome("LOCAL_OUTCOME")])
        table = pa.table({"LOCAL_OUTCOME": ["pass"], "USUBJID": ["1"]})
        cases = [
            Rule.record_data(
                check=check,
                message="user outcome failed",
                sensitivity="study",
            ),
            Rule.record_data(
                check=check,
                message="user outcome failed",
                sensitivity="record",
                basic_match=BasicMatch("DM", keys=[("USUBJID", "USUBJID")]),
            ),
            Rule.dataset_metadata(check=check, message="user outcome failed"),
        ]
        for rule in cases:
            with self.subTest(rule=rule):
                result = rule.evaluate([table])
                self.assertEqual(result.status, "unsupported")
                self.assertEqual(result.diagnostic.code, "unsupported_definition")

    def test_cdisc_yaml_operator_is_explicitly_unsupported(self):
        yaml = yaml_rule(
            "  all:\n    - name: LOCAL_OUTCOME\n      operator: from_outcome\n"
        )
        result = evaluate_rule(yaml, [pa.table({"LOCAL_OUTCOME": ["pass"]})])
        self.assertEqual(result.status, "unsupported")
        self.assertEqual(result.diagnostic.code, "unsupported_definition")
        self.assertEqual(result.diagnostic.path, "Check.all[0].operator")
        self.assertEqual((result.diagnostic.line, result.diagnostic.column), (17, 17))


if __name__ == "__main__":
    unittest.main()

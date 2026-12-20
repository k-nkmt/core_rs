"""Evaluate a rule over an Arrow submission without selecting a target."""

import unittest

import pyarrow as pa

from core_rs import evaluate_rule

from case_runner import table_with_attributes
from cases.fixtures import SSSTRESC_DTHFL_RULE, MS_MB_PRESENCE_RULE
from cases.helpers import rule


AGE_CHECK = "  all:\n    - {name: AGE, operator: greater_than, value: 18}\n"
FINDINGS_RULE = rule(AGE_CHECK, classes="[FINDINGS]")


def findings_class(table):
    return table_with_attributes(table, dataset_class="FINDINGS")


class TestSubmission(unittest.TestCase):
    def test_single_table(self):
        result = evaluate_rule(rule(AGE_CHECK), [pa.table({"AGE": [18, 19]})])
        self.assertEqual(result.status, "accepted")
        self.assertEqual(result.sensitivity, "record")
        self.assertEqual(result.message, "matched")
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertIsNone(report.domain)
        self.assertEqual(report.finding_count, 1)
        self.assertEqual(report.findings[0].row_number, 2)

    def test_sequence_shape_matches_single(self):
        result = evaluate_rule(rule(AGE_CHECK), [pa.table({"AGE": [19]})])
        self.assertEqual(result.status, "accepted")
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(result.to_dict()["reports"][0]["findings"],
                         [{"row_number": 1, "values": {}}])

    def test_scope_attributes_come_from_arrow_metadata(self):
        table = table_with_attributes(
            pa.table({"AGE": [19]}), dataset_class="SPECIAL PURPOSE"
        )
        report = evaluate_rule(FINDINGS_RULE, [table]).reports[0]
        self.assertEqual(report.outcome, "skip")
        self.assertEqual(report.diagnostic.code, "out_of_scope")
        report = evaluate_rule(
            FINDINGS_RULE, [findings_class(pa.table({"AGE": [19]}))]
        ).reports[0]
        self.assertEqual(report.outcome, "fail")
        self.assertEqual(report.dataset_class, "FINDINGS")

    def test_scope_selects_multiple_tables_without_mixing_rows(self):
        result = evaluate_rule(
            FINDINGS_RULE,
            [
                findings_class(pa.table({"AGE": [17, 19]})),
                findings_class(pa.table({"AGE": [18]})),
                table_with_attributes(
                    pa.table({"OTHER": [1]}), dataset_class="SPECIAL PURPOSE"
                ),
                pa.table({"X": [1]}),
            ],
        )
        self.assertEqual(result.status, "accepted")
        reports = result.reports
        self.assertEqual(
            [(r.status, r.outcome) for r in reports],
            [
                ("succeeded", "fail"),
                ("succeeded", "pass"),
                ("succeeded", "skip"),
                ("succeeded", "skip"),
            ],
        )
        self.assertEqual(reports[0].findings[0].row_number, 2)
        self.assertEqual(reports[1].finding_count, 0)
        self.assertEqual(reports[2].finding_count, None)
        # No declared class: no named class ever matches — a definite
        # exclusion like the mismatch, never an incomplete.
        self.assertEqual(reports[3].diagnostic.code, "out_of_scope")
        self.assertEqual(reports[3].diagnostic.path, "Scope.Classes")

    def test_reference_table_can_be_outside_scope(self):
        result = evaluate_rule(
            SSSTRESC_DTHFL_RULE,
            [
                table_with_attributes(
                    pa.table({"USUBJID": ["A", "B", "C"], "DTHFL": [None, "N", "Y"]}),
                    domain="DM",
                    dataset_class="SPECIAL PURPOSE",
                ),
                table_with_attributes(
                    pa.table({
                        "USUBJID": ["A", "B", "C"],
                        "SSTESTCD": ["DEATH", "DEATH", "DEATH"],
                        "SSSTRESC": ["DEAD", "DEAD", "DEAD"],
                    }),
                    name="SS",
                    domain="SS",
                ),
            ],
        )
        dm, ss = result.reports
        self.assertEqual((dm.outcome, ss.outcome), ("fail", "skip"))
        self.assertEqual(len(dm.findings), 2)
        # The public payload keeps the target's one-based rows and the
        # joined output values only — no matched-row positions.
        self.assertEqual(
            [(f.row_number, f.values["SSTESTCD"]) for f in dm.findings],
            [(1, "DEATH"), (2, "DEATH")],
        )
        self.assertEqual(dm.findings[0].values["DTHFL"], None)

    def test_domain_presence_does_not_require_rows(self):
        ms = table_with_attributes(
            pa.table({"ID": pa.array([], type=pa.string())}),
            domain="MS",
            dataset_class="FINDINGS",
            file_name="ms.xpt",
        )
        result = evaluate_rule(MS_MB_PRESENCE_RULE, [ms])
        self.assertEqual(result.sensitivity, "dataset")
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(finding.failing_row_numbers, ())
        self.assertEqual(
            dict(finding.values),
            {
                "MS": {"value": "ms.xpt", "source_input_index": 0},
                "MB": {"value": None, "source_input_index": None},
            },
        )

    def test_domain_presence_unknown_domain_is_undecidable(self):
        ms = table_with_attributes(
            pa.table({"ID": pa.array([], type=pa.string())}),
            domain="MS",
            dataset_class="FINDINGS",
            file_name="ms.xpt",
        )
        ms_report, unknown = evaluate_rule(
            MS_MB_PRESENCE_RULE, [ms, pa.table({"X": [1]})]
        ).reports
        self.assertEqual(ms_report.status, "incomplete")
        self.assertEqual(ms_report.diagnostic.code, "unknown_domain")
        # The attribute-less entry itself is a definite class
        # exclusion as a target — but its inventory presence still
        # leaves the MS report's domain question undecidable.
        self.assertEqual(unknown.status, "succeeded")
        self.assertEqual(unknown.outcome, "skip")
        self.assertEqual(unknown.diagnostic.code, "out_of_scope")
        # The same call with MB's domain declared passes.
        mb_table = table_with_attributes(
            pa.table({"X": [1]}), domain="MB", file_name="mb.xpt"
        )
        ms_report, mb_report = evaluate_rule(
            MS_MB_PRESENCE_RULE, [ms, mb_table]
        ).reports
        self.assertEqual(ms_report.outcome, "pass")
        self.assertEqual(mb_report.outcome, "skip")

    def test_no_metadata_needed_when_the_rule_needs_none(self):
        # Scope Include ALL with no --NAME expansion: bare tables.
        result = evaluate_rule(rule(AGE_CHECK), [pa.table({"AGE": [19]})])
        self.assertEqual(result.reports[0].outcome, "fail")
        batch = evaluate_rule(
            rule(AGE_CHECK, classes="[FINDINGS]"),
            [findings_class(pa.table({"AGE": [19]})), pa.table({"AGE": [1]})],
        )
        # The attribute-less entry is a definite exclusion reporting
        # without reading anything.
        self.assertEqual(
            [(r.outcome, r.status) for r in batch.reports],
            [("fail", "succeeded"), ("skip", "succeeded")],
        )

    def test_definition_is_checked_even_for_empty_submission(self):
        result = evaluate_rule(FINDINGS_RULE, [])
        self.assertEqual(result.status, "accepted")
        self.assertEqual(result.reports, ())
        invalid = evaluate_rule("Check: [", [])
        self.assertEqual(invalid.status, "error")
        self.assertEqual(invalid.diagnostic.code, "invalid_definition")
        self.assertEqual(invalid.reports, ())

    def test_undecodable_unused_metadata_is_ignored(self):
        # An optional attribute that fails UTF-8 decoding is simply
        # absent, and unrelated binary keys never reach the engine.
        table = pa.table({"AGE": [19]}).replace_schema_metadata(
            {
                b"name": b"\xff",
                b"dataset_class": b"FINDINGS",
                b"unrelated": b"\xff\xfe",
            }
        )
        for form in ([table],):
            with self.subTest(form=type(form).__name__):
                (report,) = evaluate_rule(FINDINGS_RULE, form).reports
                self.assertEqual(
                    (report.status, report.outcome), ("succeeded", "fail")
                )
                self.assertIsNone(report.name)
                self.assertEqual(report.dataset_class, "FINDINGS")

    def test_undecodable_class_metadata_is_out_of_scope(self):
        # A class value that fails UTF-8 decoding is simply absent —
        # no named class matches it, so the table is out of scope.
        table = pa.table({"AGE": [19]}).replace_schema_metadata(
            {b"dataset_class": b"\xff"}
        )
        for form in ([table],):
            with self.subTest(form=type(form).__name__):
                (report,) = evaluate_rule(FINDINGS_RULE, form).reports
                self.assertEqual(report.status, "succeeded")
                self.assertEqual(report.outcome, "skip")
                self.assertEqual(report.diagnostic.code, "out_of_scope")
                self.assertEqual(report.diagnostic.path, "Scope.Classes")
                self.assertIsNone(report.dataset_class)

    def test_legacy_prefixed_metadata_is_not_read(self):
        # Only the bare keys are attributes; a `core_rs.*` key is
        # just another metadata entry.
        table = pa.table({"AGE": [19]}).replace_schema_metadata(
            {b"core_rs.dataset_class": b"FINDINGS"}
        )
        report = evaluate_rule(FINDINGS_RULE, [table]).reports[0]
        self.assertEqual(report.status, "succeeded")
        self.assertEqual(report.outcome, "skip")
        self.assertIsNone(report.dataset_class)

    def test_argument_types_are_validated(self):
        with self.assertRaisesRegex(TypeError, "wrap a single table"):
            evaluate_rule(FINDINGS_RULE, pa.table({}))
        with self.assertRaises(TypeError):
            evaluate_rule(FINDINGS_RULE, {"lb.xpt": pa.table({})})
        with self.assertRaises(TypeError):
            evaluate_rule(FINDINGS_RULE, "lb.xpt")
        with self.assertRaises(TypeError):
            evaluate_rule(FINDINGS_RULE, [pa.table({}), None])
        with self.assertRaises(TypeError):
            evaluate_rule(FINDINGS_RULE, [{"AGE": [1]}])

    def test_result_is_immutable_and_to_dict_is_independent(self):
        output_rule = rule(AGE_CHECK, classes="[FINDINGS]", outputs="[AGE]")
        result = evaluate_rule(
            output_rule, [findings_class(pa.table({"AGE": [19]}))]
        )
        report = result.reports[0]
        self.assertIsInstance(report.findings, tuple)
        self.assertIsInstance(result.reports, tuple)
        payload = result.to_dict()
        payload["reports"][0]["findings"][0]["values"]["AGE"] = -1
        self.assertEqual(report.findings[0].values["AGE"], 19)
        with self.assertRaises((TypeError, AttributeError)):
            report.findings[0].values["AGE"] = 0

    def test_iter_findings_reports_input_positions(self):
        result = evaluate_rule(
            FINDINGS_RULE,
            [
                findings_class(pa.table({"AGE": [18]})),
                findings_class(pa.table({"AGE": [19]})),
            ],
        )
        self.assertEqual(
            [(index, f.row_number) for index, f in result.iter_findings()],
            [(1, 1)],
        )


if __name__ == "__main__":
    unittest.main()

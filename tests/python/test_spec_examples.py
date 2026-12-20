"""Run the rule evaluation guide's specification examples through Python."""

import re
import unittest
from pathlib import Path

import pyarrow as pa

from case_runner import (
    expected_projection,
    observed,
    submission,
    table_with_attributes,
    tables_of,
)
from cases import CASES
from cases.fixtures import COMPARISON_RULE
from core_rs import Operator, evaluate_rule


def make_rule(
    check, *, classes="[ALL]", domains="{Include: [ALL]}", sensitivity="Record", outputs="[]"
):
    return f"""\
Core: {{Id: SPEC-EXAMPLE, Status: Draft, Version: "1"}}
Description: Run a small specification example.
Authorities:
  - Organization: Example
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: {sensitivity}
Scope:
  Classes: {{Include: {classes}}}
  Domains: {domains}
Outcome:
  Message: matched
  Output Variables: {outputs}
Check:
{check}"""


class SpecificationExamples(unittest.TestCase):
    def test_external_dictionary_examples_as_published(self):
        root = Path(__file__).resolve().parents[2] / "docs" / "_source" / "spec"
        checks = (root / "check_operator" / "external-dictionaries.md").read_text(encoding="utf-8")
        operations = (root / "operations.md").read_text(encoding="utf-8")
        operations = operations.split("## Dictionary version operations\n", 1)[1]
        operations = re.split(r"^## ", operations, maxsplit=1, flags=re.M)[0]
        for source, count in ((checks, 2), (operations, 1)):
            examples = re.findall(r"^```python\n(.*?)^```", source, re.M | re.S)
            self.assertEqual(len(examples), count)
            for example in examples:
                exec(compile(example, "external dictionary example", "exec"), {})

    def test_metadata_examples_as_published(self):
        root = Path(__file__).resolve().parents[2] / "docs" / "_source" / "spec"
        examples = (
            ("rule_type.md", "## Variable Metadata Check\n", 'assert (finding.variable_name'),
            ("rule_type.md", "## Value Check against Define XML Variable\n", 'assert (finding.row_number'),
            ("operations.md", "## define_variable_metadata\n", 'assert Operations.dataset_names'),
        )
        for file, section, check in examples:
            with self.subTest(section=section.strip()):
                source = (root / file).read_text(encoding="utf-8").split(section, 1)[1]
                source = re.split(r"^## ", source, maxsplit=1, flags=re.M)[0]
                (example,) = [
                    block for block in re.findall(r"^```python\n(.*?)^```", source, re.M | re.S)
                    if check in block
                ]
                exec(compile(example, file, "exec"), {})

    def test_library_and_ct_examples_as_published(self):
        root = Path(__file__).resolve().parents[2] / "docs"
        examples = (
            ("_source/spec/rule_type.md", "Runnable Library label comparison"),
            ("_source/spec/operations.md", "Runnable CT unit comparison"),
        )
        for file, title in examples:
            with self.subTest(section=title):
                source = (root / file).read_text(encoding="utf-8")
                source = source.split(f"#### {title}\n", 1)[1]
                section = re.split(r"^#{1,4} ", source, maxsplit=1, flags=re.M)[0]
                (example,) = re.findall(r"^```python\n(.*?)^```", section, re.M | re.S)
                exec(compile(example, f"{file}: {title}", "exec"), {})

    def test_composed_examples_as_published(self):
        root = Path(__file__).resolve().parents[2] / "docs"
        examples = (
            ("_source/spec/match_datasets.md", "## Runnable joined study day"),
            ("_source/spec/rule_type.md", "#### Runnable Study file-tag check"),
        )
        for file, title in examples:
            with self.subTest(section=title):
                source = (root / file).read_text(encoding="utf-8")
                source = source.split(f"{title}\n", 1)[1]
                section = re.split(r"^#{1,4} ", source, maxsplit=1, flags=re.M)[0]
                (example,) = re.findall(r"^```python\n(.*?)^```", section, re.M | re.S)
                exec(compile(example, f"{file}: {title}", "exec"), {})

    def test_valid_codelist_dates_catalog_lookup(self):
        from core_rs import Operations

        self.assertEqual(
            Operations.valid_codelist_dates(
                ["sdtmct-2025-03-28", "adamct-2024-09-27", "sdtmct-2024-09-27"],
                ct_package_types=["sdtm"],
            ),
            ["2024-09-27", "2025-03-28"],
        )

    def test_projected_length_aggregate_operations(self):
        from core_rs import Operations

        summary = pa.table({
            "variable_name": ["AETERM", "AETERM", "AEDECOD"],
            "variable_length": pa.array([12, 16, None], type=pa.int64()),
            "variable_max_value_length": pa.array([0, None, None], type=pa.int64()),
        })
        self.assertEqual(
            Operations.global_min_variable_length(summary),
            {"AEDECOD": None, "AETERM": 12},
        )
        self.assertEqual(
            Operations.global_max_variable_length(summary),
            {"AEDECOD": None, "AETERM": 16},
        )
        self.assertEqual(
            Operations.max_variable_value_length(summary),
            {"AEDECOD": None, "AETERM": 0},
        )

    def test_literal_and_column_reference_find_different_rows(self):
        for case_id in (
            "parameters.value_is_literal.value_is_literal_true",
            "parameters.value_is_literal.value_is_literal_omitted",
        ):
            case = CASES[case_id]
            with self.subTest(case=case_id):
                self.assertEqual(observed(case), expected_projection(case))

    def test_float64_ordering_outputs(self):
        # Adapted from published rule CORE-900001: BEDY > BESTDY on
        # Float64 columns fails only rows 1 and 2, and the findings
        # carry the original float values.
        rule = make_rule("""\
  all:
    - {name: BEDY, operator: non_empty}
    - {name: BESTDY, operator: non_empty}
    - {name: BEDY, operator: greater_than, value: BESTDY}
""", classes="[EVENTS]", domains="{Include: [BE]}", outputs="[BEDY, BESTDY]")
        table = pa.table({"BEDY": [10.0, 1.0, 3.0], "BESTDY": [10.0, 0.1, 2.9]})
        (report,) = evaluate_rule(
            rule,
            [table_with_attributes(
                table, domain="BE", dataset_class="EVENTS"
            )],
        ).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        findings = report.findings
        self.assertEqual([f.row_number for f in findings], [2, 3])
        self.assertEqual(dict(findings[0].values), {"BEDY": 1.0, "BESTDY": 0.1})
        self.assertEqual(dict(findings[1].values), {"BEDY": 3.0, "BESTDY": 2.9})
        self.assertIs(type(findings[0].values["BESTDY"]), float)
        self.assertIs(type(findings[1].values["BESTDY"]), float)

    def test_recognized_unimplemented_operator_reports_unsupported(self):
        rule = COMPARISON_RULE.replace("operator: equal_to", "operator: conformant_value_data_type")
        result = evaluate_rule(
            rule,
            [table_with_attributes(pa.table({"IDVAR": ["VISIT"]}), domain="DS")],
        )
        self.assertEqual(result.status, "unsupported")
        self.assertEqual(result.diagnostic.code, "unsupported_definition")
        self.assertEqual(result.diagnostic.path, "Check.all[0].operator")
        self.assertEqual(result.reports, ())

    def test_presence_and_nested_boolean_propagate_skip(self):
        rule = make_rule("""\
  all:
    - {name: IDVAR, operator: non_empty}
    - not: {name: RDOMAIN, operator: empty}
""")
        table = pa.table({"IDVAR": ["VISIT", "VISITNUM", None], "RDOMAIN": [None, "AE", "AE"]})
        for label, data, outcome, failed_rows in [
            ("both columns", table, "fail", [2]),
            ("missing RDOMAIN", table.select(["IDVAR"]), "skip", []),
        ]:
            with self.subTest(columns=label):
                (report,) = evaluate_rule(rule, [data]).reports
                self.assertEqual((report.status, report.outcome), ("succeeded", outcome))
                self.assertEqual(
                    [finding.row_number for finding in report.findings],
                    failed_rows,
                )
                if outcome == "skip":
                    self.assertEqual(report.diagnostic.code, "row_skipped")

    def test_any_reports_decided_violation_with_missing_column(self):
        rule = make_rule("""\
  all:
    - {name: TRT, operator: non_empty}
    - any:
        - {name: DOSE, operator: non_empty}
        - {name: DOSTOT, operator: non_empty}
""", outputs="[DOSE, DOSTOT]")
        table = pa.table({
            "TRT": ["A", "B"],
            "DOSE": pa.array([1, None], type=pa.int64()),
            "FLAG": pa.array([True, False], type=pa.bool_()),
        })
        for data, outcome, expected_rows in (
            (table, "fail", [1]),
            (table.slice(1), "skip", []),
        ):
            with self.subTest(outcome=outcome):
                (report,) = evaluate_rule(rule, [data]).reports
                self.assertEqual((report.status, report.outcome), ("succeeded", outcome))
                self.assertEqual([finding.row_number for finding in report.findings], expected_rows)
                if expected_rows:
                    self.assertEqual(dict(report.findings[0].values), {
                        "DOSE": 1, "DOSTOT": "Not in dataset",
                    })
        # An existing Boolean column is still not a displayable Record
        # output, unlike a column absent from the schema.
        invalid_rule = rule.replace("[DOSE, DOSTOT]", "[DOSE, FLAG]")
        (report,) = evaluate_rule(invalid_rule, [table]).reports
        self.assertEqual((report.status, report.diagnostic.code), ("incomplete", "invalid_output"))

    def test_missing_class_is_out_of_scope(self):
        rule = make_rule("""\
  all:
    - {name: FLAG, operator: equal_to, value: 1}
""", classes="[FINDINGS]", domains="{Include: [ALL], Exclude: [QS]}")
        table = pa.table({"FLAG": [1]})
        # No named class matches a missing class attribute: the
        # class-less table is a definite exclusion — and when the
        # domain excludes too, the domain diagnostic is the one
        # reported.
        for domain, dataset_class, status, outcome, path, count in [
            ("LB", "FINDINGS", "succeeded", "fail", None, 1),
            ("LB", None, "succeeded", "skip", "Scope.Classes", 0),
            ("QS", None, "succeeded", "skip", "Scope.Domains", 0),
        ]:
            with self.subTest(domain=domain, dataset_class=dataset_class):
                (report,) = evaluate_rule(
                    rule,
                    [table_with_attributes(
                        table, domain=domain, dataset_class=dataset_class
                    )],
                ).reports
                self.assertEqual((report.status, report.outcome), (status, outcome))
                self.assertEqual(len(report.findings), count)
                diagnostic = report.diagnostic
                self.assertEqual(diagnostic.path if diagnostic else None, path)

    def test_membership_composition_reports_only_joint_failures(self):
        rule = make_rule("""\
  all:
    - name: ARM
      operator: is_contained_by
      value: [Screen Failure, Not Assigned, SCREEN FAILURE, NOT ASSIGNED]
      value_is_literal: true
    - {name: ARM, operator: not_equal_to, value: ACTARM}
""", classes="[SPECIAL PURPOSE]", domains="{Include: [DM]}", outputs="[ARM, ACTARM]")
        schema = pa.schema([("ARM", pa.string()), ("ACTARM", pa.string())])
        batches = [
            pa.record_batch(
                [["Screen Failure", "Placebo"], ["Screen Failure", "Drug"]], schema=schema
            ),
            pa.record_batch([[], []], schema=schema),
            pa.record_batch(
                [["Not Assigned", "SCREEN FAILURE", None],
                 ["Drug A", "SCREEN FAILURE", "Drug"]],
                schema=schema,
            ),
        ]
        (report,) = evaluate_rule(
            rule,
            [table_with_attributes(
                pa.Table.from_batches(batches),
                domain="DM",
                dataset_class="SPECIAL PURPOSE",
            )],
        ).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(finding.row_number, 3)
        self.assertEqual(
            dict(finding.values), {"ARM": "Not Assigned", "ACTARM": "Drug A"}
        )

    def test_regex_operators_search_whole_cells(self):
        table = pa.table({"IDVAR": ["ABxx", "abxx", "xxAB", "A", "", None]})
        for leaf, failed_rows in [
            ("{name: IDVAR, operator: matches_regex, value: AB}", [1, 3]),
            ("{name: IDVAR, operator: not_matches_regex, value: AB}", [2, 4, 5]),
            (
                "{name: IDVAR, operator: prefix_matches_regex, prefix: 2, value: AB}",
                [1],
            ),
            (
                "{name: IDVAR, operator: not_suffix_matches_regex, suffix: 2, value: AB}",
                [1, 2],
            ),
            ("{name: IDVAR, operator: matches_regex_case_insensitive, value: AB}", [1, 2, 3]),
            (
                "{name: IDVAR, operator: not_prefix_matches_regex_case_insensitive, "
                "prefix: 2, value: AB}",
                [3],
            ),
        ]:
            with self.subTest(operator=leaf):
                rule = make_rule(f"  all:\n    - {leaf}\n")
                (report,) = evaluate_rule(rule, [table]).reports
                self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
                self.assertEqual(
                    [finding.row_number for finding in report.findings],
                    failed_rows,
                )

        plan = Operator.matches_regex("IDVAR", "AB$")
        self.assertEqual(
            plan.collect(table).to_pylist(),
            ["pass", "pass", "fail", "pass", "pass", "pass"],
        )

    def test_regex_end_anchor_accepts_final_newline(self):
        rule = make_rule("""\
  all:
    - {name: IDVAR, operator: not_matches_regex, value: '^[A-Z]{4}$'}
""")
        table = pa.table({"IDVAR": ["ABCD\n", "ABCD\nX"]})
        (report,) = evaluate_rule(rule, [table]).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(
            [finding.row_number for finding in report.findings],
            [2],
        )

        rule = make_rule("""\
  all:
    - {name: IDVAR, operator: matches_regex, value: '['}
""")
        result = evaluate_rule(rule, [table])
        self.assertEqual(result.status, "error")
        self.assertEqual(result.diagnostic.code, "invalid_definition")
        self.assertEqual(result.diagnostic.path, "Check.all[0].value")
        self.assertEqual(result.reports, ())

    def test_grouped_count_binds_to_the_target_report(self):
        case = CASES["operations.grouped_record_count.cross_table"]
        result = evaluate_rule(
            case.rule, submission(tables_of(case), *case.inventory)
        )
        self.assertEqual(len(result.reports), 2)
        ds_report, dm_report = result.reports
        self.assertEqual((ds_report.domain, dm_report.domain), ("DS", "DM"))
        self.assertEqual((ds_report.status, ds_report.outcome), ("succeeded", "skip"))
        self.assertEqual(
            (dm_report.status, dm_report.outcome), ("succeeded", "fail")
        )
        (finding,) = dm_report.findings
        self.assertEqual(finding.row_number, 2)
        self.assertIs(type(finding.values["$ds_count"]), int)
        self.assertEqual(finding.values["$ds_count"], 0)

    def test_dataset_finding_separates_failed_rows_and_contributors(self):
        rule = make_rule("""\
  all:
    - {name: FLAG, operator: equal_to, value: 1}
""", sensitivity="Dataset", outputs="[TEXT]")
        first = pa.record_batch({"FLAG": [0, 1], "TEXT": ["A,B", r"C\D"]})
        second = pa.record_batch({"FLAG": [0, 1, 0], "TEXT": ["A,B", "Z", "Z"]})
        result = evaluate_rule(rule, [pa.Table.from_batches([first, second])])

        self.assertEqual(result.sensitivity, "dataset")
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(tuple(finding.failing_row_numbers), (2, 4))
        output = finding.values["TEXT"]
        self.assertEqual(output["value"], r"A\,B, C\\D, Z")
        self.assertEqual(
            [(item["value"], list(item["row_numbers"]))
             for item in output["contributions"]],
            [("A,B", [1, 3]), (r"C\D", [2]), ("Z", [4, 5])],
        )

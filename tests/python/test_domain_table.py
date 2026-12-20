import unittest

import pyarrow as pa

from case_runner import table_with_attributes
from core_rs import BooleanLogic, DomainTable, Operations, Operator, Rule, domain_table, evaluate_rule


def fragment(name, **columns):
    return table_with_attributes(
        pa.table(columns), name=name, domain="LB", dataset_class="FINDINGS",
        file_name=f"{name.lower()}.xpt", dataset_kind="split", parent_domain="LB",
    )


def rule(sensitivity="Record", *, domains="Include: [LB]", check=None, extra="", outputs="[USUBJID, LBSEQ]"):
    if check is None:
        check = "    - {name: LBSEQ, operator: is_not_unique_set, value: [USUBJID]}"
    return f"""
Core: {{Id: CORE-900001, Version: '1', Status: Draft}}
Description: Split-domain evaluation
Executability: Fully Executable
Authorities: [{{Organization: CDISC}}]
Rule Type: Record Data
Sensitivity: {sensitivity}
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{{domains}}}
Check:
  all:
{check}
Outcome:
  Message: Validation failed.
  Output Variables: {outputs}
{extra}
"""


def as_domain_table(table):
    batches = ((table.num_rows, 0, 0),) if table.num_rows else ()
    return DomainTable(table, batches)


def lb_table():
    return table_with_attributes(
        pa.table(
            {
                "USUBJID": ["U1", "U1"],
                "LBSEQ": pa.array([1, None], type=pa.int64()),
                "LBMETHOD": ["M", "M"],
            }
        ),
        name="LB",
        domain="LB",
        dataset_class="FINDINGS",
        file_name="lb.xpt",
    )


def lb_domain_table():
    return domain_table(
        pa.table(
            {
                "USUBJID": ["U1", "U1"],
                "LBSEQ": pa.array([1, None], type=pa.int64()),
                "LBMETHOD": ["M", "M"],
            }
        ),
        domain="LB",
        dataset_class="FINDINGS",
    )


class DomainTables(unittest.TestCase):
    def test_standalone_shares_existing_buffers_and_tracks_chunks(self):
        original = pa.table({"LBSEQ": pa.chunked_array([[1, 2], [3]])})
        single = domain_table(original, domain="LB", dataset_class="FINDINGS")
        self.assertEqual(single.table.schema.metadata[b"domain"], b"LB")
        self.assertEqual(single.table.schema.metadata[b"dataset_class"], b"FINDINGS")
        self.assertEqual(single.source_row(3), (0, 3))
        result = domain_table([original, fragment("LB2", LBMETHOD=["M"], LBSEQ=[4])])
        self.assertEqual(result.table.to_pydict(), {"LBSEQ": [1, 2, 3, 4], "LBMETHOD": [None, None, None, "M"]})
        self.assertEqual(result.table["LBSEQ"].chunk(0).buffers()[1].address,
                         original["LBSEQ"].chunk(0).buffers()[1].address)
        self.assertEqual([result.source_row(n) for n in range(1, 5)], [(0, 1), (0, 2), (0, 3), (1, 1)])
        with self.assertRaises(IndexError):
            result.source_row(5)

    def test_standalone_checks_declarations_and_arrow_types(self):
        first = fragment("LB1", LBSEQ=[1])
        with self.assertRaisesRegex(ValueError, "disagree on domain"):
            domain_table(first, domain="AE")
        with self.assertRaisesRegex(ValueError, "disagree on dataset_class"):
            domain_table(first, dataset_class="EVENTS")
        with self.assertRaisesRegex(ValueError, "incompatible source types"):
            domain_table([first, fragment("LB2", LBSEQ=["1"])])
        with self.assertRaisesRegex(ValueError, "at least one source"):
            domain_table([])
        empty = pa.table({"LBSEQ": pa.array([], type=pa.int64())})
        table = domain_table([fragment("LB0", LBSEQ=[None]), empty, first])
        self.assertEqual(table.table["LBSEQ"].to_pylist(), [None, 1])
        self.assertEqual(table.source_row(2), (2, 1))

    def setUp(self):
        self.tables = [
            fragment("LB1", USUBJID=["U0", "U1"], LBSEQ=[1, 2]),
            fragment("LB2", USUBJID=["U1", "U2"], LBSEQ=[2, 2], LBMETHOD=["M", "M"]),
        ]

    def test_record_reports_file_local_rows_for_cross_file_duplicates(self):
        first, second = evaluate_rule(rule(), self.tables).reports
        self.assertEqual((first.file_name, second.file_name), ("lb1.xpt", "lb2.xpt"))
        self.assertEqual([finding.row_number for finding in first.findings], [2])
        self.assertEqual([finding.row_number for finding in second.findings], [1])
        standalone = evaluate_rule(rule(), [self.tables[0]]).reports[0]
        self.assertEqual(standalone.outcome, "pass")
        physical = evaluate_rule(rule(domains="Include: [SPLIT DATASETS]"), self.tables)
        self.assertEqual([report.outcome for report in physical.reports], ["pass", "pass"])

    def test_unused_file_metadata_does_not_change_the_domain_check(self):
        for attribute in ("dataset_name", "dataset_size"):
            with self.subTest(attribute=attribute):
                extra = f"Operations: [{{id: $file, operator: extract_metadata, name: {attribute}}}]"
                reports = evaluate_rule(rule(extra=extra), self.tables).reports
                self.assertEqual([report.finding_count for report in reports], [1, 1])

        extra = "Operations: [{id: $file, operator: extract_metadata, name: dataset_name}]"
        reports = evaluate_rule(rule(extra=extra, outputs="[LBSEQ, $file]"), self.tables).reports
        self.assertEqual([report.outcome for report in reports], ["pass", "pass"])

    def test_other_named_entry_does_not_undo_a_declared_split(self):
        other = table_with_attributes(
            pa.table({"USUBJID": ["U9"], "LBSEQ": [1]}),
            name="LBARCH", domain="LB", dataset_kind="regular", file_name="lbarch.xpt",
        )
        reports = evaluate_rule(rule(), [*self.tables, other]).reports
        self.assertEqual([report.finding_count for report in reports], [1, 1, 0])

    def test_record_projection_distinguishes_absent_column_from_null(self):
        second = fragment("LB2", USUBJID=["U1"], LBSEQ=[2],
                          LBMETHOD=pa.array([None], type=pa.string()))
        first, second = evaluate_rule(rule(outputs="[LBMETHOD]"), [self.tables[0], second]).reports
        self.assertEqual(first.findings[0].values["LBMETHOD"], "Not in dataset")
        self.assertIsNone(second.findings[0].values["LBMETHOD"])

    def test_group_counts_once_and_keeps_contributor_origins(self):
        report, = evaluate_rule(rule("Group", extra="Grouping_Variables: [USUBJID]"), self.tables).reports
        self.assertEqual((report.domain, report.file_name, report.source_input_indices), ("LB", None, (0, 1)))
        self.assertEqual(report.finding_count, 1)
        finding, = report.findings
        self.assertEqual(dict(finding.key), {"USUBJID": "U1"})
        self.assertEqual([(row.source_input_index, row.row_number) for row in finding.contributors], [(0, 2), (1, 1)])

    def test_dataset_reports_row_origins_only_when_relevant(self):
        report, = evaluate_rule(rule("Dataset"), self.tables).reports
        self.assertEqual((report.domain, report.source_input_indices, report.finding_count), ("LB", (0, 1), 1))
        finding, = report.findings
        self.assertEqual(finding.failing_sources, ((0, 2), (1, 1)))
        method_exists = rule("Dataset", check="    - {name: LBMETHOD, operator: exists}", outputs="[]")
        report, = evaluate_rule(method_exists, self.tables).reports
        finding, = report.findings
        self.assertEqual((finding.failing_row_numbers, finding.failing_sources), ((), ()))

    def test_physical_source_index_survives_a_preceding_logical_report(self):
        dm = table_with_attributes(pa.table({"LBSEQ": [1]}), name="DM", domain="DM")
        yaml = rule("Dataset", domains="Include: [ALL]",
                    check="    - {name: LBSEQ, operator: non_empty}", outputs="[LBSEQ]")
        result = evaluate_rule(yaml, [*self.tables, dm])
        self.assertEqual([source for source, _ in result.iter_findings()], [(0, 1), 2])
        self.assertEqual(result.reports[1].source_input_index, 2)
        self.assertEqual(result.to_dict()["reports"][1]["source_input_index"], 2)

    def test_conflicting_class_fails_before_scope_and_schema_checks(self):
        second = self.tables[1].replace_schema_metadata({
            **self.tables[1].schema.metadata, b"dataset_class": b"EVENTS",
        })
        check = "    - {name: $exists, operator: equal_to, value: true}"
        extra = "Operations: [{id: $exists, operator: variable_exists, name: LBMETHOD}]"
        for yaml in (rule("Dataset"), rule("Dataset", check=check, extra=extra, outputs="[]")):
            yaml = yaml.replace("Classes: {Include: [ALL]}", "Classes: {Include: [FINDINGS]}")
            for inputs in ([self.tables[0], second], [second, self.tables[0]]):
                report, = evaluate_rule(yaml, inputs).reports
                self.assertEqual((report.status, report.diagnostic.code), ("error", "metadata_mismatch"))

    def test_complete_table_is_used_without_double_counting_its_fragments(self):
        complete = table_with_attributes(
            pa.table({"USUBJID": ["U1"], "LBSEQ": [2]}),
            name="LB", domain="LB", dataset_class="FINDINGS", file_name="lb.xpt",
        )
        report, = evaluate_rule(rule("Dataset"), [*self.tables, complete]).reports
        self.assertEqual((report.outcome, report.source_input_indices), ("pass", (2,)))

    def test_referenced_domain_schemas_include_the_later_fragment(self):
        self.assertEqual(Operations.referenced_domain_variable_names(self.tables, domain="lb"),
                         ["USUBJID", "LBSEQ", "LBMETHOD"])
        dm = table_with_attributes(pa.table({"USUBJID": ["U1"]}), domain="DM")
        check = "    - {name: $exists, operator: equal_to, value: true}"
        extra = "Operations: [{id: $exists, operator: variable_exists, name: LBMETHOD, domain: LB}]"
        report, *_ = evaluate_rule(rule("Dataset", domains="Include: [DM]", check=check, extra=extra, outputs="[]"),
                                   [dm, *self.tables]).reports
        self.assertEqual(report.outcome, "fail")

    def test_match_resolves_a_split_domain_and_keeps_unmatched_file_skip(self):
        left = [
            fragment("LB1", USUBJID=["U0"], LBREST=["A"]),
            fragment("LB2", USUBJID=["U1"], LBREST=["B"]),
        ]
        right = [
            table_with_attributes(
                pa.table({"USUBJID": [subject], "ARM": [arm]}),
                name=f"DM{i}", domain="DM", dataset_kind="split",
            )
            for i, (subject, arm) in enumerate([("U9", "X"), ("U1", "C")], 1)
        ]
        check = "    - {name: LBREST, operator: not_equal_to, value: DM.ARM}"
        extra = "Match Datasets: [{Name: DM, Keys: [USUBJID]}]"
        first, second, *reference_reports = evaluate_rule(
            rule(check=check, extra=extra, outputs="[DM.ARM]"), [*left, *right],
        ).reports
        self.assertEqual((first.outcome, first.diagnostic.code), ("skip", "no_matched_rows"))
        self.assertEqual((second.outcome, second.findings[0].row_number), ("fail", 1))
        self.assertEqual(second.findings[0].values["DM.ARM"], "C")
        self.assertEqual([report.diagnostic.code for report in reference_reports], ["out_of_scope", "out_of_scope"])

        first, second, reference = evaluate_rule(
            rule(check=check, extra=extra, outputs="[DM.ARM]"), [*left, right[1]],
        ).reports
        self.assertEqual((first.outcome, second.outcome, reference.diagnostic.code),
                         ("skip", "fail", "out_of_scope"))

        physical = rule(
            check=check.replace("DM.ARM", "DM2.ARM"),
            extra=extra.replace("Name: DM", "Name: DM2"), outputs="[DM2.ARM]",
        )
        first, second, *_ = evaluate_rule(physical, [*left, *right]).reports
        self.assertEqual((first.outcome, second.outcome), ("skip", "fail"))
        self.assertEqual(second.findings[0].values["DM2.ARM"], "C")


class DomainTableInteroperability(unittest.TestCase):
    def test_arrow_stream_conversion_preserves_values_and_schema_metadata(self):
        lb = lb_domain_table()
        converted = pa.table(lb)
        self.assertIsInstance(converted, pa.Table)
        self.assertEqual(converted.to_pydict(), lb.table.to_pydict())
        self.assertEqual(converted.schema.metadata, lb.table.schema.metadata)
        self.assertEqual(converted.schema.metadata[b"domain"], b"LB")
        self.assertEqual(converted.schema.metadata[b"dataset_class"], b"FINDINGS")
        self.assertFalse(hasattr(lb, "to_arrow"))
        self.assertIsInstance(lb.table, pa.Table)
        self.assertEqual(lb.source_row(2), (0, 2))

    def test_domain_table_accepts_domain_table_inputs(self):
        lb = lb_domain_table()
        single = domain_table(lb)
        self.assertEqual(single.table.to_pydict(), lb.table.to_pydict())
        other = as_domain_table(fragment("LB2", USUBJID=["U2"], LBSEQ=[2]))
        merged = domain_table([lb, other])
        self.assertEqual(merged.table.num_rows, 3)
        self.assertEqual(merged.table.schema.metadata[b"domain"], b"LB")
        with self.assertRaisesRegex(ValueError, "disagree on domain"):
            domain_table(lb, domain="AE")
        with self.assertRaisesRegex(ValueError, "disagree on dataset_class"):
            domain_table(lb, dataset_class="EVENTS")

    def test_rule_evaluation_accepts_domain_table_entries(self):
        lb = lb_domain_table()
        yaml = rule()
        self.assertEqual(
            evaluate_rule(yaml, [lb]).to_dict(),
            evaluate_rule(yaml, [lb.table]).to_dict(),
        )
        built = Rule.record_data(
            check=BooleanLogic.all([Operator.empty("--SEQ")]),
            message="missing sequence",
            sensitivity="record",
        )
        self.assertEqual(
            built.evaluate([lb]).to_dict(),
            built.evaluate([lb.table]).to_dict(),
        )
        report = built.evaluate([lb]).reports[0]
        self.assertEqual([finding.row_number for finding in report.findings], [2])

    def test_bare_domain_table_is_rejected_like_a_bare_arrow_table(self):
        lb = lb_domain_table()
        built = Rule.record_data(
            check=BooleanLogic.all([Operator.empty("LBSEQ")]),
            message="missing sequence",
            sensitivity="record",
        )
        for evaluate in (
            lambda table: evaluate_rule(rule(), table),
            lambda table: built.evaluate(table),
        ):
            with self.subTest(evaluate=evaluate):
                with self.assertRaisesRegex(TypeError, r"wrap a single table as \[table\]"):
                    evaluate(lb)

    def test_plan_collect_accepts_domain_table_and_expands_domain_names(self):
        lb = lb_domain_table()
        result = Operator.empty("--SEQ").collect(lb)
        self.assertIsInstance(result, pa.ChunkedArray)
        self.assertEqual(result.to_pylist(), ["pass", "fail"])
        direct = Operator.empty("--SEQ").collect(lb.table)
        self.assertEqual(result.to_pylist(), direct.to_pylist())

    def test_rust_imported_operations_accept_domain_table(self):
        lb = lb_domain_table()
        self.assertEqual(Operations.record_count(lb), 2)
        self.assertEqual(Operations.distinct(lb, name="LBSEQ"), [1])
        self.assertEqual(Operations.max(lb, name="LBSEQ"), 1)

    def test_python_unwrapped_operations_accept_domain_table(self):
        lb = lb_domain_table()
        self.assertIs(Operations.variable_exists(lb, name="--SEQ"), True)
        self.assertIs(Operations.variable_is_null(lb, name="--SEQ"), False)
        self.assertEqual(
            Operations.get_column_order_from_dataset(lb),
            ["USUBJID", "LBSEQ", "LBMETHOD"],
        )
        self.assertEqual(Operations.study_domains([lb]), ["LB"])
        named_lb = as_domain_table(lb_table())
        self.assertEqual(Operations.dataset_names([named_lb]), ["LB"])
        self.assertEqual(Operations.variable_count([lb], name="LBSEQ"), 1)
        self.assertEqual(
            Operations.referenced_domain_variable_names([lb], domain="LB"),
            ["USUBJID", "LBSEQ", "LBMETHOD"],
        )
        self.assertEqual(Operations.extract_metadata(named_lb, name="dataset_name"), "LB")

    def test_variable_length_operations_accept_domain_table(self):
        summary = as_domain_table(
            pa.table(
                {
                    "variable_name": ["A", "A", "B"],
                    "variable_length": pa.array([2, 5, None], type=pa.int64()),
                    "variable_max_value_length": pa.array([1, 4, None], type=pa.int64()),
                }
            )
        )
        self.assertEqual(Operations.global_max_variable_length(summary), {"A": 5, "B": None})
        self.assertEqual(Operations.global_min_variable_length(summary), {"A": 2, "B": None})
        self.assertEqual(Operations.max_variable_value_length(summary), {"A": 4, "B": None})

    def test_operations_reject_non_table_objects(self):
        with self.assertRaisesRegex(TypeError, "pyarrow.Table or DomainTable"):
            Operations.record_count(42)
        with self.assertRaisesRegex(TypeError, "tables entries must be a pyarrow.Table or DomainTable"):
            Operations.dataset_names([42])
        with self.assertRaisesRegex(TypeError, "pyarrow.Table or DomainTable"):
            Operations.variable_exists(42, name="LBSEQ")



if __name__ == "__main__":
    unittest.main()

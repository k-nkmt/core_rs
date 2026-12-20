import csv
import json
import sys
import tempfile
import unittest
from decimal import Decimal
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))

from check_published_fixtures import report
from published_comparison import assess, upstream_comparison


HEADERS = dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value")))


def validation(level="Record", row=Decimal(8), value="001"):
    return {1: HEADERS, 2: dict(zip("ABCDEF", (1, "ae.xpt", level, row, "AETERM", value)))}


def record(findings=(), *, outcome="fail", sensitivity="record"):
    return {
        "case_id": "CORE-000001/negative/01", "rule_id": "CORE-000001",
        "execution": "succeeded", "result": {"sensitivity": sensitivity, "reports": [{
            "file_name": "ae.xpt", "status": "succeeded", "outcome": outcome,
            "findings": list(findings),
        }]},
    }


class PublishedComparisonTests(unittest.TestCase):
    def test_distinct_annotation_checks_every_source_value_and_the_annotated_row(self):
        notes = {
            1: HEADERS,
            2: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 5, "STUDYID", "X"))),
            3: dict(zip("ABCDEF", (1, "dm.xpt", "Record", 5, "$study", "A"))),
        }
        sheets = {"dm.xpt": {1: {"A": "STUDYID"}, 3: {"A": "Char"},
                            5: {"A": "A"}, 6: {"A": "B"}, 7: {"A": "A"}}}
        rows = {"ae.xpt": [5], "dm.xpt": [5, 6, 7]}
        output = {"STUDYID": "X", "$study": ["A", "B"]}
        observed = record([{"row_number": 1, "values": output}])
        observed["datasets"] = [{"file": "dm.xpt", "domain": "DM"}]
        op = {"id": "$study", "operator": "distinct", "domain": "DM", "name": "STUDYID"}

        def status():
            return assess(observed, "negative", notes, rows, worksheet_rows=sheets,
                          authored_operations=[op])["status"]

        self.assertEqual(status(), "confirmed")
        for values in (["B", "A"], ["A"], ["A", "B", "A"]):
            output["$study"] = values
            self.assertEqual(status(), "different")
        output["$study"] = ["A", "B"]
        notes[3]["D"] = 6
        self.assertEqual(status(), "different")

    def test_grouped_date_annotation_checks_source_row_and_group_extremum(self):
        notes = {
            1: HEADERS,
            2: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 5, "AEENDTC", "2024-01-01"))),
            3: dict(zip("ABCDEF", (1, "ds.xpt", "Record", 6, "$max", "2024-01-03"))),
        }
        sheets = {
            "ae.xpt": {1: {"A": "USUBJID"}, 3: {"A": "Char"}, 5: {"A": "S1"}},
            "ds.xpt": {1: {"A": "USUBJID", "B": "DSSTDTC"}, 3: {"A": "Char", "B": "Char"},
                       5: {"A": "S2", "B": "2024-01-03"},
                       6: {"A": "S1", "B": "2024-01-03T12:00"},
                       7: {"A": "S1", "B": "2024-01-02"}},
        }
        rows = {"ae.xpt": [5], "ds.xpt": [5, 6, 7]}
        observed = record([{"row_number": 1, "values": {"AEENDTC": "2024-01-01", "$max": "2024-01-03"}}])
        observed["datasets"] = [{"file": "ae.xpt", "domain": "AE"}, {"file": "ds.xpt", "domain": "DS"}]
        op = {"id": "$max", "operator": "max_date", "domain": "DS", "name": "DSSTDTC", "group": ["USUBJID"]}

        def status(operation=op):
            return assess(observed, "negative", notes, rows, worksheet_rows=sheets,
                          authored_operations=[operation])["status"]

        self.assertEqual(status(), "confirmed")
        self.assertEqual(status({**op, "filter": {"X": "Y"}}), "different")
        notes[3]["D"] = 5
        self.assertEqual(status(), "different")
        notes[3]["D"] = 6
        sheets["ds.xpt"][7]["B"] = "2024-01-04"
        self.assertEqual(status(), "different")

    def test_dataset_column_highlight_checks_entire_scalar_projection(self):
        notes = {
            1: HEADERS,
            2: dict(zip("ABCDEF", (1, "ae.xpt", "Dataset", "N/A", "AESTDY", "[ABSENT]"))),
            3: dict(zip("ABCDEF", (1, "ae.xpt", "Dataset", "N/A", "AESTDTC", "B, C"))),
        }
        sheets = {"ae.xpt": {1: {"A": "AESTDTC"}, 3: {"A": "Char"},
                            5: {"A": r"A\A"}, 6: {"A": "B, C"}, 8: {"A": r"A\A"}}}
        positions, columns = {"ae.xpt": [5, 6, 8]}, {"ae.xpt": {"AESTDTC"}}
        output = {"value": r"A\\A, B\, C", "contributions": [
            {"value": r"A\A", "row_numbers": [1, 3]},
            {"value": "B, C", "row_numbers": [2]},
        ]}

        def status(failing_rows=(), actual_output=output, absent="Not in dataset"):
            observed = record([{"failing_row_numbers": list(failing_rows), "values": {
                "AESTDY": {"value": absent}, "AESTDTC": actual_output,
            }}], sensitivity="dataset")
            return assess(observed, "negative", notes, positions,
                          worksheet_rows=sheets, worksheet_columns=columns)["status"]

        self.assertEqual(status(), "confirmed")
        self.assertEqual(status([1, 2, 3]), "different")
        self.assertEqual(status(absent=None), "different")
        self.assertEqual(status(actual_output={**output, "value": "B, C"}), "different")
        self.assertEqual(status(actual_output={**output, "contributions": [
            {"value": r"A\A", "row_numbers": [1]},
            {"value": "B, C", "row_numbers": [2, 3]},
        ]}), "different")
        notes[3]["F"] = "unrelated"
        self.assertEqual(status(), "different")

    def test_cell_annotation_pairs_variable_header_with_physical_record(self):
        sheets = {"ae.xpt": {1: {"A": "AETERM"}, 3: {"A": "Char"}, 8: {"A": " X"}}}
        observed = record([{"row_number": 2, "variable_name": "AETERM",
                            "values": {"variable_value": " X"}}])
        rows = {"ae.xpt": [5, 8]}
        for variable_row in (1, 8):
            annotation = {
                1: HEADERS,
                2: dict(zip("ABCDEF", (1, "ae.xpt", "Variable", variable_row, "variable_name", "AETERM"))),
                3: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 8, "variable_value", " X"))),
            }
            result = assess(observed, "negative", annotation, rows, worksheet_rows=sheets)
            self.assertEqual(result["status"], "confirmed")
            for wrong in (dict(observed["result"]["reports"][0]["findings"][0], row_number=1),
                          dict(observed["result"]["reports"][0]["findings"][0], variable_name="AEDECOD")):
                self.assertEqual(assess(record([wrong]), "negative", annotation, rows,
                                        worksheet_rows=sheets)["status"], "different")
            self.assertEqual(assess(observed, "negative", annotation, rows)["status"], "needs_review")
            wrong_source = {"ae.xpt": {**sheets["ae.xpt"], 8: {"A": "Y"}}}
            self.assertEqual(assess(observed, "negative", annotation, rows,
                                    worksheet_rows=wrong_source)["status"], "needs_review")
            annotation[2]["D"] = 2
            self.assertEqual(assess(observed, "negative", annotation, rows,
                                    worksheet_rows=sheets)["status"], "needs_review")

    def test_worksheet_evidence_not_requested_as_output_is_partial(self):
        finding = {"row_number": 1, "values": {}}
        sheets = {"ae.xpt": {1: {"A": "AETERM"}, 3: {"A": "Char"}, 8: {"A": "001"}}}
        observed = record([finding])
        result = assess(observed, "negative", validation(), {"ae.xpt": [8]},
                        worksheet_rows=sheets, authored_outputs=())
        self.assertEqual(result["status"], "partial")
        self.assertIn("worksheet_evidence_not_projected", result["checked"])
        for outputs, raw in ((None, "001"), (("--TERM",), "001"), ((), "002"), ((), None)):
            sheets["ae.xpt"][8]["A"] = raw
            self.assertEqual(assess(
                observed, "negative", validation(), {"ae.xpt": [8]},
                worksheet_rows=sheets, authored_outputs=outputs,
            )["status"], "different")

    def test_json_string_list_annotation_preserves_values_order_and_duplicates(self):
        sheet = {1: HEADERS, 2: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 8, "$items", '["A", "A", "B"]')))}
        finding = {"row_number": 1, "values": {"$items": ["A", "A", "B"]}}
        self.assertEqual(assess(record([finding]), "negative", sheet, {"ae.xpt": [8]})["status"], "confirmed")
        for value in ('["A", "B"]', '["B", "A", "A"]', 'null', '["A", "..."]', 'A; A; B'):
            sheet[2]["F"] = value
            self.assertEqual(assess(
                record([finding]), "negative", sheet, {"ae.xpt": [8]},
            )["status"], "different")

    def test_sheet_positions_and_duplicate_findings(self):
        finding = {"row_number": 2, "values": {"AETERM": "001"}}
        inputs = {"ae.xpt": [5, 8]}
        self.assertEqual(assess(record([finding]), "negative", validation(), inputs)["status"], "confirmed")
        duplicates = assess(record([finding, finding]), "negative", validation(), inputs)
        self.assertEqual(duplicates["status"], "different")
        self.assertEqual(len(duplicates["differences"][0]["actual"]), 1)
        wrong_type = assess(record([finding]), "negative", validation(value=Decimal(1)), inputs)
        self.assertEqual(wrong_type["status"], "different")

    def test_dataset_group_and_study_are_not_record_positions(self):
        for level, item in (
            ("Dataset", {"values": {"AETERM": {"value": "001"}}, "failing_row_numbers": []}),
            ("Group", {"key": {"AETERM": "001"}, "contributors": []}),
        ):
            with self.subTest(level=level):
                observed = assess(record([item]), "negative", validation(level, "N/A"), {"ae.xpt": []})
                self.assertEqual(observed["status"], "confirmed")
                wrong_granularity = assess(record([item]), "negative", validation(), {"ae.xpt": [8]})
                self.assertEqual(wrong_granularity["status"], "different")
        study = record()
        study["result"] = {
            "reports": [], "study": {"outcome": "fail", "finding": {"values": {"AETERM": "001"}}},
        }
        self.assertEqual(assess(study, "negative", validation("Study", "N/A"), {})["status"], "confirmed")

    def test_absent_annotation_requires_missing_source_column_and_report_marker(self):
        expectation = validation(value="[ABSENT]")
        input_rows = {"ae.xpt": [8]}
        finding = {"row_number": 1, "values": {"AETERM": "Not in dataset"}}
        self.assertEqual(assess(
            record([finding]), "negative", expectation, input_rows,
            worksheet_columns={"ae.xpt": {"USUBJID"}},
        )["status"], "confirmed")
        self.assertEqual(assess(
            record([finding]), "negative", expectation, input_rows,
            worksheet_columns={"ae.xpt": {"AETERM"}},
        )["status"], "different")
        self.assertEqual(assess(
            record([{"row_number": 1, "values": {"AETERM": None}}]),
            "negative", expectation, input_rows,
            worksheet_columns={"ae.xpt": {"USUBJID"}},
        )["status"], "different")

    def test_excel_numeric_spelling_requires_the_declared_source_cell(self):
        for declared, source, annotation, output in (
            ("Char", Decimal("18"), Decimal("18"), "18"),
            ("Char", "18", Decimal("18"), "18"),
            ("Num", Decimal("18"), "18", 18),
            ("Num", "18.0", "18.0", 18),
        ):
            with self.subTest(declared=declared, source=source, annotation=annotation):
                actual = record([{"row_number": 2, "values": {"AETERM": output}}])
                sheets = {"ae.xpt": {
                    1: {"A": "AETERM"}, 3: {"A": declared},
                    5: {"A": "99"}, 8: {"A": source},
                }}
                result = assess(actual, "negative", validation(value=annotation),
                                {"ae.xpt": [5, 8]}, worksheet_rows=sheets)
                self.assertEqual(result["status"], "confirmed")
                self.assertIn("source_cell_number_representation", result["checked"])
                sheets["ae.xpt"][8]["A"] = "99"
                self.assertEqual(assess(
                    actual, "negative", validation(value=annotation), {"ae.xpt": [5, 8]},
                    worksheet_rows=sheets,
                )["status"], "different")

        for declared, source, annotation, output in (
            ("Char", "018", Decimal("18"), "018"),
            ("Char", "18", "18", 18),
            ("Num", "018", "018", 18),
            ("Num", Decimal("1"), "1", True),
            ("Num", Decimal("18"), " 18", 18),
        ):
            with self.subTest(declared=declared, source=source, output=output):
                self.assertEqual(assess(
                    record([{"row_number": 1, "values": {"AETERM": output}}]),
                    "negative", validation(value=annotation), {"ae.xpt": [8]},
                    worksheet_rows={"ae.xpt": {
                        1: {"A": "AETERM"}, 3: {"A": declared}, 8: {"A": source},
                    }},
                )["status"], "different")

    def test_variable_schema_annotations_confirm_a_table_level_finding(self):
        expectation = validation("Variable", Decimal(1), "[PRESENT]")
        expectation[3] = dict(zip("ABCDEF", (1, "ae.xpt", "Variable", 1, "AEDECOD", "[ABSENT]")))
        expectation[4] = dict(zip("ABCDEF", (1, "ae.xpt", "Variable", 1, "$count", Decimal(1))))
        values = {"AETERM": None, "AEDECOD": "Not in dataset", "$count": 1}
        finding = {"failing_row_numbers": [], "values": values}
        columns = {"ae.xpt": {"USUBJID", "AETERM"}}
        inputs = {"ae.xpt": [5, 8]}

        def compare(items, *, notes=expectation, source=columns, sensitivity="dataset"):
            return assess(record(items, sensitivity=sensitivity), "negative", notes, inputs,
                          worksheet_columns=source)

        result = compare([finding])
        self.assertEqual(result["status"], "confirmed")
        self.assertIn("schema_annotations", result["checked"])
        self.assertNotIn("finding_level", result["checked"])
        self.assertNotIn("finding_location", result["checked"])

        submitted = record([finding], sensitivity="dataset")
        skip = {"file_name": "dm.xpt", "outcome": "skip", "findings": []}
        submitted["result"]["reports"].append(skip)
        for diagnostic, status in (("out_of_scope", "confirmed"), ("row_skipped", "partial")):
            with self.subTest(diagnostic=diagnostic):
                skip["diagnostic"] = {"code": diagnostic}
                self.assertEqual(assess(submitted, "negative", expectation, inputs,
                                        worksheet_columns=columns)["status"], status)

        for label, changed in (
            ("unreported column", {"failing_row_numbers": [], "values": {
                "AEDECOD": "Not in dataset", "$count": 1,
            }}),
            ("bad presence evidence", {**finding, "values": {**values, "AETERM": "Not in dataset"}}),
            ("bad absence evidence", {**finding, "values": {**values, "AEDECOD": None}}),
            ("wrong typed value", {**finding, "values": {**values, "$count": "1"}}),
            ("row-based dataset finding", {**finding, "failing_row_numbers": [1]}),
            ("record finding", {"row_number": 1, "values": values}),
        ):
            with self.subTest(label=label):
                self.assertEqual(compare([changed])["status"], "different")
        self.assertEqual(compare([finding, finding])["status"], "different")
        self.assertEqual(compare([finding], source=None)["status"], "different")
        self.assertEqual(compare([finding], source={"ae.xpt": {"AEDECOD"}})["status"], "different")
        self.assertEqual(compare([finding], sensitivity="record")["status"], "different")
        other_position = {1: HEADERS, **{
            i: {**row, "D": 2} for i, row in expectation.items() if i != 1
        }}
        self.assertEqual(compare([finding], notes=other_position)["status"], "different")
        other_table = {1: HEADERS, 2: {**expectation[2], "B": "dm.xpt"}}
        self.assertEqual(assess(record([finding], sensitivity="dataset"), "negative",
                                other_table, {**inputs, "dm.xpt": [5]},
                                worksheet_columns={**columns, "dm.xpt": {"AETERM"}})["status"],
                         "different")

    def test_record_annotations_match_group_contributors_one_to_one(self):
        notes = validation()
        notes[3] = dict(zip("ABCDEF", (1, "ae.xpt", "Record", 8, "VISITNUM", Decimal(2))))
        first = {"row_number": 2, "values": {"AETERM": "001"}}
        group = {"key": {"VISITNUM": 2}, "contributors": [first]}
        inputs = {"ae.xpt": [5, 8, 9]}

        def compare(groups):
            return assess(record(groups, sensitivity="group"), "negative", notes, inputs)

        result = compare([group])
        self.assertEqual(result["status"], "confirmed")
        self.assertIn("group_contributor_rows", result["checked"])
        self.assertNotIn("finding_level", result["checked"])
        for groups in (
            [group, group],
            [{**group, "contributors": [first, {**first, "row_number": 3}]}],
            [{**group, "contributors": [{**first, "row_number": 1}]}],
            [{**group, "key": {"VISITNUM": "2"}}],
            [{**group, "contributors": [{**first, "values": {"AETERM": "001", "VISITNUM": 3}}]}],
            [group, {**group, "contributors": []}],
        ):
            with self.subTest(groups=groups):
                self.assertEqual(compare(groups)["status"], "different")

        second = {"row_number": 3, "values": {"AETERM": "002"}}
        notes[4] = dict(zip("ABCDEF", (1, "ae.xpt", "Record", 9, "AETERM", "002")))
        self.assertEqual(compare([{**group, "contributors": [first, second]}])["status"], "confirmed")
        notes[4]["F"] = "wrong"
        self.assertEqual(compare([{**group, "contributors": [first, second]}])["status"], "needs_review")

    def test_paired_annotations_require_the_engine_matched_row(self):
        expectation = validation(row=Decimal(8), value="not expected")
        expectation[3] = dict(zip("ABCDEF", (1, "dm.xpt", "Record", 7, "DM.RFSTDTC", "2024")))
        sheets = {"dm.xpt": {
            1: {"A": "RFSTDTC"}, 3: {"A": "Char"}, 5: {"A": "2024"}, 7: {"A": "2024"},
        }}
        finding = {"row_number": 1, "values": {"AETERM": "not expected", "DM.RFSTDTC": "2024"}}
        observed = record([finding])
        observed["result"]["reports"].append({"file_name": "dm.xpt", "outcome": "skip",
                                               "diagnostic": {"code": "out_of_scope"}, "findings": []})
        observed["datasets"] = [{"domain": "AE"}, {"domain": "DM"}]
        observed["match_origins"] = [(0, 0, 1, 2)]
        rows = {"ae.xpt": [8], "dm.xpt": [5, 7]}
        result = assess(observed, "negative", expectation, rows, worksheet_rows=sheets)
        self.assertEqual(result["status"], "confirmed")
        self.assertIn("matched_record_origins", result["checked"])
        for origin in ([], [(0, 0, 1, 1)], [(0, 0, 0, 1)]):
            observed["match_origins"] = origin
            self.assertEqual(assess(
                observed, "negative", expectation, rows, worksheet_rows=sheets,
            )["status"], "different")
        observed["match_origins"] = [(0, 0, 1, 2)]
        sheets["dm.xpt"][7]["A"] = "2025"
        self.assertEqual(assess(
            observed, "negative", expectation, rows, worksheet_rows=sheets,
        )["status"], "different")
        sheets["dm.xpt"][7]["A"] = "2024"
        expectation[3]["F"] = None
        sheets["dm.xpt"][7]["A"] = ""
        finding["values"]["DM.RFSTDTC"] = ""
        self.assertEqual(assess(
            observed, "negative", expectation, rows, worksheet_rows=sheets,
        )["status"], "partial")
        finding["values"]["DM.RFSTDTC"] = None
        self.assertEqual(assess(
            observed, "negative", expectation, rows, worksheet_rows=sheets,
        )["status"], "different")
        finding["values"]["DM.RFSTDTC"] = ""
        observed["result"]["reports"][0]["findings"].append(finding)
        self.assertEqual(assess(
            observed, "negative", expectation, rows, worksheet_rows=sheets,
        )["status"], "different")

    def test_polarity_and_explicit_skip_have_different_evidence(self):
        positive = record(outcome="pass")
        self.assertEqual(assess(positive, "positive", None, {})["status"], "partial")
        skipped = record(outcome="skip")
        self.assertEqual(assess(skipped, "positive", None, {})["status"], "needs_review")
        self.assertEqual(assess(
            skipped, "positive", None, {}, expected_skips=("ae.xpt",),
        )["status"], "different")
        report = skipped["result"]["reports"][0]
        report["diagnostic"] = {"code": "row_skipped"}
        self.assertEqual(assess(
            skipped, "positive", None, {}, expected_skips=("ae.xpt",),
        )["status"], "confirmed")
        for diagnostic in ({"code": "out_of_scope"}, {"code": "no_matching_rows"}, None):
            with self.subTest(diagnostic=diagnostic):
                report["diagnostic"] = diagnostic
                self.assertEqual(assess(
                    skipped, "positive", None, {}, expected_skips=("ae.xpt",),
                )["status"], "different")

    def test_upstream_changes_cannot_alter_independent_assessment(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "results.json"
            observed = record([{"row_number": 1, "values": {"AETERM": "001"}}])
            expected = validation()
            kwargs = ("negative", expected, {"ae.xpt": [8]})
            independent = assess(observed, *kwargs)
            self.assertEqual(independent["status"], "confirmed")
            for contents, state in (
                (None, "no_record"),
                ("{", "not_comparable"),
                (json.dumps({"datasets": [{
                    "dataset": "ae.xpt", "execution_status": "success",
                    "errors": [{"row": 1, "value": {"AETERM": "different"}}],
                }]}), "different"),
                (json.dumps({"datasets": [{
                    "dataset": "ae.xpt", "execution_status": "success",
                    "errors": [{"row": 1, "value": {"AETERM": "001"}}],
                }]}), "matches"),
            ):
                if contents is not None:
                    path.write_text(contents)
                self.assertEqual(upstream_comparison(observed, path)["status"], state)
                self.assertEqual(assess(observed, *kwargs), independent)
            self.assertEqual(assess(observed, None, None, {})["status"], "no_independent_expectation")

    def test_reports_agree_and_show_differences(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            case = record(outcome="pass")
            case["conformance"] = assess(case, "positive", None, {})
            case["upstream"] = upstream_comparison(case, directory / "not_present.json")
            case["references"] = [{
                "id": "whodrug-synthetic-c3-atc-b01ac", "kind": "synthetic",
                "files": ["Version.csv", "ATC.csv"],
                "source": "https://atcddd.fhi.no/atc_ddd_index/?code=B01AC",
            }]
            report([case], directory, {
                "subset": True, "engine": "engine", "fixture": "fixture", "runner": "runner",
                "command": "run again",
            })
            csv_source = directory / "cases.csv"
            self.assertTrue(csv_source.read_bytes().startswith(b"\xef\xbb\xbf"))
            with csv_source.open(encoding="utf-8-sig", newline="") as source:
                entries = list(csv.DictReader(source))
            details = [json.loads(line) for line in (directory / "cases.jsonl").read_text().splitlines()]
            self.assertEqual([r["ケースID"] for r in entries], [r["case_id"] for r in details])
            self.assertEqual(entries[0]["ルール適合"], "部分確認")
            # A synthetic reference is marked in both the CSV column
            # and the summary note — and excluded from the versioned list.
            self.assertEqual(entries[0]["合成参照"], "whodrug-synthetic-c3-atc-b01ac")
            summary = (directory / "summary.md").read_text()
            self.assertIn("| ルール適合 | 部分確認 | 1 |", summary)
            self.assertIn("| 上流比較 | 上流記録なし | 1 |", summary)
            self.assertIn("使用した版付き参照: なし", summary)
            self.assertIn("合成参照を使用: 1 ケース", summary)
            self.assertIn("https://atcddd.fhi.no/atc_ddd_index/?code=B01AC", summary)

    def test_upstream_metadata_row_is_the_variable_ordinal(self):
        observed = record([{
            "variable_name": "AETERM", "variable_order_number": 3,
            "values": {"variable_label": "Reported term"},
        }])
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "results.json"
            data = {"datasets": [{
                "dataset": "ae.xpt", "execution_status": "success",
                "errors": [{"row": 3, "value": {"variable_name": "AETERM", "variable_label": "Reported term"}}],
            }]}
            path.write_text(json.dumps(data))
            self.assertEqual(upstream_comparison(observed, path)["status"], "matches")
            data["datasets"][0]["errors"][0]["row"] = 4
            path.write_text(json.dumps(data))
            self.assertEqual(upstream_comparison(observed, path)["status"], "different")

    def test_upstream_success_zero_errors_matches_only_proven_invisible_row_skip(self):
        observed = record(outcome="skip")
        observed["result"]["reports"][0].update(
            finding_count=None, diagnostic={"code": "row_skipped"},
        )
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "results.json"
            data = {"datasets": [{"dataset": "ae.xpt", "execution_status": "success", "errors": []}]}
            path.write_text(json.dumps(data))

            self.assertEqual(upstream_comparison(observed, path)["status"], "different")
            result = upstream_comparison(observed, path, upstream_invisible_skips=("ae.xpt",))
            self.assertEqual(result["status"], "matches")
            self.assertIn("upstream_invisible_row_skips", result["checked"])

            for diagnostic in ({"code": "out_of_scope"}, {"code": "no_matching_rows"}, None):
                with self.subTest(diagnostic=diagnostic):
                    observed["result"]["reports"][0]["diagnostic"] = diagnostic
                    self.assertEqual(upstream_comparison(
                        observed, path, upstream_invisible_skips=("ae.xpt",),
                    )["status"], "different")
            observed["result"]["reports"][0]["diagnostic"] = {"code": "row_skipped"}
            data["datasets"][0]["errors"] = [{"row": 1, "value": {"AETERM": "001"}}]
            path.write_text(json.dumps(data))
            self.assertEqual(upstream_comparison(
                observed, path, upstream_invisible_skips=("ae.xpt",),
            )["status"], "different")

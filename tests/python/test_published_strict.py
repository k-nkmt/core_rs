import json
import sys
import unittest
from copy import deepcopy
from decimal import Decimal
from pathlib import Path
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))

from published_strict import assess_strict


class StrictPublishedTests(unittest.TestCase):
    def test_schema_count_uses_all_entries_and_does_not_attribute_total_to_target(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["FA"]}},
            "Operations": [{"id": "$n", "name": "--LNKID", "operator": "variable_count"}],
            "Check": {"all": [{"name": "--LNKID", "operator": "exists"},
                              {"name": "$n", "operator": "less_than", "value": 3}]},
            "Outcome": {"Output Variables": ["--LNKID", "$n"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "fa.xpt"}, 3: {"A": "aex.xpt"}},
            "fa.xpt": {1: {"A": "FALNKID"}, 2: {}, 3: {"A": "Char"}, 5: {"A": "L1"}, 6: {"A": "L1"}},
            "aex.xpt": {1: {"A": "AEXLNKID"}},
        }
        notes = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "fa.xpt", "Record", 5, "FALNKID", "L1"))),
            3: dict(zip("ABCDEF", (1, "fa.xpt", "Record", 5, "$n", Decimal(2)))),
        }
        values = {"$n": {"value": 2, "source_input_index": None},
                  "FALNKID": {"value": "L1", "contributions": [{"value": "L1", "row_numbers": [1, 2]}]}}
        record = {"execution": "succeeded",
                  "datasets": [{"file": "fa.xpt", "domain": "FA"}, {"file": "aex.xpt", "domain": "AE"}],
                  "result": {"status": "accepted", "sensitivity": "dataset", "reports": [
                      {"file_name": "fa.xpt", "status": "succeeded", "outcome": "fail", "finding_count": 1,
                       "findings": [{"failing_row_numbers": [], "values": values}]},
                      {"file_name": "aex.xpt", "status": "succeeded", "outcome": "skip", "finding_count": None,
                       "findings": [], "diagnostic": {"code": "out_of_scope"}},
                  ]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=notes,
                                 row_maps={"fa.xpt": [5, 6], "aex.xpt": []})["status"]

        self.assertEqual(check(), "matches")
        values["$n"]["source_input_index"] = 0
        self.assertEqual(check(), "different")
        sheets["aex.xpt"][1]["A"] = "AELNKID"
        self.assertEqual(check(), "pending")

    def test_dataset_schema_count_accepts_header_note_and_checks_full_projection(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Operations": [{"id": "$n", "name": "--LNKGRP", "operator": "variable_count"}],
            "Check": {"all": [{"name": "--LNKGRP", "operator": "exists"},
                              {"name": "$n", "operator": "less_than", "value": 2}]},
            "Outcome": {"Output Variables": ["--LNKGRP", "$n"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "fa.xpt"}},
            "fa.xpt": {
                1: {"A": "STUDYID", "B": "FALNKGRP"}, 2: {}, 3: {"A": "Char", "B": "Char"},
                5: {"A": "S1", "B": "A"}, 6: {"A": "S1", "B": "A"}, 7: {"A": "S1", "B": "B"},
            },
        }
        notes = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "fa.xpt", "Variable", 1, "FALNKGRP", "[PRESENT]"))),
            3: dict(zip("ABCDEF", (1, "fa.xpt", "Variable", "N/A", "$n", Decimal(1)))),
        }
        count = {"value": 1, "source_input_index": None}
        first = {"value": "A", "row_numbers": [1, 2]}
        values = {"$n": count, "FALNKGRP": {"value": "A, B", "contributions": [
            first, {"value": "B", "row_numbers": [3]},
        ]}}
        record = {
            "execution": "succeeded", "datasets": [{"file": "fa.xpt", "domain": "FA"}],
            "result": {"status": "accepted", "sensitivity": "dataset", "reports": [
                {"file_name": "fa.xpt", "status": "succeeded", "outcome": "fail", "finding_count": 1,
                 "findings": [{"failing_row_numbers": [], "values": values}]},
            ]},
        }

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=notes,
                                 row_maps={"fa.xpt": [5, 6, 7]})["status"]

        self.assertEqual(check(), "matches")
        first["row_numbers"] = [1]
        self.assertEqual(check(), "different")
        first["row_numbers"] = [1, 2]
        count["source_input_index"] = 0
        self.assertEqual(check(), "different")
        count["source_input_index"] = None
        for field, invalid in (("D", 2), ("E", "UNKNOWN"), ("E", "STUDYID"), ("F", "A")):
            with self.subTest(field=field, invalid=invalid):
                original = notes[2][field]
                notes[2][field] = invalid
                self.assertEqual(check(), "pending")
                notes[2][field] = original

    def test_dataset_numeric_output_projects_decimal_text_and_contributions(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["LB"]}},
            "Check": {"all": [{"name": "--TPTNUM", "operator": "exists"},
                              {"name": "--TPT", "operator": "not_exists"}]},
            "Outcome": {"Output Variables": ["--TPTNUM", "--STRESN", "--TPT"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "lb.xpt"}},
            "lb.xpt": {
                1: {"A": "LBTPTNUM", "B": "LBSTRESN"}, 2: {}, 3: {"A": "Num", "B": "Num"},
                5: {"A": Decimal("2"), "B": Decimal("1.0")},
                6: {"A": Decimal("1"), "B": Decimal("0.5")},
                7: {"A": Decimal("2"), "B": Decimal("-0.0")},
            },
        }
        notes = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "lb.xpt", "Variable", 1, "LBTPTNUM", "[PRESENT]"))),
            3: dict(zip("ABCDEF", (1, "lb.xpt", "Variable", 1, "LBSTRESN", "[PRESENT]"))),
            4: dict(zip("ABCDEF", (1, "lb.xpt", "Variable", 1, "LBTPT", "[ABSENT]"))),
        }
        values = {
            "LBTPTNUM": {"value": "2, 1", "contributions": [
                {"value": "2", "row_numbers": [1, 3]},
                {"value": "1", "row_numbers": [2]},
            ]},
            "LBSTRESN": {"value": "1, 0.5, 0", "contributions": [
                {"value": "1", "row_numbers": [1]},
                {"value": "0.5", "row_numbers": [2]},
                {"value": "0", "row_numbers": [3]},
            ]},
            "LBTPT": {"value": "Not in dataset",
                      "contributions": [{"value": "Not in dataset", "row_numbers": []}]},
        }
        record = {
            "execution": "succeeded", "datasets": [{"file": "lb.xpt", "domain": "LB"}],
            "result": {"status": "accepted", "sensitivity": "dataset", "reports": [
                {"file_name": "lb.xpt", "status": "succeeded", "outcome": "fail", "finding_count": 1,
                 "findings": [{"failing_row_numbers": [], "values": values}]},
            ]},
        }

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=notes,
                                 row_maps={"lb.xpt": [5, 6, 7]})["status"]

        self.assertEqual(check(), "matches")
        values["LBTPTNUM"]["contributions"][0]["row_numbers"] = [1]
        self.assertEqual(check(), "different")
        values["LBTPTNUM"]["contributions"][0]["row_numbers"] = [1, 3]
        sheets["lb.xpt"][5]["A"] = Decimal("3")
        self.assertEqual(check(), "different")

    def test_dataset_schema_absence_note_requires_a_declared_guarded_output(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["VS"]}},
            "Check": {"all": [{"name": "--RFTDTC", "operator": "exists"},
                              {"name": "--TPTREF", "operator": "not_exists"}]},
            "Outcome": {"Output Variables": ["--RFTDTC", "--TPTREF"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "vs.xpt"}},
            "vs.xpt": {1: {"A": "VSRFTDTC"}, 2: {}, 3: {"A": "Char"},
                       5: {"A": "2024-01-01"}, 6: {"A": "2024-01-01"}},
        }
        notes = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "vs.xpt", "Variable", 1, "VSRFTDTC", "[PRESENT]"))),
            3: dict(zip("ABCDEF", (1, "vs.xpt", "Variable", 1, "VSTPTREF", "Not in dataset"))),
        }
        values = {
            "VSRFTDTC": {"value": "2024-01-01",
                         "contributions": [{"value": "2024-01-01", "row_numbers": [1, 2]}]},
            "VSTPTREF": {"value": "Not in dataset",
                         "contributions": [{"value": "Not in dataset", "row_numbers": []}]},
        }
        record = {
            "execution": "succeeded", "datasets": [{"file": "vs.xpt", "domain": "VS"}],
            "result": {"status": "accepted", "sensitivity": "dataset", "reports": [
                {"file_name": "vs.xpt", "status": "succeeded", "outcome": "fail", "finding_count": 1,
                 "findings": [{"failing_row_numbers": [], "values": values}]},
            ]},
        }

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=notes,
                                 row_maps={"vs.xpt": [5, 6]})["status"]

        self.assertEqual(check(), "matches")
        for marker in ("Not in dataset", "[ABSENT]"):
            notes[3]["F"] = marker
            for variable in ("VSUNRELATED", "VSRFTDTC"):
                with self.subTest(marker=marker, variable=variable):
                    notes[3]["E"] = variable
                    self.assertEqual(check(), "pending")
        notes[3]["E"] = "VSTPTREF"
        values["VSTPTREF"]["contributions"][0]["row_numbers"] = [1]
        self.assertEqual(check(), "different")
        values["VSTPTREF"]["contributions"][0]["row_numbers"] = []
        sheets["vs.xpt"][1]["B"] = "VSTPTREF"
        sheets["vs.xpt"][3]["B"] = "Char"
        self.assertEqual(check(), "pending")

    def test_numeric_annotation_matches_excel_precision_not_a_nearby_text_value(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [{"name": "TSVAL", "operator": "not_matches_regex", "value": r"^[0-9]+$"}]},
            "Outcome": {"Output Variables": ["TSVAL"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "ts.xpt"}},
                  "ts.xpt": {1: {"A": "TSVAL"}, 2: {}, 3: {"A": "Char"}, 5: {"A": "1.1"}}}
        notes = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "ts.xpt", "Record", 5, "TSVAL", Decimal("1.1000000000000001")))),
        }
        values = {"TSVAL": "1.1"}
        record = {"execution": "succeeded", "datasets": [{"file": "ts.xpt", "domain": "TS"}],
                  "result": {"status": "accepted", "sensitivity": "record", "reports": [
                      {"file_name": "ts.xpt", "status": "succeeded", "outcome": "fail", "finding_count": 1,
                       "findings": [{"row_number": 1, "values": values}]},
                  ]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=notes,
                                 row_maps={"ts.xpt": [5]})["status"]

        self.assertEqual(check(), "matches")
        values["TSVAL"] = 1.1
        self.assertEqual(check(), "different")
        notes[2]["F"] = Decimal("1.100000000000001")
        self.assertEqual(check(), "pending")

    def test_duplicate_tuple_notes_require_each_physical_row_and_typed_outputs(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [{"name": "USUBJID", "operator": "is_not_unique_set", "value": "DOMAIN"}]},
            "Outcome": {"Output Variables": ["USUBJID", "AGE"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}},
                  "dm.xpt": {1: dict(zip("ABC", ("USUBJID", "DOMAIN", "AGE"))),
                             2: {}, 3: {"A": "Char", "B": "Char", "C": "Num"},
                             5: {"A": Decimal(1001), "B": "DM", "C": ""},
                             6: {"A": Decimal(1001), "B": "DM", "C": 50},
                             7: {"A": Decimal(1001), "B": "AE", "C": 25}}}
        notes = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "dm.xpt", "Variable", 5, "USUBJID", Decimal(1001)))),
            3: dict(zip("ABCDEF", (2, "dm.xpt", "Variable", 6, "USUBJID", Decimal(1001)))),
        }
        findings = [{"row_number": row, "values": {"USUBJID": "1001", "AGE": age}}
                    for row, age in ((1, None), (2, 50))]
        record = {"execution": "succeeded", "datasets": [{"file": "dm.xpt", "domain": "DM"}],
                  "result": {"status": "accepted", "sensitivity": "record", "reports": [
                      {"file_name": "dm.xpt", "status": "succeeded", "outcome": "fail",
                       "finding_count": 2, "findings": findings},
                  ]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=notes,
                                 row_maps={"dm.xpt": [5, 6, 7]})["status"]

        self.assertEqual(check(), "matches")
        findings[0]["values"]["AGE"] = ""
        self.assertEqual(check(), "different")
        notes[3]["D"] = 7
        self.assertEqual(check(), "pending")

    def test_adjacent_record_annotation_points_to_both_rows_but_only_left_row_fails(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [{"name": "SEENDTC", "operator": "does_not_have_next_corresponding_record",
                               "value": "SESTDTC", "within": "USUBJID", "ordering": "SESTDTC"}]},
            "Outcome": {"Output Variables": ["ETCD", "SESTDTC"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "se.xpt"}},
            "se.xpt": {1: dict(zip("ABCD", ("USUBJID", "ETCD", "SESTDTC", "SEENDTC"))),
                       2: {}, 3: dict.fromkeys("ABCD", "Char"),
                       5: dict(zip("ABCD", ("P1", "A", "2022-04-01", "2022-04-02"))),
                       6: dict(zip("ABCD", ("P1", "B", "2022-04-03", "2022-04-04"))),
                       7: dict(zip("ABCD", ("P2", "C", "2022-04-03", "2022-04-04")))},
        }
        notes = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "se.xpt", "Record", 6, "SESTDTC", "2022-04-03"))),
            3: dict(zip("ABCDEF", (1, "se.xpt", "Record", 5, "ETCD", "A"))),
        }
        findings = [{"row_number": 1, "values": {"ETCD": "A", "SESTDTC": "2022-04-01"}}]
        record = {"execution": "succeeded", "datasets": [{"file": "se.xpt", "domain": "SE"}],
                  "result": {"status": "accepted", "sensitivity": "record", "reports": [
                      {"file_name": "se.xpt", "status": "succeeded", "outcome": "fail",
                       "finding_count": 1, "findings": findings},
                  ]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=notes,
                                 row_maps={"se.xpt": [5, 6, 7]})["status"]

        self.assertEqual(check(), "matches")
        notes[2]["D"] = 7  # Same value, but a different subject's row.
        self.assertEqual(check(), "pending")
        notes[2]["D"] = 6
        findings[0]["values"]["SESTDTC"] = "2022-04-03"
        self.assertEqual(check(), "different")

    def test_record_schema_only_annotations_require_the_actual_failing_rows(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [
                {"name": "AEBODSYS", "operator": "non_empty"},
                {"any": [{"name": "AEBDSYCD", "operator": "not_exists"},
                         {"name": "AEBDSYCD", "operator": "empty"}]},
            ]},
            "Outcome": {"Output Variables": ["AEBODSYS", "AEBDSYCD"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "ae.xpt"}},
                  "ae.xpt": {1: {"A": "AEBODSYS", "B": "AESEQ"}, 2: {}, 3: {"A": "Char", "B": "Num"},
                             5: {"A": "Body system", "B": 1}, 6: {"B": 2}}}
        notes = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "ae.xpt", "Variable", 5, "AEBDSYCD", "Not in dataset"))),
            3: dict(zip("ABCDEF", (1, "ae.xpt", "Variable", 5, "AEBODSYS", "[PRESENT]"))),
        }
        record = {"execution": "succeeded", "datasets": [{"file": "ae.xpt", "domain": "AE"}],
                  "result": {"status": "accepted", "sensitivity": "record", "reports": [
                      {"file_name": "ae.xpt", "status": "succeeded", "outcome": "fail", "finding_count": 1,
                       "findings": [{"row_number": 1, "values": {
                           "AEBODSYS": "Body system", "AEBDSYCD": "Not in dataset",
                       }}]},
                  ]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=notes,
                                 row_maps={"ae.xpt": [5, 6]})["status"]

        self.assertEqual(check(), "matches")
        notes[2]["D"] = notes[3]["D"] = 6
        self.assertEqual(check(), "pending")

    def test_numeric_cells_format_before_independent_regex_evaluation(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [{"name": "TSVAL", "operator": "not_matches_regex",
                               "value": r"^(-?[1-9]\d*|0)$"}]},
            "Outcome": {"Output Variables": ["TSVAL"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "ts.xpt"}},
                  "ts.xpt": {1: {"A": "TSVAL"}, 2: {}, 3: {"A": "Num"},
                             5: {"A": 1.1}, 6: {"A": 1.0}, 7: {"A": 0.0},
                             8: {"A": -0.0}, 9: {"A": None}}}
        findings = [{"row_number": 1, "values": {"TSVAL": 1.1}}]
        report = {"file_name": "ts.xpt", "status": "succeeded", "outcome": "fail",
                  "findings": findings, "finding_count": 1}
        record = {"execution": "succeeded", "datasets": [{"file": "ts.xpt", "domain": "TS"}],
                  "result": {"status": "accepted", "sensitivity": "record", "reports": [report]}}
        notes = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "ts.xpt", "Record", 5, "TSVAL", 1.1))),
        }
        assessed = assess_strict(record, "negative", rule, sheets, validation=notes,
                                 row_maps={"ts.xpt": [5, 6, 7, 8, 9]})
        self.assertEqual(assessed["status"], "matches")

    def test_unannotated_regex_negative_requires_every_violating_row(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"any": [{"name": "--TESTCD", "operator": "not_matches_regex",
                               "value": "^[A-Z][A-Z0-9]{0,7}$"}]},
            "Outcome": {"Output Variables": ["--TESTCD"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "vs.xpt"}},
                  "vs.xpt": {1: {"A": "VSTESTCD", "B": "DOMAIN"}, 2: {},
                             3: {"A": "Char", "B": "Char"},
                             5: {"A": "PULSE", "B": "VS"}, 6: {"A": "1PULSE", "B": "VS"},
                             7: {"A": None, "B": "VS"}, 8: {"A": "PULSE&", "B": "VS"}}}
        findings = [{"row_number": pos, "values": {"VSTESTCD": value}}
                    for pos, value in ((2, "1PULSE"), (4, "PULSE&"))]
        report = {"file_name": "vs.xpt", "status": "succeeded", "outcome": "fail",
                  "findings": findings, "finding_count": 2}
        record = {"execution": "succeeded", "datasets": [{"file": "vs.xpt", "domain": "VS"}],
                  "result": {"status": "accepted", "sensitivity": "record", "reports": [report]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, row_maps={"vs.xpt": [5, 6, 7, 8]})["status"]

        self.assertEqual(check(), "matches")
        findings.pop()
        report["finding_count"] = 1
        self.assertEqual(check(), "different")

    def test_child_reference_checks_same_subject_not_a_matching_value_elsewhere(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["CO"]}},
            "Match Datasets": [{"Name": "CO", "Child": True, "Keys": ["USUBJID"]}],
            "Check": {"all": [
                {"name": "IDVAR", "operator": "non_empty"},
                {"name": "IDVARVAL", "operator": "non_empty"},
                {"name": "IDVARVAL", "operator": "not_equal_to", "value": "IDVAR",
                 "value_is_reference": True, "type_insensitive": True},
            ]},
            "Outcome": {"Output Variables": ["RDOMAIN", "IDVAR", "IDVARVAL"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "co.xpt"}, 3: {"A": "lb.xpt"}},
            "co.xpt": {1: dict(zip("ABCDE", ("STUDYID", "USUBJID", "RDOMAIN", "IDVAR", "IDVARVAL"))),
                       2: {}, 3: dict.fromkeys("ABCDE", "Char"),
                       5: dict(zip("ABCDE", ("S1", "P1", "LB", "LBSEQ", "7")))},
            "lb.xpt": {1: dict(zip("ABC", ("STUDYID", "USUBJID", "LBSEQ"))), 2: {},
                       3: dict(zip("ABC", ("Char", "Char", "Num"))),
                       5: {"A": "S1", "B": "P1", "C": 8},
                       6: {"A": "S1", "B": "P2", "C": 7}},
        }
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "co.xpt", "Record", 5, "IDVARVAL", "7"))),
        }
        record = {"execution": "succeeded",
                  "datasets": [{"file": "co.xpt", "domain": "CO"}, {"file": "lb.xpt", "domain": "LB"}],
                  "result": {"status": "accepted", "sensitivity": "record", "reports": [
                      {"file_name": "co.xpt", "status": "succeeded", "outcome": "fail", "finding_count": 1,
                       "findings": [{"row_number": 1, "values": {
                           "RDOMAIN": "LB", "IDVAR": "LBSEQ", "IDVARVAL": "7",
                       }}]},
                      {"file_name": "lb.xpt", "status": "succeeded", "outcome": "skip", "finding_count": None,
                       "findings": [], "diagnostic": {"code": "out_of_scope"}},
                  ]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"co.xpt": [5], "lb.xpt": [5, 6]})["status"]

        self.assertEqual(check(), "matches")
        sheets["lb.xpt"][5]["C"] = 7
        self.assertEqual(check(), "pending")

    def test_record_sensitivity_dataset_metadata_compares_ordered_inventory_and_origin(self):
        rule = {
            "Rule Type": "Dataset Metadata Check", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["QS"]}},
            "Operations": [{"id": "$names", "operator": "dataset_names"}],
            "Check": {"all": [
                {"name": "dataset_name", "operator": "matches_regex", "value": "^QS[A-Z0-9]+$"},
                {"name": "dataset_name", "operator": "prefix_is_not_contained_by_case_insensitive",
                 "prefix": 2, "value": "$names"},
            ]},
            "Outcome": {"Output Variables": ["dataset_name", "$names"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}, 3: {"A": "qs1.xpt"}},
                  "dm.xpt": {}, "qs1.xpt": {}}
        notes = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "qs1.xpt", "Dataset", "N/A", "dataset_name", "QS1"))),
            3: dict(zip("ABCDEF", (1, "qs1.xpt", "Dataset", "N/A", "$names", '"dm", "qs1"'))),
        }
        values = {"dataset_name": {"value": "QS1", "source_input_index": 1},
                  "$names": {"value": ["DM", "QS1"], "source_input_index": 1}}
        record = {"execution": "succeeded",
                  "datasets": [{"file": "dm.xpt", "domain": "DM"}, {"file": "qs1.xpt", "domain": "QS"}],
                  "result": {"status": "accepted", "sensitivity": "record", "reports": [
                      {"file_name": "dm.xpt", "status": "succeeded", "outcome": "skip", "findings": [],
                       "finding_count": None, "diagnostic": {"code": "out_of_scope"}},
                      {"file_name": "qs1.xpt", "status": "succeeded", "outcome": "fail",
                       "findings": [{"failing_row_numbers": [], "values": values}], "finding_count": 1},
                  ]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=notes,
                                 row_maps={"dm.xpt": [], "qs1.xpt": []})["status"]

        self.assertEqual(check(), "matches")
        values["$names"]["value"].reverse()
        self.assertEqual(check(), "different")
        values["$names"]["value"].reverse()
        values["$names"]["source_input_index"] = 0
        self.assertEqual(check(), "different")
        notes[3]["F"] = '"qs1", "dm"'
        self.assertEqual(check(), "pending")

    def test_variable_group_requires_all_physical_contributors(self):
        rule = {
            "Rule Type": "Value Check with Variable Metadata", "Sensitivity": "Group",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Grouping_Variables": ["variable_name"],
            "Operations": [{"id": "$max", "name": "variable_value_length", "operator": "max",
                            "group": ["variable_name"], "use_rule_type_table": True}],
            "Check": {"all": [
                {"name": "variable_data_type", "operator": "equal_to", "value": "Char",
                 "value_is_literal": True},
                {"name": "variable_length", "operator": "greater_than", "value": "$max"},
            ]},
            "Outcome": {"Output Variables": ["variable_name", "variable_length", "$max"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}},
                  "dm.xpt": {1: {"A": "ID", "B": "QVAL"}, 2: {},
                             3: {"A": "Num", "B": "Char"}, 4: {"A": 8, "B": 9},
                             5: {"A": 1, "B": "ab"}, 6: {"A": 2}}}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "dm.xpt", "Variable", "N/A", "variable_name", "QVAL"))),
            3: dict(zip("ABCDEF", (1, "dm.xpt", "Variable", "N/A", "$max", Decimal(2)))),
        }
        contributors = [{"row_number": row, "variable_name": "QVAL",
                         "values": {"variable_name": "QVAL", "variable_length": 9, "$max": 2}}
                        for row in (1, 2)]
        record = {"execution": "succeeded", "datasets": [{"file": "dm.xpt"}],
                  "result": {"status": "accepted", "sensitivity": "group", "reports": [
                      {"file_name": "dm.xpt", "status": "succeeded", "outcome": "fail", "finding_count": 1,
                       "findings": [{"key": {"variable_name": "QVAL"}, "contributors": contributors}]},
                  ]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"dm.xpt": [5, 6]})["status"]

        self.assertEqual(check(), "matches")
        contributors.pop()
        self.assertEqual(check(), "different")

    def test_combined_variable_metadata_distinguishes_missing_from_empty(self):
        rule = {
            "Rule Type": "Variable Metadata Check against Define XML and Library Metadata",
            "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [
                {"name": "define_variable_name", "operator": "non_empty"},
                {"name": "library_variable_core", "operator": "equal_to",
                 "value": "Perm", "value_is_literal": True},
                {"any": [{"name": "variable_name", "operator": "not_exists"},
                         {"name": "variable_is_empty", "operator": "equal_to", "value": True}]},
            ]},
            "Outcome": {"Output Variables": ["define_variable_name", "variable_name", "variable_is_empty"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}},
                  "dm.xpt": {1: {"A": "USUBJID", "B": "RACE"}, 2: {},
                             3: {"A": "Char", "B": "Char"}, 5: {"A": "01"}}}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "dm.xpt", "Variable", "N/A", "define_variable_name", "RACE"))),
            3: dict(zip("ABCDEF", (1, "dm.xpt", "Variable", "N/A", "variable_is_empty", "1"))),
            4: dict(zip("ABCDEF", (2, "dm.xpt", "Variable", "N/A", "define_variable_name", "ETHNIC"))),
            5: dict(zip("ABCDEF", (2, "dm.xpt", "Variable", "N/A", "variable_is_empty", "null"))),
        }
        findings = [
            {"variable_name": name, "variable_order_number": position,
             "values": {"define_variable_name": name, "variable_name": submitted, "variable_is_empty": empty}}
            for name, position, submitted, empty in (("RACE", 2, "RACE", True), ("ETHNIC", 3, None, None))
        ]
        with TemporaryDirectory() as tmp:
            define = Path(tmp) / "define.xml"
            define.write_text(
                '<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3">'
                '<Study><MetaDataVersion><ItemGroupDef Name="DM"><ItemRef ItemOID="IT.E"/>'
                '<ItemRef ItemOID="IT.R"/></ItemGroupDef><ItemDef OID="IT.E" Name="ETHNIC"/>'
                '<ItemDef OID="IT.R" Name="RACE"/></MetaDataVersion></Study></ODM>', encoding="utf-8",
            )
            ig = Path(tmp) / "sdtmig-3-4.json"
            ig.write_text(json.dumps({"classes": [{"name": "Special-Purpose", "datasets": [
                {"name": "DM", "datasetVariables": [{"name": name, "core": "Perm"}
                                                    for name in ("RACE", "ETHNIC")]},
            ]}]}), encoding="utf-8")
            record = {"execution": "succeeded", "datasets": [{"file": "dm.xpt", "domain": "DM"}],
                      "references": [{"id": "define", "files": [str(define)]},
                                     {"id": "sdtmig-3-4", "files": [str(ig)]}],
                      "result": {"status": "accepted", "sensitivity": "record", "reports": [
                          {"file_name": "dm.xpt", "status": "succeeded", "outcome": "fail",
                           "finding_count": 2, "findings": findings},
                      ]}}

            def check():
                return assess_strict(record, "negative", rule, sheets, validation=validation,
                                     row_maps={"dm.xpt": [5]})

            self.assertEqual(check()["status"], "matches")
            findings[1]["variable_order_number"] = 1
            self.assertEqual(check()["status"], "different")
            findings[1]["variable_order_number"] = 3
            validation[5]["F"] = "1"
            self.assertEqual(check()["status"], "pending")
            self.assertIn("variable_is_empty", check()["reason"])

    def test_define_variable_metadata_dataset_nests_variable_findings(self):
        rule = {
            "Rule Type": "Variable Metadata Check against Define XML",
            "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [
                {"name": "variable_name", "operator": "equal_to", "value": "DVTERM", "value_is_literal": True},
                {"name": "define_variable_origin_type", "operator": "equal_to",
                 "value": "Derived", "value_is_literal": True},
            ]},
            "Outcome": {"Output Variables": ["variable_name", "define_variable_origin_type"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "dv.xpt"}},
                  "dv.xpt": {1: {"A": "STUDYID", "B": "DVTERM"}, 2: {},
                             3: {"A": "Char", "B": "Char"}, 5: {"A": "01", "B": "deviation"}}}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "dv.xpt", "Dataset", "N/A", "variable_name", "DVTERM"))),
            3: dict(zip("ABCDEF", (1, "dv.xpt", "Dataset", "N/A", "define_variable_origin_type", "Derived"))),
        }
        findings = [{
            "failing_row_numbers": [], "values": {},
            "variable_findings": [{
                "variable_name": "DVTERM", "variable_order_number": 2,
                "values": {"variable_name": "DVTERM", "define_variable_origin_type": "Derived"},
            }],
        }]
        with TemporaryDirectory() as tmp:
            define = Path(tmp) / "define.xml"
            define.write_text(
                '<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3"'
                ' xmlns:def="http://www.cdisc.org/ns/def/v2.1">'
                '<Study><MetaDataVersion><ItemGroupDef Name="DV"><ItemRef ItemOID="IT.S"/>'
                '<ItemRef ItemOID="IT.T"/></ItemGroupDef>'
                '<ItemDef OID="IT.S" Name="STUDYID"><def:Origin Type="Assigned"/></ItemDef>'
                '<ItemDef OID="IT.T" Name="DVTERM"><def:Origin Type="Derived" Source="Sponsor"/></ItemDef>'
                '</MetaDataVersion></Study></ODM>', encoding="utf-8",
            )
            record = {"execution": "succeeded", "datasets": [{"file": "dv.xpt", "domain": "DV"}],
                      "references": [{"id": "define", "files": [str(define)]}],
                      "result": {"status": "accepted", "sensitivity": "dataset", "reports": [
                          {"file_name": "dv.xpt", "status": "succeeded", "outcome": "fail",
                           "finding_count": 1, "findings": findings},
                      ]}}

            def check():
                return assess_strict(record, "negative", rule, sheets, validation=validation,
                                     row_maps={"dv.xpt": [5]})

            self.assertEqual(check()["status"], "matches")
            findings[0]["variable_findings"][0]["values"]["define_variable_origin_type"] = "Assigned"
            self.assertEqual(check()["status"], "different")
            findings[0]["variable_findings"][0]["values"]["define_variable_origin_type"] = "Derived"
            validation[3]["F"] = "Collected"
            self.assertEqual(check()["status"], "pending")

    def test_define_variable_metadata_absent_counterpart_stays_null(self):
        # A submitted variable without a Define ItemDef keeps null origin:
        # it neither equals nor contradicts a literal, but `empty` sees it.
        rule = {
            "Rule Type": "Variable Metadata Check against Define XML",
            "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [
                {"name": "define_variable_origin_type", "operator": "empty"},
            ]},
            "Outcome": {"Output Variables": ["variable_name", "define_variable_origin_type"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}},
                  "dm.xpt": {1: {"A": "USUBJID", "B": "EXTRA"}, 2: {},
                             3: {"A": "Char", "B": "Char"}, 5: {"A": "01", "B": "x"}}}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "dm.xpt", "Variable", "N/A", "variable_name", "EXTRA"))),
            3: dict(zip("ABCDEF", (1, "dm.xpt", "Variable", "N/A", "define_variable_origin_type", None))),
        }
        findings = [{
            "variable_name": "EXTRA", "variable_order_number": 2,
            "values": {"variable_name": "EXTRA", "define_variable_origin_type": None},
        }]
        with TemporaryDirectory() as tmp:
            define = Path(tmp) / "define.xml"
            define.write_text(
                '<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3"'
                ' xmlns:def="http://www.cdisc.org/ns/def/v2.1">'
                '<Study><MetaDataVersion><ItemGroupDef Name="DM"><ItemRef ItemOID="IT.U"/></ItemGroupDef>'
                '<ItemDef OID="IT.U" Name="USUBJID"><def:Origin Type="Collected"/></ItemDef>'
                '</MetaDataVersion></Study></ODM>', encoding="utf-8",
            )
            record = {"execution": "succeeded", "datasets": [{"file": "dm.xpt", "domain": "DM"}],
                      "references": [{"id": "define", "files": [str(define)]}],
                      "result": {"status": "accepted", "sensitivity": "record", "reports": [
                          {"file_name": "dm.xpt", "status": "succeeded", "outcome": "fail",
                           "finding_count": 1, "findings": findings},
                      ]}}

            def check():
                return assess_strict(record, "negative", rule, sheets, validation=validation,
                                     row_maps={"dm.xpt": [5]})

            self.assertEqual(check()["status"], "matches")

    def test_negative_presence_check_requires_expected_in_scope_skip_not_a_pass(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [
                {"name": "--ELTM", "operator": "non_empty"},
                {"any": [{"name": "--TPTREF", "operator": "empty"},
                         {"name": "--TPTREF", "operator": "not_exists"}]},
            ]},
            "Outcome": {"Output Variables": ["--ELTM", "--TPTREF"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "lb.xpt"}, 3: {"A": "pp.xpt"}},
                  "lb.xpt": {1: {"A": "LBELTM"}, 2: {}, 3: {"A": "Char"}, 5: {"A": "PT05M"}},
                  "pp.xpt": {1: {"A": "PPTPTREF"}, 2: {}, 3: {"A": "Char"}, 5: {"A": "BASELINE"}}}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "lb.xpt", "Record", 5, "LBELTM", "PT05M"))),
            3: dict(zip("ABCDEF", (1, "lb.xpt", "Record", "N/A", "LBTPTREF", "[ABSENT]"))),
        }
        skipped = {"file_name": "pp.xpt", "status": "succeeded", "outcome": "skip", "finding_count": None,
                   "findings": [], "diagnostic": {"code": "row_skipped"}}
        record = {"execution": "succeeded", "datasets": [
            {"file": "lb.xpt", "domain": "LB"}, {"file": "pp.xpt", "domain": "PP"}],
            "result": {"status": "accepted", "sensitivity": "record", "reports": [
                {"file_name": "lb.xpt", "status": "succeeded", "outcome": "fail", "finding_count": 1,
                 "findings": [{"row_number": 1, "values": {"LBELTM": "PT05M", "LBTPTREF": "Not in dataset"}}]},
                skipped,
            ]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"lb.xpt": [5], "pp.xpt": [5]})["status"]

        self.assertEqual(check(), "matches")
        skipped.update(outcome="pass", finding_count=0, diagnostic=None)
        self.assertEqual(check(), "different")
        skipped.update(outcome="skip", finding_count=None, diagnostic={"code": "row_skipped"})
        for row, value in ((1, "PPELTM"), (3, "Char"), (5, "PT00M")):
            sheets["pp.xpt"][row]["B"] = value
        self.assertEqual(check(), "different")

    def test_dataset_name_check_compares_scope_scalar_source_and_empty_row_origins(self):
        rule = {
            "Rule Type": "Dataset Metadata Check", "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["SUPP--"]}},
            "Check": {"all": [{"name": "dataset_name", "operator": "longer_than", "value": 8}]},
            "Outcome": {"Output Variables": ["dataset_name"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename", "B": "Dataset Kind"},
                               2: {"A": "ae.xpt", "B": "regular"},
                               3: {"A": "suppqscqi.xpt", "B": "supplemental"}},
                  "ae.xpt": {}, "suppqscqi.xpt": {}}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "suppqscqi.xpt", "Dataset", "N/A", "dataset_name", "SUPPQSCQI"))),
        }
        finding = {"failing_row_numbers": [],
                   "values": {"dataset_name": {"value": "SUPPQSCQI", "source_input_index": 1}}}
        reports = [
            {"file_name": "ae.xpt", "status": "succeeded", "outcome": "skip", "finding_count": None,
             "findings": [], "diagnostic": {"code": "out_of_scope"}},
            {"file_name": "suppqscqi.xpt", "status": "succeeded", "outcome": "fail",
             "finding_count": 1, "findings": [finding]},
        ]
        record = {"execution": "succeeded",
                  "datasets": [{"file": name} for name in ("ae.xpt", "suppqscqi.xpt")],
                  "result": {"status": "accepted", "sensitivity": "dataset", "reports": reports}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"ae.xpt": [], "suppqscqi.xpt": []})["status"]

        self.assertEqual(check(), "matches")
        finding["values"]["dataset_name"]["source_input_index"] = 0
        self.assertEqual(check(), "different")
        validation[2]["F"] = "SUPPQS"
        self.assertEqual(check(), "pending")

    def test_study_missing_trial_design_uses_ig_ordinal_not_annotation_order(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Study",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Operations": [
                {"operator": "standard_domains", "domain_class": "TRIAL DESIGN", "id": "$standard"},
                {"operator": "dataset_names", "id": "$submitted"},
                {"operator": "minus", "name": "$standard", "subtract": "$submitted",
                 "case_sensitive": False, "id": "$missing"},
            ],
            "Check": {"all": [{"name": "$missing", "operator": "non_empty"}]},
            "Outcome": {"Message": "Missing trial design dataset.", "Output Variables": ["$missing"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "ts.xpt"}}, "ts.xpt": {},
                  "Library": {1: {"A": "Product", "B": "Version"}, 2: {"A": "sdtmig", "B": "3.4"}}}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "ts.xpt", "Dataset", "N/A", "$missing", '"TV", "TA"'))),
        }
        finding = {
            "message": "Missing trial design dataset.",
            "reason": {"code": "missing_trial_design_datasets", "domains": ["TA", "TV"]},
            "values": {"$missing": {"value": ["TA", "TV"], "source_input_index": None}},
        }
        result = {"sensitivity": "study", "status": "accepted", "diagnostic": None, "reports": [],
                  "study": {"status": "succeeded", "outcome": "fail", "diagnostic": None, "finding": finding}}

        with TemporaryDirectory() as directory:
            path = Path(directory) / "sdtmig-3-4.json"
            path.write_text('{"classes":[{"name":"Trial Design","datasets":'
                            '[{"name":"TV","ordinal":"3"},{"name":"TS","ordinal":"2"},'
                            '{"name":"TA","ordinal":"1"}]}]}', encoding="utf-8")
            record = {"execution": "succeeded", "result": result,
                      "datasets": [{"file": "ts.xpt"}],
                      "references": [{"id": "sdtmig-3-4", "files": [str(path)]}]}

            def check():
                return assess_strict(record, "negative", rule, sheets, validation=validation,
                                     row_maps={"ts.xpt": []})["status"]

            self.assertEqual(check(), "matches")
            finding["reason"]["domains"].reverse()
            self.assertEqual(check(), "different")
            validation[2]["F"] = '"TV", "TS"'
            self.assertEqual(check(), "pending")

    def test_study_duplicate_extended_terms_matches_synonym_evidence(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Study",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Operations": [{"id": "$duplicate_extended_terms", "operator": "define_extended_terms_in_ct"}],
            "Check": {"all": [{"name": "$duplicate_extended_terms", "operator": "non_empty"}]},
            "Outcome": {"Message": "Duplicate extended term.", "Output Variables": ["$duplicate_extended_terms"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}}, "dm.xpt": {}}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "dm.xpt", "Variable", "N/A", "$duplicate_extended_terms",
                                  '["Nervous System Test (C116103): ATNR"]'))),
        }
        terms = ["Nervous System Test (C116103): ATNR"]
        finding = {
            "message": "Duplicate extended term.",
            "reason": {"code": "duplicate_extended_terms", "terms": terms},
            "values": {"$duplicate_extended_terms": {"value": terms, "source_input_index": None}},
        }
        result = {"sensitivity": "study", "status": "accepted", "diagnostic": None, "reports": [],
                  "study": {"status": "succeeded", "outcome": "fail", "diagnostic": None, "finding": finding}}

        with TemporaryDirectory() as directory:
            define = Path(directory) / "define.xml"
            define.write_text(
                '<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" '
                'xmlns:def="http://www.cdisc.org/ns/def/v2.1"><Study><MetaDataVersion>'
                '<CodeList OID="CL.NVTEST" Name="Nervous System Test" DataType="text">'
                '<EnumeratedItem CodedValue="ATNR" def:ExtendedValue="Yes"/>'
                '<EnumeratedItem CodedValue="NOPE" def:ExtendedValue="Yes"/>'
                '<EnumeratedItem CodedValue="STANDARD"/>'
                '<Alias Context="nci:ExtCodeID" Name="C116103"/>'
                '</CodeList></MetaDataVersion></Study></ODM>', encoding="utf-8",
            )
            ct = Path(directory) / "sdtmct-2024-09-27.json"
            ct.write_text(json.dumps({"codelists": [{
                "conceptId": "C116103", "submissionValue": "NVTEST",
                "terms": [{"conceptId": "C1", "submissionValue": "Asymmetric Tonic Neck Reflex",
                           "synonyms": ["Asymmetric Tonic Neck Reflex", "ATNR"]}],
            }]}), encoding="utf-8")
            record = {"execution": "succeeded", "result": result,
                      "datasets": [{"file": "dm.xpt"}],
                      "references": [{"id": "define", "files": [str(define)]},
                                     {"id": "sdtmct-2024-09-27", "files": [str(ct)]}]}

            def check():
                return assess_strict(record, "negative", rule, sheets, validation=validation,
                                     row_maps={"dm.xpt": []})["status"]

            self.assertEqual(check(), "matches")
            finding["reason"]["terms"] = []
            finding["values"]["$duplicate_extended_terms"]["value"] = []
            self.assertEqual(check(), "different")
            finding["reason"]["terms"] = terms
            finding["values"]["$duplicate_extended_terms"]["value"] = terms
            validation[2]["F"] = '["Nervous System Test (C116103): NOPE"]'
            self.assertEqual(check(), "pending")

    def test_join_with_distinct_keeps_each_failing_pair_and_its_right_row(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["DM"]}},
            "Match Datasets": [{"Name": "TS", "Keys": ["STUDYID"]}],
            "Operations": [{"domain": "EX", "id": "$ex", "name": "USUBJID", "operator": "distinct"}],
            "Check": {"all": [
                {"name": "TSVAL", "operator": "equal_to", "value": "Y", "value_is_literal": True},
                {"name": "USUBJID", "operator": "is_not_contained_by", "value": "$ex"},
            ]},
            "Outcome": {"Output Variables": ["USUBJID", "TSVAL"]},
        }

        def sheet(column_names, rows):
            cols = "AB"[:len(column_names)]
            return {1: dict(zip(cols, column_names)), 2: {}, 3: dict.fromkeys(cols, "Char"),
                    **{i: dict(zip(cols, row)) for i, row in enumerate(rows, 5)}}

        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}, 3: {"A": "ts.xpt"}, 4: {"A": "ex.xpt"}},
            "dm.xpt": sheet(["STUDYID", "USUBJID"], [("S", "01"), ("S", "02")]),
            "ts.xpt": sheet(["STUDYID", "TSVAL"], [("S", "Y"), ("S", "N"), ("S", "Y")]),
            "ex.xpt": sheet(["USUBJID"], [("02",)]),
        }
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "dm.xpt", "Record", 5, "USUBJID", "01"))),
        }
        findings = [{"row_number": 1, "values": {"USUBJID": "01", "TSVAL": "Y"}} for _ in range(2)]
        report = {"file_name": "dm.xpt", "status": "succeeded", "outcome": "fail",
                  "finding_count": 2, "findings": findings}
        reports = [report, *[
            {"file_name": name, "status": "succeeded", "outcome": "skip", "finding_count": None,
             "findings": [], "diagnostic": {"code": "out_of_scope"}} for name in ("ts.xpt", "ex.xpt")
        ]]
        record = {"execution": "succeeded", "datasets": [
            {"file": f"{domain.lower()}.xpt", "domain": domain} for domain in ("DM", "TS", "EX")
        ], "result": {"status": "accepted", "sensitivity": "record", "reports": reports},
            "match_origins": [[0, 0, 1, 1], [0, 1, 1, 3]]}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"dm.xpt": [5, 6], "ts.xpt": [5, 6, 7], "ex.xpt": [5]})["status"]

        self.assertEqual(check(), "matches")
        rule["Operations"].append(
            {"domain": "TS", "id": "$ts", "name": "TSVAL", "operator": "distinct"},
        )
        rule["Check"]["all"].extend([
            {"name": "TS.TSVAL", "operator": "is_contained_by", "value": "$ts"},
            {"name": "USUBJID", "operator": "not_equal_to", "value": "TS.TSVAL"},
        ])
        validation[3] = dict(zip("ABCDEF", (1, "ts.xpt", "Record", 5, "TS.TSVAL", "Y")))
        self.assertEqual(check(), "matches")
        validation[3]["D"] = 6
        self.assertEqual(check(), "pending")
        validation[3]["D"] = 5
        self.assertEqual(check(), "matches")
        record["match_origins"][1][-1] = 1
        self.assertEqual(check(), "different")
        record["match_origins"].pop()
        findings.pop()
        report["finding_count"] = 1
        self.assertEqual(check(), "different")

    def test_joined_check_evaluates_date_and_qualified_right_cells_independently(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["SV"]}},
            "Match Datasets": [{"Name": "SE", "Keys": ["USUBJID"]}],
            "Check": {"all": [
                {"name": "SESTDTC", "operator": "date_less_than_or_equal_to", "value": "SVSTDTC"},
                {"name": "SVSTDTC", "operator": "date_less_than_or_equal_to", "value": "SEENDTC"},
                {"name": "EPOCH", "operator": "not_equal_to", "value": "SE.EPOCH"},
            ]},
            "Outcome": {"Output Variables": ["SVSTDTC", "SESTDTC", "SEENDTC", "EPOCH", "SE.EPOCH"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "sv.xpt"}, 3: {"A": "se.xpt"}},
            "sv.xpt": {
                1: {"A": "USUBJID", "B": "SVSTDTC", "C": "EPOCH"}, 2: {},
                3: {"A": "Char", "B": "Char", "C": "Char"},
                5: {"A": "S1", "B": "2024-01-10", "C": "SCREENING"},
            },
            "se.xpt": {
                1: {"A": "USUBJID", "B": "SESTDTC", "C": "SEENDTC", "D": "EPOCH"}, 2: {},
                3: {"A": "Char", "B": "Char", "C": "Char", "D": "Char"},
                5: {"A": "S1", "B": "2024-01-10T00:00", "C": "2024-01-20", "D": "TREATMENT"},
            },
        }
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "sv.xpt", "Record", 5, "SVSTDTC", "2024-01-10"))),
            3: dict(zip("ABCDEF", (1, "sv.xpt", "Record", 5, "EPOCH", "SCREENING"))),
            4: dict(zip("ABCDEF", (1, "se.xpt", "Record", 5, "SESTDTC", "2024-01-10T00:00"))),
            5: dict(zip("ABCDEF", (1, "se.xpt", "Record", 5, "SEENDTC", "2024-01-20"))),
            6: dict(zip("ABCDEF", (1, "se.xpt", "Record", 5, "SE.EPOCH", "TREATMENT"))),
        }
        outputs = {
            "SVSTDTC": "2024-01-10", "SESTDTC": "2024-01-10T00:00",
            "SEENDTC": "2024-01-20", "EPOCH": "SCREENING", "SE.EPOCH": "TREATMENT",
        }
        report = {"file_name": "sv.xpt", "status": "succeeded", "outcome": "fail",
                  "finding_count": 1, "findings": [{"row_number": 1, "values": outputs}]}
        record = {
            "execution": "succeeded",
            "datasets": [{"file": "sv.xpt", "domain": "SV"}, {"file": "se.xpt", "domain": "SE"}],
            "result": {"status": "accepted", "sensitivity": "record", "reports": [
                report,
                {"file_name": "se.xpt", "status": "succeeded", "outcome": "skip",
                 "finding_count": None, "findings": [], "diagnostic": {"code": "out_of_scope"}},
            ]},
            "match_origins": [[0, 0, 1, 1]],
        }

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"sv.xpt": [5], "se.xpt": [5]})["status"]

        self.assertEqual(check(), "matches")
        validation[4]["D"] = 6
        self.assertEqual(check(), "pending")
        validation[4]["D"] = 5
        outputs["SE.EPOCH"] = "SCREENING"
        self.assertEqual(check(), "different")
        outputs["SE.EPOCH"] = "TREATMENT"
        record["match_origins"][0][-1] = 2
        self.assertEqual(check(), "different")

    def test_joined_dy_evaluates_the_pair_reference_date_independently(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["CM"]}},
            "Match Datasets": [{"Name": "DM", "Keys": ["USUBJID"]}],
            "Operations": [{"id": "$day", "operator": "dy", "name": "--STDTC"}],
            "Check": {"all": [
                {"name": "--STDTC", "operator": "is_complete_date"},
                {"name": "RFSTDTC", "operator": "is_complete_date"},
                {"name": "--STDY", "operator": "not_equal_to", "value": "$day"},
            ]},
            "Outcome": {"Output Variables": ["--STDY", "--STDTC", "$day", "RFSTDTC"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}, 3: {"A": "cm.xpt"}},
            "dm.xpt": {
                1: {"A": "USUBJID", "B": "RFSTDTC"}, 2: {},
                3: {"A": "Char", "B": "Char"},
                5: {"A": "S1", "B": "2020-01-02"},
            },
            "cm.xpt": {
                1: {"A": "USUBJID", "B": "CMSTDTC", "C": "CMSTDY"}, 2: {},
                3: {"A": "Char", "B": "Char", "C": "Num"},
                5: {"A": "S1", "B": "2020-01-06", "C": 6},
            },
        }
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "cm.xpt", "Record", 5, "CMSTDTC", "2020-01-06"))),
            3: dict(zip("ABCDEF", (1, "cm.xpt", "Record", 5, "CMSTDY", 6))),
            4: dict(zip("ABCDEF", (1, "cm.xpt", "Record", 5, "$day", 5))),
            5: dict(zip("ABCDEF", (1, "dm.xpt", "Record", 5, "RFSTDTC", "2020-01-02"))),
        }
        values = {"CMSTDY": 6, "CMSTDTC": "2020-01-06", "$day": 5, "RFSTDTC": "2020-01-02"}
        record = {
            "execution": "succeeded",
            "datasets": [{"file": "dm.xpt", "domain": "DM"}, {"file": "cm.xpt", "domain": "CM"}],
            "result": {"status": "accepted", "sensitivity": "record", "reports": [
                {"file_name": "dm.xpt", "status": "succeeded", "outcome": "skip",
                 "finding_count": None, "findings": [], "diagnostic": {"code": "out_of_scope"}},
                {"file_name": "cm.xpt", "status": "succeeded", "outcome": "fail",
                 "finding_count": 1, "findings": [{"row_number": 1, "values": values}]},
            ]},
            "match_origins": [[1, 0, 0, 1]],
        }

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"dm.xpt": [5], "cm.xpt": [5]})["status"]

        self.assertEqual(check(), "matches")
        values["$day"] = 4
        self.assertEqual(check(), "different")
        values["$day"] = 5
        validation[5]["D"] = 6
        self.assertEqual(check(), "pending")

    def test_joined_dy_distinguishes_right_notes_when_the_match_table_is_in_scope(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Match Datasets": [{"Name": "DM", "Keys": ["USUBJID"]}],
            "Operations": [{"id": "$day", "operator": "dy", "name": "--STDTC"}],
            "Check": {"all": [
                {"name": "--STDTC", "operator": "is_complete_date"},
                {"name": "RFSTDTC", "operator": "is_complete_date"},
                {"name": "--STDY", "operator": "not_equal_to", "value": "$day"},
            ]},
            "Outcome": {"Output Variables": ["--STDY", "--STDTC", "$day", "RFSTDTC"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}, 3: {"A": "cm.xpt"}},
            "dm.xpt": {
                1: {"A": "USUBJID", "B": "RFSTDTC", "C": "DMSTDTC", "D": "DMSTDY"}, 2: {},
                3: {"A": "Char", "B": "Char", "C": "Char", "D": "Num"},
                5: {"A": "S1", "B": "2020-01-02", "C": "2020-01-02", "D": 1},
            },
            "cm.xpt": {
                1: {"A": "USUBJID", "B": "CMSTDTC", "C": "CMSTDY"}, 2: {},
                3: {"A": "Char", "B": "Char", "C": "Num"},
                5: {"A": "S1", "B": "2020-01-06", "C": 6},
            },
        }
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "cm.xpt", "Record", 5, "CMSTDTC", "2020-01-06"))),
            3: dict(zip("ABCDEF", (1, "cm.xpt", "Record", 5, "CMSTDY", 6))),
            4: dict(zip("ABCDEF", (1, "cm.xpt", "Record", 5, "$day", 5))),
            5: dict(zip("ABCDEF", (1, "dm.xpt", "Record", 5, "RFSTDTC", "2020-01-02"))),
        }
        values = {"CMSTDY": 6, "CMSTDTC": "2020-01-06", "$day": 5, "RFSTDTC": "2020-01-02"}
        record = {
            "execution": "succeeded",
            "datasets": [{"file": "dm.xpt", "domain": "DM"}, {"file": "cm.xpt", "domain": "CM"}],
            "result": {"status": "accepted", "sensitivity": "record", "reports": [
                {"file_name": "dm.xpt", "status": "succeeded", "outcome": "pass",
                 "finding_count": 0, "findings": [], "diagnostic": None},
                {"file_name": "cm.xpt", "status": "succeeded", "outcome": "fail",
                 "finding_count": 1, "findings": [{"row_number": 1, "values": values}]},
            ]},
            "match_origins": [[1, 0, 0, 1]],
        }
        outcome = assess_strict(record, "negative", rule, sheets, validation=validation,
                                row_maps={"dm.xpt": [5], "cm.xpt": [5]})
        self.assertEqual(outcome["status"], "matches")

    def test_joined_annotations_verify_check_cells_when_no_outputs_are_declared(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["CM"]}},
            "Match Datasets": [{"Name": "DM", "Keys": ["USUBJID"]}],
            "Check": {"all": [
                {"name": "--DTC", "operator": "non_empty"},
                {"name": "--DTC", "operator": "is_complete_date"},
                {"name": "RFSTDTC", "operator": "non_empty"},
                {"name": "RFSTDTC", "operator": "is_complete_date"},
                {"name": "--DY", "operator": "empty"},
            ]},
            "Outcome": {"Message": "Study day is missing despite complete dates."},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}, 3: {"A": "cm.xpt"}},
            "dm.xpt": {
                1: {"A": "USUBJID", "B": "RFSTDTC"}, 2: {},
                3: {"A": "Char", "B": "Char"},
                5: {"A": "S1", "B": "2020-01-02"},
            },
            "cm.xpt": {
                1: {"A": "USUBJID", "B": "CMDTC", "C": "CMDY"}, 2: {},
                3: {"A": "Char", "B": "Char", "C": "Num"},
                5: {"A": "S1", "B": "2020-01-06"},
            },
        }
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "cm.xpt", "Record", 5, "CMDTC", "2020-01-06"))),
            3: dict(zip("ABCDEF", (1, "dm.xpt", "Record", 5, "RFSTDTC", "2020-01-02"))),
            4: dict(zip("ABCDEF", (1, "cm.xpt", "Record", 5, "CMDY", ""))),
        }
        record = {
            "execution": "succeeded",
            "datasets": [{"file": "dm.xpt", "domain": "DM"}, {"file": "cm.xpt", "domain": "CM"}],
            "result": {"status": "accepted", "sensitivity": "record", "reports": [
                {"file_name": "dm.xpt", "status": "succeeded", "outcome": "skip",
                 "finding_count": None, "findings": [], "diagnostic": {"code": "out_of_scope"}},
                {"file_name": "cm.xpt", "status": "succeeded", "outcome": "fail",
                 "finding_count": 1, "findings": [{"row_number": 1, "values": {}}]},
            ]},
            "match_origins": [[1, 0, 0, 1]],
        }

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"dm.xpt": [5], "cm.xpt": [5]})["status"]

        self.assertEqual(check(), "matches")
        validation[3]["F"] = "2020-01-03"
        self.assertEqual(check(), "pending")
        validation[3]["F"] = "2020-01-02"
        validation[5] = dict(zip("ABCDEF", (1, "cm.xpt", "Record", 5, "STUDYID", "S1")))
        self.assertEqual(check(), "pending")

    def test_relrec_check_evaluates_idvar_record_links_and_qualified_outputs_independently(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["PP"]}},
            "Match Datasets": [{"Name": "RELREC", "Wildcard": "PC"}],
            "Check": {"all": [
                {"name": "PPCAT", "operator": "non_empty"},
                {"name": "RELREC.PCRFTDTC", "operator": "non_empty"},
                {"name": "PPRFTDTC", "operator": "equal_to", "value": "RELREC.PCRFTDTC"},
                {"name": "PPCAT", "operator": "not_equal_to", "value": "RELREC.PCTEST"},
            ]},
            "Outcome": {"Output Variables": ["PPCAT", "PPRFTDTC", "RELREC.PCRFTDTC", "RELREC.PCTEST"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "pc.xpt"}, 3: {"A": "pp.xpt"}, 4: {"A": "relrec.xpt"}},
            "pc.xpt": {
                1: {"A": "STUDYID", "B": "USUBJID", "C": "PCSEQ", "D": "PCTEST", "E": "PCRFTDTC"}, 2: {},
                3: {"A": "Char", "B": "Char", "C": "Num", "D": "Char", "E": "Char"},
                5: {"A": "S", "B": "S1", "C": 1, "D": "OTHER", "E": "2020-01-01"},
            },
            "pp.xpt": {
                1: {"A": "STUDYID", "B": "USUBJID", "C": "PPSEQ", "D": "PPCAT", "E": "PPRFTDTC"}, 2: {},
                3: {"A": "Char", "B": "Char", "C": "Num", "D": "Char", "E": "Char"},
                5: {"A": "S", "B": "S1", "C": 1, "D": "DRUGX", "E": "2020-01-01"},
            },
            "relrec.xpt": {
                1: {"A": "STUDYID", "B": "USUBJID", "C": "RELID", "D": "RDOMAIN", "E": "IDVAR", "F": "IDVARVAL"}, 2: {},
                3: {"A": "Char", "B": "Char", "C": "Char", "D": "Char", "E": "Char", "F": "Char"},
                5: {"A": "S", "C": "1", "D": "PP", "E": "PPSEQ", "F": "1"},
                6: {"A": "S", "C": "1", "D": "PC", "E": "PCSEQ", "F": "1"},
            },
        }
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "pp.xpt", "Record", 5, "PPCAT", "DRUGX"))),
            3: dict(zip("ABCDEF", (1, "pp.xpt", "Record", 5, "PPRFTDTC", "2020-01-01"))),
            4: dict(zip("ABCDEF", (1, "pp.xpt", "Variable", 5, "RELREC.PCRFTDTC", "2020-01-01"))),
            5: dict(zip("ABCDEF", (1, "pp.xpt", "Variable", 5, "RELREC.PCTEST", "OTHER"))),
        }
        values = {"PPCAT": "DRUGX", "PPRFTDTC": "2020-01-01",
                  "RELREC.PCRFTDTC": "2020-01-01", "RELREC.PCTEST": "OTHER"}
        record = {
            "execution": "succeeded",
            "datasets": [
                {"file": "pc.xpt", "domain": "PC"}, {"file": "pp.xpt", "domain": "PP"},
                {"file": "relrec.xpt", "domain": "RELREC"},
            ],
            "result": {"status": "accepted", "sensitivity": "record", "reports": [
                {"file_name": "pc.xpt", "status": "succeeded", "outcome": "skip",
                 "finding_count": None, "findings": [], "diagnostic": {"code": "out_of_scope"}},
                {"file_name": "pp.xpt", "status": "succeeded", "outcome": "fail",
                 "finding_count": 1, "findings": [{"row_number": 1, "values": values}]},
                {"file_name": "relrec.xpt", "status": "succeeded", "outcome": "skip",
                 "finding_count": None, "findings": [], "diagnostic": {"code": "out_of_scope"}},
            ]},
            "match_origins": [[1, 0, 0, 1]],
        }
        outcome = assess_strict(record, "negative", rule, sheets, validation=validation,
                                row_maps={"pc.xpt": [5], "pp.xpt": [5], "relrec.xpt": [5, 6]})
        self.assertEqual(outcome["status"], "matches")

    def test_record_schema_notes_do_not_replace_the_physical_row_or_its_typed_values(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["AE"]}},
            "Check": {"all": [
                {"name": "AEDECOD", "operator": "not_exists"},
                {"name": "AETERM", "operator": "equal_to", "value": "EVENT", "value_is_literal": True},
            ]},
            "Outcome": {"Output Variables": ["AETERM", "AEDECOD", "AESEQ", "AELOC"]},
        }
        sheet = {1: {"A": "AETERM", "B": "AESEQ", "C": "AELOC"}, 2: {},
                 3: {"A": "Char", "B": "Num", "C": "Char"},
                 5: {"A": "EVENT", "C": ""}, 6: {"A": "OTHER"}}
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "ae.xpt"}}, "ae.xpt": sheet}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "ae.xpt", "Variable", "N/A", "AEDECOD", "[ABSENT]"))),
            3: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 5, "AETERM", "EVENT"))),
            4: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 5, "AESEQ", None))),
            5: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 5, "AELOC", "[ABSENT]"))),
        }
        outputs = {"AETERM": "EVENT", "AEDECOD": "Not in dataset", "AESEQ": None, "AELOC": ""}
        finding = {"row_number": 1, "values": outputs}
        report = {"file_name": "ae.xpt", "status": "succeeded", "outcome": "fail",
                  "finding_count": 1, "findings": [finding]}
        record = {"execution": "succeeded", "datasets": [{"file": "ae.xpt", "domain": "AE"}],
                  "result": {"status": "accepted", "sensitivity": "record", "reports": [report]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"ae.xpt": [5, 6]})["status"]

        self.assertEqual(check(), "matches")
        outputs["AELOC"] = None
        self.assertEqual(check(), "different")
        outputs["AELOC"] = ""
        finding["row_number"] = 2
        self.assertEqual(check(), "different")
        finding["row_number"] = 1
        sheet[5]["C"] = "UPPER"
        self.assertEqual(check(), "pending")
        sheet[5]["C"] = ""
        validation[2]["D"] = 6
        self.assertEqual(check(), "pending")

    def test_record_count_annotation_can_reference_a_source_row_but_not_a_different_group(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["TS"]}},
            "Operations": [{"operator": "record_count", "id": "$count",
                            "group": ["TSGRPID"], "filter": {"TSPARMCD": "STYPE"}}],
            "Check": {"all": [
                {"name": "TSPARMCD", "operator": "equal_to", "value": "TRT", "value_is_literal": True},
                {"name": "$count", "operator": "greater_than_or_equal_to", "value": 1},
                {"name": "TSVAL", "operator": "empty"},
            ]},
            "Outcome": {"Output Variables": ["TSGRPID", "TSPARMCD", "TSVAL", "$count"]},
        }
        sheet = {1: {"A": "TSGRPID", "B": "TSPARMCD", "C": "TSVAL"}, 2: {},
                 3: {"A": "Char", "B": "Char", "C": "Char"},
                 5: {"B": "STYPE"}, 6: {"B": "TRT"}, 7: {"A": "", "B": "STYPE"},
                 8: {"A": "OTHER", "B": "TRT"}}
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "ts.xpt"}}, "ts.xpt": sheet}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "ts.xpt", "Record", 5, "TSPARMCD", "STYPE"))),
            3: dict(zip("ABCDEF", (1, "ts.xpt", "Record", 6, "TSPARMCD", "TRT"))),
        }
        finding = {"row_number": 2, "values": {"TSGRPID": None, "TSPARMCD": "TRT", "TSVAL": None, "$count": 1}}
        report = {"file_name": "ts.xpt", "status": "succeeded", "outcome": "fail",
                  "finding_count": 1, "findings": [finding]}
        record = {"execution": "succeeded", "datasets": [{"file": "ts.xpt", "domain": "TS"}],
                  "result": {"status": "accepted", "sensitivity": "record", "reports": [report]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"ts.xpt": [5, 6, 7, 8]})["status"]

        self.assertEqual(check(), "matches")
        finding["values"]["$count"] = 2
        self.assertEqual(check(), "different")
        finding["values"]["$count"] = 1
        validation[2]["D"] = 7
        self.assertEqual(check(), "pending")

    def test_positive_record_outcome_independently_expects_row_skip(self):
        base_rule = {
            "Rule Type": "Record Data",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [{"name": "--DOSE", "operator": "non_empty"}]},
            "Outcome": {"Output Variables": ["--DOSE"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "ec.xpt"}},
            "ec.xpt": {1: {"A": "STUDYID"}, 2: {}, 3: {"A": "Char"}, 5: {"A": "S"}},
        }
        for sensitivity in ("Record", "Dataset"):
            with self.subTest(sensitivity=sensitivity):
                rule = {**base_rule, "Sensitivity": sensitivity}
                report = {"file_name": "ec.xpt", "status": "succeeded", "outcome": "skip",
                          "finding_count": None, "findings": [],
                          "diagnostic": {"code": "row_skipped"}}
                record = {"execution": "succeeded", "datasets": [{"file": "ec.xpt", "domain": "EC"}],
                          "result": {"status": "accepted", "sensitivity": sensitivity.lower(),
                                     "reports": [report]}}

                def check():
                    return assess_strict(record, "positive", rule, sheets, validation={},
                                         row_maps={"ec.xpt": [5]})["status"]

                self.assertEqual(check(), "matches")
                report["outcome"] = "pass"
                report["finding_count"] = 0
                report["diagnostic"] = None
                self.assertEqual(check(), "different")

    def test_domain_presence_variable_exists_projects_the_boolean_and_missing_domain(self):
        rule = {
            "Rule Type": "Domain Presence Check", "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Operations": [{"id": "$MIDS_VARIABLE_PRESENT", "name": "MIDS",
                            "operator": "variable_exists"}],
            "Check": {"all": [
                {"name": "$MIDS_VARIABLE_PRESENT", "operator": "equal_to", "value": True},
                {"name": "TM", "operator": "not_exists"},
            ]},
            "Outcome": {"Output Variables": ["$MIDS_VARIABLE_PRESENT", "TM"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "mh.xpt"}},
            "mh.xpt": {1: {"A": "STUDYID", "B": "MIDS"}, 2: {},
                       3: {"A": "Char", "B": "Char"}, 5: {"A": "S", "B": "X"}},
        }
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "mh.xpt", "Variable", 1, "$MIDS_VARIABLE_PRESENT", "true"))),
            3: dict(zip("ABCDEF", (1, "mh.xpt", "Dataset", 1, "TM", "[ABSENT]"))),
        }
        finding = {"failing_row_numbers": [], "values": {
            "$MIDS_VARIABLE_PRESENT": {"value": True, "source_input_index": 0},
            "TM": {"value": None, "source_input_index": None},
        }}
        report = {"file_name": "mh.xpt", "status": "succeeded", "outcome": "fail",
                  "finding_count": 1, "findings": [finding]}
        record = {"execution": "succeeded", "datasets": [{"file": "mh.xpt", "domain": "MH"}],
                  "result": {"status": "accepted", "sensitivity": "dataset", "reports": [report]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"mh.xpt": [5]})["status"]

        self.assertEqual(check(), "matches")
        finding["values"]["$MIDS_VARIABLE_PRESENT"]["value"] = False
        self.assertEqual(check(), "different")
        finding["values"]["$MIDS_VARIABLE_PRESENT"]["value"] = True
        sheets["mh.xpt"][1].pop("B")
        self.assertEqual(check(), "pending")

    def test_dataset_schema_finding_requires_every_contribution_from_the_original_table(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["AE"]}},
            "Check": {"all": [{"name": "--TERM", "operator": "exists"},
                              {"name": "--DECOD", "operator": "not_exists"}]},
            "Outcome": {"Output Variables": ["--TERM", "--DECOD"]},
        }
        sheet = {1: {"A": "AETERM"}, 2: {}, 3: {"A": "Char"},
                 5: {"A": "X,Y"}, 6: {"A": "X,Y"}, 7: {"A": "Z"}}
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "ae.xpt"}}, "ae.xpt": sheet}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "ae.xpt", "Variable", 1, "AEDECOD", "[ABSENT]"))),
        }
        values = {
            "AETERM": {"value": r"X\,Y, Z", "contributions": [
                {"value": "X,Y", "row_numbers": [1, 2]}, {"value": "Z", "row_numbers": [3]},
            ]},
            "AEDECOD": {"value": "Not in dataset", "contributions": [
                {"value": "Not in dataset", "row_numbers": []},
            ]},
        }
        finding = {"failing_row_numbers": [], "values": values}
        report = {"file_name": "ae.xpt", "status": "succeeded", "outcome": "fail",
                  "finding_count": 1, "findings": [finding]}
        record = {"execution": "succeeded", "datasets": [{"file": "ae.xpt", "domain": "AE"}],
                  "result": {"status": "accepted", "sensitivity": "dataset", "reports": [report]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"ae.xpt": [5, 6, 7]})["status"]

        self.assertEqual(check(), "matches")
        values["AETERM"]["contributions"][0]["row_numbers"] = [1]
        self.assertEqual(check(), "different")
        values["AETERM"]["contributions"][0]["row_numbers"] = [1, 2]
        finding["failing_row_numbers"] = [1]
        self.assertEqual(check(), "different")

    def test_group_membership_checks_all_matching_source_rows_in_the_annotated_group(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Group",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["AE"]}},
            "Check": {"all": [{"name": "AETERM", "operator": "is_contained_by_case_insensitive",
                              "value_is_literal": True, "value": ["EVENT"]}]},
            "Grouping_Variables": ["USUBJID"], "Outcome": {"Output Variables": ["AETERM"]},
        }
        sheet = {1: {"A": "AETERM", "B": "USUBJID"}, 2: {}, 3: {"A": "Char", "B": "Char"},
                 5: {"A": "EVENT", "B": "S1"}, 6: {"A": "event", "B": "S1"},
                 7: {"A": "OTHER", "B": "S1"}}
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "ae.xpt"}}, "ae.xpt": sheet}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 5, "AETERM", "EVENT"))),
        }
        group = {"key": {"USUBJID": "S1"}, "contributors": [
            {"row_number": 1, "values": {"AETERM": "EVENT"}},
            {"row_number": 2, "values": {"AETERM": "event"}},
        ]}
        report = {"file_name": "ae.xpt", "status": "succeeded", "outcome": "fail",
                  "finding_count": 1, "findings": [group]}
        record = {"execution": "succeeded", "datasets": [{"file": "ae.xpt", "domain": "AE"}],
                  "result": {"status": "accepted", "sensitivity": "group", "reports": [report]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"ae.xpt": [5, 6, 7]})["status"]

        self.assertEqual(check(), "matches")
        group["contributors"][1] = {"row_number": 3, "values": {"AETERM": "OTHER"}}
        self.assertEqual(check(), "different")

    def test_supp_pivot_projects_record_linked_qualifier_on_parent_rows(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["EVENTS"]}, "Domains": {"Include": ["AE"]}},
            "Match Datasets": [{"Name": "SUPPAE", "Keys": ["USUBJID"]}],
            "Check": {"all": [
                {"any": [
                    {"name": "AESMIE", "operator": "not_equal_to", "value": "Y", "value_is_literal": True},
                    {"name": "AESMIE", "operator": "not_exists"},
                ]},
                {"name": "AESOSP", "operator": "non_empty"},
            ]},
            "Outcome": {"Output Variables": ["AESOSP", "AETERM", "AESMIE"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "ae.xpt"}, 3: {"A": "suppae.xpt"}},
            "ae.xpt": {
                1: {"A": "STUDYID", "B": "DOMAIN", "C": "USUBJID", "D": "AESEQ", "E": "AETERM", "F": "AESMIE"},
                2: {}, 3: {"A": "Char", "B": "Char", "C": "Char", "D": "Num", "E": "Char", "F": "Char"},
                5: {"A": "S", "B": "AE", "C": "01", "D": Decimal(1), "E": "EVENT"},
                6: {"A": "S", "B": "AE", "C": "01", "D": Decimal(2), "E": "OTHER", "F": "N"},
            },
            "suppae.xpt": {
                1: {"A": "STUDYID", "B": "RDOMAIN", "C": "USUBJID", "D": "IDVAR", "E": "IDVARVAL", "F": "QNAM", "G": "QVAL"},
                2: {}, 3: dict.fromkeys("ABCDEFG", "Char"),
                5: {"A": "S", "B": "AE", "C": "01", "D": "AESEQ", "E": Decimal(1), "F": "AETRTEM", "G": "Y"},
                6: {"A": "S", "B": "AE", "C": "01", "D": "AESEQ", "E": "01.0", "F": "AESOSP", "G": "SPONTANEOUS"},
                7: {"A": "S", "B": "AE", "C": "01", "D": "AESEQ", "E": Decimal(2), "F": "AEDICTV", "G": "MEDDRA"},
            },
        }
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 5, "AETERM", "EVENT"))),
            3: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 5, "AESMIE", None))),
            4: dict(zip("ABCDEF", (1, "suppae.xpt", "Record", 6, "AESOSP", None))),
        }
        values = {"AESOSP": "SPONTANEOUS", "AETERM": "EVENT", "AESMIE": None}
        report = {"file_name": "ae.xpt", "status": "succeeded", "outcome": "fail",
                  "finding_count": 1, "findings": [{"row_number": 1, "values": values}]}
        record = {
            "execution": "succeeded",
            "datasets": [
                {"file": "ae.xpt", "domain": "AE", "class": "EVENTS"},
                {"file": "suppae.xpt", "domain": "SUPPAE", "class": "RELATIONSHIP",
                 "derived_attributes": {"dataset_kind": {"value": "supplemental"},
                                        "parent_domain": {"value": "AE"}}},
            ],
            "result": {"status": "accepted", "sensitivity": "record", "reports": [
                report,
                {"file_name": "suppae.xpt", "status": "succeeded", "outcome": "skip",
                 "finding_count": None, "findings": [], "diagnostic": {"code": "out_of_scope"}},
            ]},
        }
        rows = {"ae.xpt": [5, 6], "suppae.xpt": [5, 6, 7]}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps=rows)["status"]

        self.assertEqual(check(), "matches")
        validation[4]["D"] = 7
        self.assertEqual(check(), "pending")
        validation[4]["D"] = 6
        values["AESOSP"] = "WRONG"
        self.assertEqual(check(), "different")
        values["AESOSP"] = "SPONTANEOUS"
        record["match_origins"] = [[0, 0, 1, 2]]
        self.assertEqual(check(), "different")

    def test_supp_pivot_undeclared_qualifier_is_definitively_absent(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["EVENTS"]}, "Domains": {"Include": ["AE"]}},
            "Match Datasets": [{"Name": "SUPPAE", "Keys": ["USUBJID"]}],
            "Check": {"all": [
                {"name": "AETERM", "operator": "non_empty"},
                {"any": [
                    {"name": "AETRTEM", "operator": "not_exists"},
                    {"name": "AETRTEM", "operator": "empty"},
                ]},
            ]},
            "Outcome": {"Output Variables": ["AETERM", "AETRTEM"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "ae.xpt"}, 3: {"A": "suppae.xpt"}},
            "ae.xpt": {
                1: {"A": "STUDYID", "B": "DOMAIN", "C": "USUBJID", "D": "AESEQ", "E": "AETERM"},
                2: {}, 3: {"A": "Char", "B": "Char", "C": "Char", "D": "Num", "E": "Char"},
                5: {"A": "S", "B": "AE", "C": "01", "D": Decimal(1), "E": "EVENT"},
            },
            "suppae.xpt": {
                1: {"A": "STUDYID", "B": "RDOMAIN", "C": "USUBJID", "D": "IDVAR", "E": "IDVARVAL", "F": "QNAM", "G": "QVAL"},
                2: {}, 3: dict.fromkeys("ABCDEFG", "Char"),
                5: {"A": "S", "B": "AE", "C": "01", "D": "AESEQ", "E": Decimal(1), "F": "AESOSP", "G": "SPONTANEOUS"},
            },
        }
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 5, "AETERM", "EVENT"))),
            3: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 5, "AETRTEM", "[ABSENT]"))),
        }
        values = {"AETERM": "EVENT", "AETRTEM": "Not in dataset"}
        report = {"file_name": "ae.xpt", "status": "succeeded", "outcome": "fail",
                  "finding_count": 1, "findings": [{"row_number": 1, "values": values}]}
        record = {
            "execution": "succeeded",
            "datasets": [
                {"file": "ae.xpt", "domain": "AE", "class": "EVENTS"},
                {"file": "suppae.xpt", "domain": "SUPPAE", "class": "RELATIONSHIP",
                 "derived_attributes": {"dataset_kind": {"value": "supplemental"},
                                        "parent_domain": {"value": "AE"}}},
            ],
            "result": {"status": "accepted", "sensitivity": "record", "reports": [
                report,
                {"file_name": "suppae.xpt", "status": "succeeded", "outcome": "skip",
                 "finding_count": None, "findings": [], "diagnostic": {"code": "out_of_scope"}},
            ]},
        }

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"ae.xpt": [5], "suppae.xpt": [5]})["status"]

        self.assertEqual(check(), "matches")
        values["AETRTEM"] = None
        self.assertEqual(check(), "different")
        values["AETRTEM"] = "Not in dataset"
        validation[3]["F"] = "Y"
        self.assertEqual(check(), "pending")

    def test_supp_pivot_enumerated_series_consumes_linked_qualifier_members(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["SPECIAL PURPOSE"]}, "Domains": {"Include": ["DM"]}},
            "Match Datasets": [{"Name": "SUPPDM", "Keys": ["USUBJID"]}],
            "Check": {"all": [
                {"name": "CRACE", "operator": "equal_to_case_insensitive", "value": "Haitian", "value_is_literal": True},
                {"any": [
                    {"all": [
                        {"name": "RACE", "operator": "not_equal_to", "value": "BLACK OR AFRICAN AMERICAN", "value_is_literal": True},
                        {"name": "RACE", "operator": "not_equal_to", "value": "MULTIPLE", "value_is_literal": True},
                    ]},
                    {"all": [
                        {"name": "RACE", "operator": "equal_to", "value": "MULTIPLE", "value_is_literal": True},
                        {"name": "RACE", "operator": "not_in_enumerated_columns", "value": "BLACK OR AFRICAN AMERICAN", "value_is_literal": True},
                    ]},
                ]},
            ]},
            "Outcome": {"Output Variables": ["CRACE", "RACE"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}, 3: {"A": "suppdm.xpt"}},
            "dm.xpt": {
                1: {"A": "STUDYID", "B": "DOMAIN", "C": "USUBJID", "D": "RACE"},
                2: {}, 3: dict.fromkeys("ABCD", "Char"),
                5: {"A": "S", "B": "DM", "C": "01", "D": "MULTIPLE"},
                6: {"A": "S", "B": "DM", "C": "02", "D": "WHITE"},
            },
            "suppdm.xpt": {
                1: {"A": "STUDYID", "B": "RDOMAIN", "C": "USUBJID", "D": "IDVAR", "E": "IDVARVAL", "F": "QNAM", "G": "QVAL"},
                2: {}, 3: dict.fromkeys("ABCDEFG", "Char"),
                5: {"A": "S", "B": "DM", "C": "01", "F": "CRACE", "G": "Haitian"},
                6: {"A": "S", "B": "DM", "C": "01", "F": "RACE2", "G": "BLACK OR AFRICAN AMERICAN"},
                7: {"A": "S", "B": "DM", "C": "02", "F": "CRACE", "G": "Haitian"},
            },
        }
        values = {"CRACE": "Haitian", "RACE": "WHITE"}
        report = {"file_name": "dm.xpt", "status": "succeeded", "outcome": "fail",
                  "finding_count": 1, "findings": [{"row_number": 2, "values": values}]}
        record = {
            "execution": "succeeded",
            "datasets": [
                {"file": "dm.xpt", "domain": "DM", "class": "SPECIAL PURPOSE"},
                {"file": "suppdm.xpt", "domain": "SUPPDM", "class": "RELATIONSHIP",
                 "derived_attributes": {"dataset_kind": {"value": "supplemental"},
                                        "parent_domain": {"value": "DM"}}},
            ],
            "result": {"status": "accepted", "sensitivity": "record", "reports": [
                {"file_name": "suppdm.xpt", "status": "succeeded", "outcome": "skip",
                 "finding_count": None, "findings": [], "diagnostic": {"code": "out_of_scope"}},
                report,
            ]},
        }

        def check():
            return assess_strict(record, "negative", rule, sheets,
                                 row_maps={"dm.xpt": [5, 6], "suppdm.xpt": [5, 6, 7]})["status"]

        self.assertEqual(check(), "matches")
        values["CRACE"] = None
        self.assertEqual(check(), "different")

    def test_negative_join_checks_the_unique_source_row_even_when_output_is_identical(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["AE"]}},
            "Match Datasets": [{"Name": "DM", "Keys": ["USUBJID"]}],
            "Outcome": {"Output Variables": ["AETERM", "DTHFL"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "ae.xpt"}, 3: {"A": "dm.xpt"}},
            "ae.xpt": {1: {"A": "USUBJID", "B": "AETERM"}, 2: {}, 3: {"A": "Char", "B": "Char"},
                       5: {"A": "S1", "B": "EVENT"}},
            "dm.xpt": {1: {"A": "USUBJID", "B": "DTHFL"}, 2: {}, 3: {"A": "Char", "B": "Char"},
                       5: {"A": "S2", "B": "Y"}, 6: {"A": "S1", "B": "Y"}},
        }
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 5, "AETERM", "EVENT"))),
            3: dict(zip("ABCDEF", (1, "dm.xpt", "Record", 6, "DTHFL", "Y"))),
        }
        result = {"sensitivity": "record", "status": "accepted", "reports": [
            {"file_name": "ae.xpt", "status": "succeeded", "outcome": "fail", "finding_count": 1,
             "findings": [{"row_number": 1, "values": {"AETERM": "EVENT", "DTHFL": "Y"}}]},
            {"file_name": "dm.xpt", "status": "succeeded", "outcome": "skip", "finding_count": None,
             "findings": [], "diagnostic": {"code": "out_of_scope"}},
        ]}
        observed = {"execution": "succeeded", "result": result, "match_origins": [[0, 0, 1, 2]],
                    "datasets": [{"file": "ae.xpt", "domain": "AE"}, {"file": "dm.xpt", "domain": "DM"}]}

        def check():
            return assess_strict(observed, "negative", rule, sheets, validation=validation,
                                 row_maps={"ae.xpt": [5], "dm.xpt": [5, 6]})["status"]

        self.assertEqual(check(), "matches")
        observed["match_origins"][0][-1] = 1
        self.assertEqual(check(), "different")
        observed["match_origins"][0][-1] = 2
        sheets["dm.xpt"][5]["A"] = "S1"
        self.assertEqual(check(), "pending")

    def test_positive_submission_report_requires_the_declared_report_and_reference(self):
        rule = {
            "Rule Type": "Domain Presence Check against Define XML", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "ae.xpt"}}, "ae.xpt": {}}
        result = {"status": "accepted", "sensitivity": "record", "reports": [], "diagnostic": None,
                  "define_presence": {"status": "succeeded", "outcome": "pass", "diagnostic": None,
                                      "finding_count": 0, "findings": []}}
        record = {"execution": "succeeded", "datasets": [{"file": "ae.xpt"}],
                  "references": [{"id": "define"}], "result": result}
        self.assertEqual(assess_strict(record, "positive", rule, sheets)["status"], "matches")
        self.assertEqual(assess_strict({**record, "references": []}, "positive", rule, sheets)["status"],
                         "pending")
        for key in ("study", None):
            observed = deepcopy(record)
            report = observed["result"].pop("define_presence")
            if key:
                observed["result"][key] = report
            self.assertEqual(assess_strict(observed, "positive", rule, sheets)["status"], "different")

    def test_negative_checks_all_declared_typed_outputs(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["AE"]}},
            "Outcome": {"Output Variables": ["--TERM", "AESTDTC", "AESEQ"]},
        }
        sheet = {
            1: {"A": "AETERM", "B": "AESTDTC", "C": "AESEQ"},
            2: {}, 3: {"A": "Char", "B": "Char", "C": "Num"}, 4: {},
            5: {"A": "HEADACHE", "C": 1},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "ae.xpt"}}, "ae.xpt": sheet}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDE", (1, "ae.xpt", "Record", 5, "AESTDTC"))),
        }
        values = {"AETERM": "HEADACHE", "AESTDTC": None, "AESEQ": 1}
        result = {"sensitivity": "record", "status": "accepted", "reports": [{
            "file_name": "ae.xpt", "status": "succeeded", "outcome": "fail",
            "finding_count": 1, "findings": [{"row_number": 1, "values": values}],
        }]}
        observed = {"execution": "succeeded", "datasets": [{"file": "ae.xpt", "domain": "AE"}],
                    "result": result}

        def check():
            return assess_strict(observed, "negative", rule, sheets,
                                 validation=validation, row_maps={"ae.xpt": [5]})["status"]

        self.assertEqual(check(), "matches")
        rule["Check"] = {"all": [{"name": "AETERM", "operator": "equal_to",
                                 "value": "OTHER", "value_is_literal": True}]}
        self.assertEqual(check(), "pending")
        rule["Check"]["all"][0]["value"] = "HEADACHE"
        self.assertEqual(check(), "matches")
        rule.pop("Check")
        for key, value in (("AETERM", "WRONG"), ("AESTDTC", ""), ("AESEQ", 1.0), ("EXTRA", 1)):
            before = values.copy()
            values[key] = value
            self.assertEqual(check(), "different")
            values.clear()
            values.update(before)
        values.pop("AETERM")
        self.assertEqual(check(), "different")
        values["AETERM"] = "HEADACHE"
        sheet[1].pop("B")
        validation[2]["F"] = "[ABSENT]"
        values["AESTDTC"] = "Not in dataset"
        # Missing outputs are schema evidence whether or not the Check
        # guards them; the annotation verifies the same sentinel.
        self.assertEqual(check(), "matches")
        values["AESTDTC"] = None
        self.assertEqual(check(), "different")
        values["AESTDTC"] = "Not in dataset"
        sheet[1]["B"] = "AESTDTC"
        sheet[3]["B"] = "Char"
        sheet[5]["B"] = "present"
        # Once the column physically exists with a value, the absence
        # annotation no longer agrees with the row-space evidence.
        self.assertEqual(check(), "pending")

    def test_positive_needs_exact_outcomes_and_empty_findings(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["FINDINGS"]}, "Domains": {"Include": ["FA"]}},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "fa.xpt"}}, "fa.xpt": {}}
        result = {"sensitivity": "dataset", "status": "accepted", "reports": [{
            "file_name": "fa.xpt", "status": "succeeded", "outcome": "pass",
            "finding_count": 0, "findings": [],
        }]}
        original = {"execution": "succeeded", "datasets": [
            {"file": "fa.xpt", "domain": "FA", "class": "FINDINGS ABOUT"},
        ], "result": result}
        self.assertEqual(assess_strict(original, "positive", rule, sheets)["status"], "matches")
        for field, value in [("outcome", "skip"), ("status", "error"), ("finding_count", 1),
                             ("findings", [{"values": {}}]), ("file_name", "other.xpt")]:
            with self.subTest(field=field):
                observed = deepcopy(original)
                observed["result"]["reports"][0][field] = value
                self.assertEqual(assess_strict(observed, "positive", rule, sheets)["status"], "different")
        for reports in ([], [result["reports"][0]] * 2):
            observed = {**original, "result": {**result, "reports": reports}}
            self.assertEqual(assess_strict(observed, "positive", rule, sheets)["status"], "different")
        wrong_level = {**original, "result": {**result, "sensitivity": "record"}}
        self.assertEqual(assess_strict(wrong_level, "positive", rule, sheets)["status"], "different")

        # The original workbook, not the report or a successful legacy comparison,
        # declares which tables were submitted.
        sheets["Datasets"][3] = {"A": "fa2.xpt"}
        self.assertEqual(assess_strict(original, "positive", rule, sheets)["status"], "pending")
        sheets["Datasets"].pop(3)
        self.assertEqual(assess_strict(original, "negative", rule, sheets)["status"], "pending")
        synthetic = {**original, "references": [{"kind": "synthetic"}]}
        self.assertEqual(assess_strict(synthetic, "positive", rule, sheets)["status"], "pending")
        rule["Scope"]["Domains"]["Exclude"] = ["FA"]
        self.assertEqual(assess_strict(original, "positive", rule, sheets)["status"], "different")

    def test_tig_scope_combines_verified_membership_with_rule_scope(self):
        scope = {
            "Classes": {"Include": ["ALL"]}, "Domains": {"Exclude": ["EX"]},
            "Use Case": "INDH",
        }
        rule = {"Rule Type": "Record Data", "Sensitivity": "Dataset", "Scope": scope}
        files = ("cm.xpt", "ag.xpt", "ex.xpt")
        sheets = {
            "Datasets": {1: {"A": "Filename"}, **{i: {"A": name} for i, name in enumerate(files, 2)}},
            "Library": {1: {"A": "Product"}, 2: {"A": "tig"}},
            **{name: {} for name in files},
        }
        proof = {
            "reference": "tig-1-0-sdtm", "use_case": "INDH",
            "domain_membership": {"CM": True, "AG": False, "EX": True},
        }
        reports = [
            {
                "file_name": name, "status": "succeeded", "outcome": "pass" if name == "cm.xpt" else "skip",
                "finding_count": 0 if name == "cm.xpt" else None, "findings": [],
                "diagnostic": None if name == "cm.xpt" else {"code": "out_of_scope"},
            }
            for name in files
        ]
        record = {
            "execution": "succeeded", "references": [{"id": "tig-1-0-sdtm"}],
            "datasets": [{"file": name, "domain": name[:2].upper()} for name in files],
            "result": {"sensitivity": "dataset", "status": "accepted", "reports": reports},
        }

        def status(evidence):
            return assess_strict(record, "positive", rule, sheets, verified_tig_scope=evidence)["status"]

        self.assertEqual(status(proof), "matches")
        self.assertEqual(status(None), "pending")
        self.assertEqual(status({**proof, "reference": "tig-1-0-send"}), "pending")
        self.assertEqual(status({**proof, "use_case": "PROD"}), "pending")
        self.assertEqual(status({**proof, "domain_membership": {"CM": True, "EX": True}}), "pending")
        reports[1].update(outcome="pass", finding_count=0, diagnostic=None)
        self.assertEqual(status(proof), "different")

    def test_out_of_scope_table_reports_compare_by_diagnostic_code(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["FINDINGS"]}, "Domains": {"Include": ["FA"]}},
        }
        sheets = {
            "Datasets": {
                1: {"A": "Filename"},
                2: {"A": "fa.xpt"},
                3: {"A": "dm.xpt"},
            },
            "fa.xpt": {},
            "dm.xpt": {},
        }
        result = {
            "sensitivity": "dataset", "status": "accepted",
            "reports": [
                {
                    "file_name": "fa.xpt", "status": "succeeded", "outcome": "pass",
                    "finding_count": 0, "findings": [], "diagnostic": None,
                },
                {
                    "file_name": "dm.xpt", "status": "succeeded", "outcome": "skip",
                    "finding_count": None, "findings": [],
                    "diagnostic": {"code": "out_of_scope", "path": "Scope.Domains"},
                },
            ],
        }
        original = {
            "execution": "succeeded",
            "datasets": [
                {"file": "fa.xpt", "domain": "FA", "class": "FINDINGS ABOUT"},
                {"file": "dm.xpt", "domain": "DM", "class": "SPECIAL PURPOSE"},
            ],
            "result": result,
        }
        self.assertEqual(assess_strict(original, "positive", rule, sheets)["status"], "matches")

        observed = deepcopy(original)
        observed["result"]["reports"][1]["diagnostic"] = {"code": "row_skipped"}
        self.assertEqual(assess_strict(observed, "positive", rule, sheets)["status"], "different")

        observed = deepcopy(original)
        observed["result"]["reports"].pop(1)
        self.assertEqual(assess_strict(observed, "positive", rule, sheets)["status"], "different")

        observed = deepcopy(original)
        observed["result"]["reports"][1]["outcome"] = "pass"
        observed["result"]["reports"][1]["diagnostic"] = None
        self.assertEqual(assess_strict(observed, "positive", rule, sheets)["status"], "different")

        unknown = deepcopy(original)
        unknown["datasets"][1]["domain"] = None
        unknown["datasets"][1]["class"] = "FINDINGS ABOUT"
        # An unsupplied domain is non-membership, not undecidable evidence:
        # the table simply does not belong to the `FA` Include scope.
        self.assertEqual(assess_strict(unknown, "positive", rule, sheets)["status"], "matches")

        rule["Scope"]["Domains"] = {"include_split_datasets": True}
        original["datasets"][0]["derived_attributes"] = {"dataset_kind": {"value": "split"}}
        original["datasets"][1]["derived_attributes"] = {"dataset_kind": {"value": "regular"}}
        self.assertEqual(assess_strict(original, "positive", rule, sheets)["status"], "matches")

    def test_variable_metadata_schema_rowspace_evaluates_label_length(self):
        rule = {
            "Rule Type": "Variable Metadata Check",
            "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [
                {"name": "variable_label", "operator": "longer_than", "value": 40},
            ]},
            "Outcome": {"Output Variables": ["variable_name", "variable_label"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}},
                  "dm.xpt": {1: {"A": "STUDYID", "B": "USUBJID", "C": "BRTHDTC"},
                             2: {"A": "Study Identifier",
                                 "B": "Unique Subject Identifier Subject Identifie",
                                 "C": "Birth"},
                             3: {"A": "Char", "B": "Char", "C": "Char"},
                             5: {"A": "01", "B": "01-001", "C": "1990"}}}
        long_label = "Unique Subject Identifier Subject Identifie"
        assert len(long_label) > 40
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "dm.xpt", "Variable", 2, "variable_name", "USUBJID"))),
            3: dict(zip("ABCDEF", (1, "dm.xpt", "Variable", 2, "variable_label", long_label))),
        }
        findings = [
            {"variable_name": "USUBJID", "variable_order_number": 2,
             "values": {"variable_name": "USUBJID", "variable_label": long_label}},
        ]
        record = {"execution": "succeeded", "datasets": [{"file": "dm.xpt", "domain": "DM"}],
                  "references": [],
                  "result": {"status": "accepted", "sensitivity": "record", "reports": [
                      {"file_name": "dm.xpt", "status": "succeeded", "outcome": "fail",
                       "finding_count": 1, "findings": findings},
                  ]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"dm.xpt": [5]})

        self.assertEqual(check()["status"], "matches")
        findings[0]["variable_order_number"] = 1
        self.assertEqual(check()["status"], "different")
        findings[0]["variable_order_number"] = 2
        findings[0]["values"]["variable_label"] = long_label + "x"
        self.assertEqual(check()["status"], "different")
        findings[0]["values"]["variable_label"] = long_label

        # A 40-character label is not longer than 40: the violation
        # disappears, the annotation can no longer be confirmed, and the
        # negative comparison abstains rather than matching a bare pass.
        sheets["dm.xpt"][2]["B"] = "x" * 40
        validation[3]["F"] = "x" * 40
        record["result"]["reports"][0] = {
            "file_name": "dm.xpt", "status": "succeeded", "outcome": "pass",
            "finding_count": 0, "findings": [],
        }
        self.assertEqual(check()["status"], "pending")

    def test_variable_metadata_model_column_order_membership(self):
        rule = {
            "Rule Type": "Variable Metadata Check",
            "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Operations": [{"id": "$allowed_variables", "operator": "get_model_column_order"}],
            "Check": {"all": [
                {"name": "variable_name", "operator": "is_not_contained_by", "value": "$allowed_variables"},
            ]},
            "Outcome": {"Output Variables": ["variable_name"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}, 3: {"A": "ae.xpt"}},
                  "dm.xpt": {1: {"A": "STUDYID", "B": "ARMCD", "C": "ARMCDXX"},
                             2: {}, 3: {"A": "Char", "B": "Char", "C": "Char"},
                             5: {"A": "01", "B": "A", "C": "X"}},
                  "ae.xpt": {1: {"A": "STUDYID", "B": "AESEQ", "C": "AETERM", "D": "AETRT"},
                             2: {}, 3: {"A": "Char", "B": "Char", "C": "Char", "D": "Char"},
                             5: {"A": "01", "B": "1", "C": "x", "D": "y"}}}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "dm.xpt", "Variable", "N/A", "variable_name", "ARMCDXX"))),
            3: dict(zip("ABCDEF", (2, "ae.xpt", "Variable", "N/A", "variable_name", "AETRT"))),
        }
        findings = {
            "dm.xpt": [{"variable_name": "ARMCDXX", "variable_order_number": 3,
                        "values": {"variable_name": "ARMCDXX"}}],
            "ae.xpt": [{"variable_name": "AETRT", "variable_order_number": 4,
                        "values": {"variable_name": "AETRT"}}],
        }
        with TemporaryDirectory() as tmp:
            ig = Path(tmp) / "sdtmig-3-4.json"
            ig.write_text(json.dumps({
                "_links": {"model": {"href": "/mdr/sdtm/2-0"}},
                "domains": ["DM", "AE"],
                "classes": [
                    {"name": "Special-Purpose", "datasets": [
                        {"name": "DM", "datasetVariables": [{"name": "STUDYID"}]}]},
                    {"name": "Events", "datasets": [
                        {"name": "AE", "datasetVariables": [{"name": "STUDYID"}]}]},
                ],
            }), encoding="utf-8")
            model = Path(tmp) / "sdtm-2-0.json"
            model.write_text(json.dumps({
                "classes": [
                    {"name": "General Observations", "classVariables": [
                        {"name": "STUDYID", "role": "Identifier"},
                        {"name": "DOMAIN", "role": "Identifier"},
                        {"name": "--SEQ", "role": "Identifier"},
                        {"name": "--DTC", "role": "Timing"},
                        {"name": "--TPT", "role": "Timing"},
                    ]},
                    {"name": "Events", "classVariables": [
                        {"name": "--TERM", "role": "Topic"},
                        {"name": "--STAT", "role": "Record Qualifier"},
                    ]},
                    {"name": "Special-Purpose", "datasets": [
                        {"name": "DM", "datasetVariables": [
                            {"name": "STUDYID"}, {"name": "DOMAIN"},
                            {"name": "ARMCD"}, {"name": "ARM"}]},
                    ], "classVariables": []},
                ],
                "datasets": [],
            }), encoding="utf-8")
            record = {"execution": "succeeded",
                      "datasets": [{"file": "dm.xpt", "domain": "DM", "class": "SPECIAL PURPOSE"},
                                   {"file": "ae.xpt", "domain": "AE", "class": "EVENTS"}],
                      "references": [{"id": "sdtmig-3-4", "files": [str(ig), str(model)]}],
                      "result": {"status": "accepted", "sensitivity": "record", "reports": [
                          {"file_name": "dm.xpt", "status": "succeeded", "outcome": "fail",
                           "finding_count": 1, "findings": findings["dm.xpt"]},
                          {"file_name": "ae.xpt", "status": "succeeded", "outcome": "fail",
                           "finding_count": 1, "findings": findings["ae.xpt"]},
                      ]}}

            def check():
                return assess_strict(record, "negative", rule, sheets, validation=validation,
                                     row_maps={"dm.xpt": [5], "ae.xpt": [5]})

            self.assertEqual(check()["status"], "matches")
            # ARMCD is a model DM variable; ARMCDXX is not. AE's observational
            # class contributes STUDYID/--SEQ/AETERM (expanded), but not AETRT.
            findings["dm.xpt"][0]["variable_order_number"] = 2
            self.assertEqual(check()["status"], "different")
            findings["dm.xpt"][0]["variable_order_number"] = 3
            # An annotated value that is actually allowed contradicts the
            # independent evaluation and must not produce a match.
            validation[3]["F"] = "AETERM"
            self.assertEqual(check()["status"], "pending")
            validation[3]["F"] = "AETRT"
            self.assertEqual(check()["status"], "matches")

    def test_variable_metadata_associated_persons_reads_parent_model_order(self):
        rule = {
            "Rule Type": "Variable Metadata Check",
            "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Operations": [{"id": "$allowed_variables", "operator": "get_model_column_order"}],
            "Check": {"all": [
                {"name": "variable_name", "operator": "is_not_contained_by", "value": "$allowed_variables"},
            ]},
            "Outcome": {"Output Variables": ["variable_name"]},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "apeg.xpt"}},
                  "apeg.xpt": {1: {"A": "STUDYID", "B": "APID", "C": "EGBEATNO", "D": "XEGBEATNO"},
                               2: {}, 3: {"A": "Char", "B": "Char", "C": "Char", "D": "Char"},
                               5: {"A": "01", "B": "1", "C": "1", "D": "2"}}}
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "apeg.xpt", "Variable", "N/A", "variable_name", "XEGBEATNO"))),
        }
        findings = [{"variable_name": "XEGBEATNO", "variable_order_number": 4,
                     "values": {"variable_name": "XEGBEATNO"}}]
        with TemporaryDirectory() as tmp:
            ig = Path(tmp) / "sdtmig-3-4.json"
            ig.write_text(json.dumps({
                "_links": {"model": {"href": "/mdr/sdtm/2-0"}},
                "domains": ["EG"],
                "classes": [
                    {"name": "Findings", "datasets": [
                        {"name": "EG", "datasetVariables": [{"name": "STUDYID"}]}]},
                ],
            }), encoding="utf-8")
            model = Path(tmp) / "sdtm-2-0.json"
            model.write_text(json.dumps({
                "classes": [
                    {"name": "General Observations", "classVariables": [
                        {"name": "STUDYID", "role": "Identifier"},
                        {"name": "--BEATNO", "role": "Identifier"},
                    ]},
                    {"name": "Findings", "classVariables": [
                        {"name": "--TESTCD", "role": "Topic"},
                    ]},
                    {"name": "Associated Persons", "classVariables": [
                        {"name": "APID", "role": "Identifier"},
                    ]},
                ],
                "datasets": [],
            }), encoding="utf-8")
            record = {"execution": "succeeded",
                      "datasets": [{"file": "apeg.xpt", "domain": "APEG", "class": None,
                                    "derived_attributes": {
                                        "dataset_kind": {"value": "associated_persons"},
                                        "parent_domain": {"value": "EG"}}}],
                      "references": [{"id": "sdtmig-3-4", "files": [str(ig), str(model)]}],
                      "result": {"status": "accepted", "sensitivity": "record", "reports": [
                          {"file_name": "apeg.xpt", "status": "succeeded", "outcome": "fail",
                           "finding_count": 1, "findings": findings},
                      ]}}

            def check():
                return assess_strict(record, "negative", rule, sheets, validation=validation,
                                     row_maps={"apeg.xpt": [5]})

            # EGBEATNO is the parent's expanded --BEATNO, APID the AP class
            # variable; XEGBEATNO is neither.
            self.assertEqual(check()["status"], "matches")
            findings[0]["variable_order_number"] = 3
            self.assertEqual(check()["status"], "different")

    def test_dataset_sensitivity_schema_only_violation_projects_whole_table(self):
        # CORE-000700 shape: --DY exists AND --DTC not_exists — a constant,
        # table-scalar violation.  The finding carries no failing rows, the
        # missing --DTC output is the absence sentinel, and the present --DY
        # output projects every row's cell.
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [
                {"name": "--DY", "operator": "exists"},
                {"name": "--DTC", "operator": "not_exists"},
            ]},
            "Outcome": {"Output Variables": ["--DTC", "--DY"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "lb.xpt"}},
            "lb.xpt": {1: {"A": "STUDYID", "B": "LBDY"},
                       2: {}, 3: {"A": "Char", "B": "Num"},
                       5: {"A": "01", "B": -7}, 6: {"A": "01", "B": -7}, 7: {"A": "01", "B": 3}},
        }
        notes = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "lb.xpt", "Dataset", "N/A", "LBDTC", "[ABSENT]"))),
            3: dict(zip("ABCDEF", (1, "lb.xpt", "Dataset", "N/A", "LBDY", "-7"))),
        }
        sentinel = {"value": "Not in dataset",
                    "contributions": [{"value": "Not in dataset", "row_numbers": []}]}
        values = {"LBDTC": sentinel,
                  "LBDY": {"value": "-7, 3", "contributions": [
                      {"value": "-7", "row_numbers": [1, 2]},
                      {"value": "3", "row_numbers": [3]},
                  ]}}
        record = {"execution": "succeeded",
                  "datasets": [{"file": "lb.xpt", "domain": "LB"}],
                  "result": {"status": "accepted", "sensitivity": "dataset", "reports": [
                      {"file_name": "lb.xpt", "status": "succeeded", "outcome": "fail", "finding_count": 1,
                       "findings": [{"failing_row_numbers": [], "values": values}]},
                  ]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=notes,
                                 row_maps={"lb.xpt": [5, 6, 7]})["status"]

        self.assertEqual(check(), "matches")
        # A row-level misattribution must not pass: failing rows belong to
        # the row-scan grain, not a schema-constant violation.
        record["result"]["reports"][0]["findings"][0]["failing_row_numbers"] = [1, 2, 3]
        self.assertEqual(check(), "different")

    def test_dataset_sensitivity_row_scan_uniqueness_collects_failing_rows(self):
        # CORE-002110 shape: TIVERS not_exists AND IETESTCD is_not_unique_set
        # DOMAIN — the uniqueness leaf scans rows, so failing rows are the
        # duplicated rows, while outputs still project the whole table.
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [
                {"name": "TIVERS", "operator": "not_exists"},
                {"name": "IETESTCD", "operator": "is_not_unique_set", "value": "DOMAIN"},
            ]},
            "Outcome": {"Output Variables": ["IETESTCD", "TIVERS"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "ti.xpt"}},
            "ti.xpt": {1: {"A": "DOMAIN", "B": "IETESTCD"},
                       2: {}, 3: {"A": "Char", "B": "Char"},
                       5: {"A": "TI", "B": "INCL01"}, 6: {"A": "TI", "B": "EXCL12"},
                       7: {"A": "TI", "B": "INCL01"}, 8: {"A": "TI", "B": "EXCL12A"}},
        }
        notes = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "ti.xpt", "Variable", 1, "TIVERS", "[ABSENT]"))),
            3: dict(zip("ABCDEF", (1, "ti.xpt", "Variable", 5, "IETESTCD", "INCL01"))),
            4: dict(zip("ABCDEF", (1, "ti.xpt", "Variable", 7, "IETESTCD", "INCL01"))),
        }
        sentinel = {"value": "Not in dataset",
                    "contributions": [{"value": "Not in dataset", "row_numbers": []}]}
        values = {"IETESTCD": {"value": "INCL01, EXCL12, EXCL12A", "contributions": [
                      {"value": "INCL01", "row_numbers": [1, 3]},
                      {"value": "EXCL12", "row_numbers": [2]},
                      {"value": "EXCL12A", "row_numbers": [4]},
                  ]},
                  "TIVERS": sentinel}
        record = {"execution": "succeeded",
                  "datasets": [{"file": "ti.xpt", "domain": "TI"}],
                  "result": {"status": "accepted", "sensitivity": "dataset", "reports": [
                      {"file_name": "ti.xpt", "status": "succeeded", "outcome": "fail", "finding_count": 1,
                       "findings": [{"failing_row_numbers": [1, 3], "values": values}]},
                  ]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=notes,
                                 row_maps={"ti.xpt": [5, 6, 7, 8]})["status"]

        self.assertEqual(check(), "matches")
        record["result"]["reports"][0]["findings"][0]["failing_row_numbers"] = [1, 2, 3]
        self.assertEqual(check(), "different")

    def test_dataset_sensitivity_scalar_counts_and_collection_membership(self):
        # CORE-002080 shape: record_count scalars compared against integers,
        # plus a wholesale collection membership leaf — the evaluation never
        # reads a row, so the finding has no failing rows and only scalar
        # output values.
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Operations": [
                {"id": "$interventional", "operator": "record_count",
                 "filter": {"TSPARMCD": "STYPE", "TSVAL": "INTERVENTIONAL"}},
                {"id": "$intmodel", "operator": "record_count", "filter": {"TSPARMCD": "INTMODEL"}},
                {"id": "$inttype", "operator": "record_count", "filter": {"TSPARMCD": "INTTYPE"}},
            ],
            "Check": {"all": [
                {"name": "$interventional", "operator": "greater_than_or_equal_to", "value": 1},
                {"any": [
                    {"name": "$intmodel", "operator": "equal_to", "value": 0},
                    {"name": "$inttype", "operator": "equal_to", "value": 0},
                ]},
            ]},
            "Outcome": {"Output Variables": ["$interventional", "$intmodel", "$inttype"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "ts.xpt"}},
            "ts.xpt": {1: {"A": "TSPARMCD", "B": "TSVAL"},
                       2: {}, 3: {"A": "Char", "B": "Char"},
                       5: {"A": "STYPE", "B": "INTERVENTIONAL"},
                       6: {"A": "INTMODEL", "B": "PARALLEL"}},
        }
        notes = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "ts.xpt", "Dataset", "N/A", "$interventional", Decimal(1)))),
            3: dict(zip("ABCDEF", (1, "ts.xpt", "Dataset", "N/A", "$intmodel", Decimal(1)))),
            4: dict(zip("ABCDEF", (1, "ts.xpt", "Dataset", "N/A", "$inttype", Decimal(0)))),
        }
        values = {"$interventional": {"value": 1, "source_input_index": 0},
                  "$intmodel": {"value": 1, "source_input_index": 0},
                  "$inttype": {"value": 0, "source_input_index": 0}}
        record = {"execution": "succeeded",
                  "datasets": [{"file": "ts.xpt", "domain": "TS"}],
                  "result": {"status": "accepted", "sensitivity": "dataset", "reports": [
                      {"file_name": "ts.xpt", "status": "succeeded", "outcome": "fail", "finding_count": 1,
                       "findings": [{"failing_row_numbers": [], "values": values}]},
                  ]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=notes,
                                 row_maps={"ts.xpt": [5, 6]})["status"]

        self.assertEqual(check(), "matches")

    def test_dataset_sensitivity_absent_identifier_annotations(self):
        # CORE-000107 shape: the outputs are absent identifier columns, the
        # annotations are Variable-level [ABSENT] rows, one per output.
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [
                {"name": "STUDYID", "operator": "exists"},
                {"name": "--SEQ", "operator": "exists"},
                {"name": "USUBJID", "operator": "not_exists"},
                {"name": "POOLID", "operator": "not_exists"},
            ]},
            "Outcome": {"Output Variables": ["USUBJID", "POOLID"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "lb.xpt"}},
            "lb.xpt": {1: {"A": "STUDYID", "B": "LBSEQ"},
                       2: {}, 3: {"A": "Char", "B": "Num"},
                       5: {"A": "01", "B": 1}},
        }
        notes = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "lb.xpt", "Variable", 1, "USUBJID", "[ABSENT]"))),
            3: dict(zip("ABCDEF", (1, "lb.xpt", "Variable", 1, "POOLID", "[ABSENT]"))),
        }
        sentinel = {"value": "Not in dataset",
                    "contributions": [{"value": "Not in dataset", "row_numbers": []}]}
        values = {"USUBJID": sentinel, "POOLID": dict(sentinel)}
        record = {"execution": "succeeded",
                  "datasets": [{"file": "lb.xpt", "domain": "LB"}],
                  "result": {"status": "accepted", "sensitivity": "dataset", "reports": [
                      {"file_name": "lb.xpt", "status": "succeeded", "outcome": "fail", "finding_count": 1,
                       "findings": [{"failing_row_numbers": [], "values": values}]},
                  ]}}

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=notes,
                                 row_maps={"lb.xpt": [5]})["status"]

        # Pure presence checks are table-scalar: no rows are attributable.
        self.assertEqual(check(), "matches")

    def test_covered_input_correction_and_optional_cell_variable_name_are_strict(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Check": {"all": [{"name": "RSEVAL", "operator": "non_empty"}]},
            "Outcome": {"Output Variables": ["RSEVAL"]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "rs.xpt"}},
            "rs.xpt": {1: {"A": "RSEVAL"}, 2: {}, 3: {"A": "Char"}, 5: {"A": "PERSON A"}},
        }
        correction = {
            "path": "upstream/sdtm_rules/CORE-002126/negative/01/data/define.xml",
            "location": "ItemDef IT.DM.RACE, line 6765",
            "before": "two identical definitions",
            "after": "one definition",
            "reason": "Remove only the byte-identical second ItemDef; retain its OID and all references",
        }
        expected = [{"row_number": 1, "variable_name": "RSCAT", "values": {"RSEVAL": "PERSON A"}}]
        actual = dict(expected[0])
        record = {
            "execution": "succeeded", "datasets": [{"file": "rs.xpt", "domain": "RS"}],
            "input_corrections": [dict(correction)],
            "result": {"status": "accepted", "sensitivity": "record", "reports": [
                {"file_name": "rs.xpt", "status": "succeeded", "outcome": "fail",
                 "finding_count": 1, "findings": [actual], "diagnostic": None},
            ]},
        }

        def check(findings=expected, observed=actual, coverage=[dict(correction)]):
            record["result"]["reports"][0]["findings"] = [observed]
            return assess_strict(
                record, "negative", rule, sheets, row_maps={"rs.xpt": [5]},
                verified_findings={"rs.xpt": findings}, covered_input_corrections=coverage,
            )

        self.assertEqual(check()["status"], "matches")
        absolute_correction = dict(
            correction,
            path=str((Path(__file__).resolve().parents[2] / correction["path"]).resolve()),
        )
        record["input_corrections"][0] = absolute_correction
        self.assertEqual(check()["status"], "matches")
        record["input_corrections"][0] = dict(
            correction, path=str(Path.cwd() / "unrelated-define.xml"),
        )
        self.assertEqual(check()["status"], "pending")
        lookalike = Path.cwd() / "mirror" / correction["path"]
        record["input_corrections"][0] = dict(correction, path=str(lookalike))
        self.assertEqual(check()["status"], "pending")
        record["input_corrections"][0] = dict(correction)
        self.assertEqual(check(coverage=None)["status"], "pending")
        wrong_coverage = dict(correction, reason="a different correction")
        self.assertEqual(check(coverage=[wrong_coverage])["status"], "pending")
        self.assertEqual(check(coverage=[dict(correction), dict(correction)])["status"], "pending")

        for changed in (
            {**actual, "variable_name": "RSORRES"},
            {key: value for key, value in actual.items() if key != "variable_name"},
        ):
            with self.subTest(changed=changed):
                self.assertEqual(check(observed=changed)["status"], "different")
        without_variable = [{key: value for key, value in expected[0].items() if key != "variable_name"}]
        self.assertEqual(check(findings=without_variable)["status"], "different")

    def test_positive_vlm_skip_and_pass_are_independent_outcomes_not_equivalents(self):
        define_xml = """<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
 <Study OID="S"><MetaDataVersion OID="M">
  <ItemGroupDef OID="IG.RS" Name="RS"><ItemRef ItemOID="IT.RS.RSCAT"/><ItemRef ItemOID="IT.RS.RSTESTCD"/></ItemGroupDef>
  <ItemDef OID="IT.RS.RSCAT" Name="RSCAT"><def:ValueListRef ValueListOID="VL.RSCAT"/></ItemDef>
  <ItemDef OID="IT.RS.RSTESTCD" Name="RSTESTCD"/>
  <ItemDef OID="IT.RS.RSCAT.CC" Name="RSCAT"><CodeListRef CodeListOID="CL.CC"/></ItemDef>
  <CodeList OID="CL.CC"><Alias Context="nci:ExtCodeID" Name="C1"/></CodeList>
  <def:ValueListDef OID="VL.RSCAT"><ItemRef ItemOID="IT.RS.RSCAT.CC"><def:WhereClauseRef WhereClauseOID="WC.CC"/></ItemRef></def:ValueListDef>
  <def:WhereClauseDef OID="WC.CC"><RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD"><CheckValue>HAMD101</CheckValue></RangeCheck></def:WhereClauseDef>
 </MetaDataVersion></Study>
</ODM>
"""
        rule = {
            "Rule Type": "Value Check against Define XML VLM", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Outcome": {"Output Variables": ["RSEVAL"]},
            "Check": {"all": [
                {"name": "variable_name", "operator": "equal_to", "value": "RSCAT", "value_is_literal": True},
                {"name": "define_vlm_ccode", "operator": "equal_to", "value": "C1", "value_is_literal": True},
                {"name": "RSEVAL", "operator": "non_empty"},
            ]},
        }

        def assess(include_sibling, outcome):
            headers = {"A": "RSTESTCD", "B": "RSCAT", **({"C": "RSEVAL"} if include_sibling else {})}
            row = {"A": "HAMD101", "B": "HAMD 17", **({"C": None} if include_sibling else {})}
            sheets = {
                "Datasets": {1: {"A": "Filename"}, 2: {"A": "rs.xpt"}},
                "rs.xpt": {1: headers, 2: {}, 3: {key: "Char" for key in headers}, 5: row},
            }
            with TemporaryDirectory() as temporary:
                define = Path(temporary) / "define.xml"
                define.write_text(define_xml)
                diagnostic = {"code": "row_skipped"} if outcome == "skip" else None
                record = {
                    "execution": "succeeded", "datasets": [{"file": "rs.xpt", "domain": "RS"}],
                    "references": [{"id": "define", "files": [str(define)]}],
                    "result": {"status": "accepted", "sensitivity": "record", "reports": [
                        {"file_name": "rs.xpt", "status": "succeeded", "outcome": outcome,
                         "finding_count": None if outcome == "skip" else 0,
                         "findings": [], "diagnostic": diagnostic},
                    ]},
                }
                return assess_strict(record, "positive", rule, sheets, row_maps={"rs.xpt": [5]})

        self.assertEqual(assess(False, "skip")["status"], "matches")
        self.assertEqual(assess(False, "pass")["status"], "different")
        self.assertEqual(assess(True, "pass")["status"], "matches")
        self.assertEqual(assess(True, "skip")["status"], "different")
    def test_group_has_not_equal_length_reconstructs_all_violating_contributors(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Group",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Grouping_Variables": ["DOMAIN"],
            "Outcome": {"Output Variables": ["DOMAIN"]},
            "Check": {"all": [
                {"name": "DOMAIN", "operator": "has_not_equal_length", "value": 4},
            ]},
        }
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "apmhe.xpt"}},
            "apmhe.xpt": {
                1: {"A": "DOMAIN"}, 2: {}, 3: {"A": "Char"},
                5: {"A": "APMHE"}, 6: {"A": "APMH"}, 7: {"A": "APMHB"}, 8: {"A": "APMHE"},
            },
        }
        validation = {
            1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
            2: dict(zip("ABCDEF", (1, "apmhe.xpt", "Record", 5, "DOMAIN", "APMHE"))),
            3: dict(zip("ABCDEF", (2, "apmhe.xpt", "Record", 7, "DOMAIN", "APMHB"))),
        }
        findings = [
            {"key": {"DOMAIN": "APMHE"}, "contributors": [
                {"row_number": 1, "values": {"DOMAIN": "APMHE"}},
                {"row_number": 4, "values": {"DOMAIN": "APMHE"}},
            ]},
            {"key": {"DOMAIN": "APMHB"}, "contributors": [
                {"row_number": 3, "values": {"DOMAIN": "APMHB"}},
            ]},
        ]
        record = {
            "execution": "succeeded", "datasets": [{"file": "apmhe.xpt", "domain": "APMH"}],
            "result": {"status": "accepted", "sensitivity": "group", "reports": [
                {"file_name": "apmhe.xpt", "status": "succeeded", "outcome": "fail",
                 "finding_count": 2, "findings": deepcopy(findings), "diagnostic": None},
            ]},
        }

        def check():
            return assess_strict(record, "negative", rule, sheets, validation=validation,
                                 row_maps={"apmhe.xpt": [5, 6, 7, 8]})["status"]

        self.assertEqual(check(), "matches")
        record["result"]["reports"][0]["findings"][0]["contributors"].pop()
        self.assertEqual(check(), "different")

    def test_positive_explicit_relrec_no_relation_expects_no_matched_rows(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["FA"]}},
            "Match Datasets": [{"Name": "RELREC", "Wildcard": "FA"}],
            "Outcome": {"Output Variables": ["FATEST"]},
            "Check": {"all": [{"name": "FATEST", "operator": "non_empty"}]},
        }
        relrec_headers = {"A": "STUDYID", "B": "USUBJID", "C": "RELID",
                          "D": "RDOMAIN", "E": "IDVAR", "F": "IDVARVAL"}
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "fa.xpt"}, 3: {"A": "relrec.xpt"}},
            "fa.xpt": {
                1: {"A": "STUDYID", "B": "USUBJID", "C": "FATEST"}, 2: {},
                3: {"A": "Char", "B": "Char", "C": "Char"},
                5: {"A": "S1", "B": "01", "C": "TEST"},
            },
            "relrec.xpt": {
                1: relrec_headers, 2: {}, 3: {key: "Char" for key in relrec_headers},
                5: {"A": "S1", "B": "01", "C": "1", "D": "FA"},
            },
        }

        def assess(diagnostic_code):
            record = {
                "execution": "succeeded",
                "datasets": [{"file": "fa.xpt", "domain": "FA"},
                             {"file": "relrec.xpt", "domain": "RELREC"}],
                "result": {"status": "accepted", "sensitivity": "record", "reports": [
                    {"file_name": "fa.xpt", "status": "succeeded", "outcome": "skip",
                     "finding_count": None, "findings": [],
                     "diagnostic": {"code": diagnostic_code}},
                    {"file_name": "relrec.xpt", "status": "succeeded", "outcome": "skip",
                     "finding_count": None, "findings": [],
                     "diagnostic": {"code": "out_of_scope"}},
                ]},
            }
            return assess_strict(record, "positive", rule, sheets,
                                 row_maps={"fa.xpt": [5], "relrec.xpt": [5]})["status"]

        self.assertEqual(assess("no_matched_rows"), "matches")
        self.assertEqual(assess("row_skipped"), "different")

    def test_positive_all_tables_out_of_scope_compare_exactly(self):
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Dataset",
            "Scope": {"Classes": {"Include": ["FINDINGS"]}, "Domains": {"Include": ["FA"]}},
        }
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}}, "dm.xpt": {}}
        report = {"file_name": "dm.xpt", "status": "succeeded", "outcome": "skip",
                  "finding_count": None, "findings": [],
                  "diagnostic": {"code": "out_of_scope"}}
        original = {"execution": "succeeded", "datasets": [
            {"file": "dm.xpt", "domain": "DM", "class": "SPECIAL PURPOSE"},
        ], "result": {"sensitivity": "dataset", "status": "accepted", "reports": [report]}}
        self.assertEqual(assess_strict(original, "positive", rule, sheets)["status"], "matches")

        observed = deepcopy(original)
        observed["result"]["reports"][0]["outcome"] = "pass"
        observed["result"]["reports"][0]["finding_count"] = 0
        observed["result"]["reports"][0]["diagnostic"] = None
        self.assertEqual(assess_strict(observed, "positive", rule, sheets)["status"], "different")

        observed = deepcopy(original)
        observed["result"]["reports"][0]["diagnostic"] = {"code": "row_skipped"}
        self.assertEqual(assess_strict(observed, "positive", rule, sheets)["status"], "different")

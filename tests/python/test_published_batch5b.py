"""Regression tests for the final batch of independent published-rule comparators."""

import sys
import tempfile
import unittest
from decimal import Decimal
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))

from published_aggregate_expectation import orthogonal_dataset_expectation
from published_join_expectation import (
    _matched_column_projection, orthogonal_joined_dataset_expectation,
    orthogonal_joined_record_expectation, orthogonal_relrec_record_outcomes,
)
from published_row_eval import check_rowspace_states
from published_rowspace import Column, RowSpace, TEXT


def sheet(columns, rows):
    letters = [chr(ord("A") + index) for index in range(len(columns))]
    result = {
        1: dict(zip(letters, columns)),
        2: dict(zip(letters, columns)),
        3: {letter: "Char" for letter in letters},
    }
    for offset, values in enumerate(rows):
        result[5 + offset] = dict(zip(letters, values))
    return result


def workbook_sheets(items):
    sheets = {"Datasets": {1: {"A": "Filename"}}}
    for index, (filename, _columns, _rows) in enumerate(items, 2):
        sheets["Datasets"][index] = {"A": filename}
    for filename, columns, rows in items:
        sheets[filename] = sheet(columns, rows)
    return sheets


def validation(rows):
    return {1: {"A": "Error group", "B": "Sheet", "C": "Error level",
                "D": "Row num", "E": "Variable", "F": "Error value"}, **rows}


def schema_rule(check, outputs=None):
    outcome = {"Message": "schema"}
    if outputs is not None:
        outcome["Output Variables"] = outputs
    return {"Rule Type": "Record Data", "Sensitivity": "Dataset", "Check": {"all": check},
            "Outcome": outcome}


class DatasetSchemaAnnotationTests(unittest.TestCase):
    def test_empty_output_schema_finding_accepts_present_marker(self):
        sheets = workbook_sheets([("ae.xpt", ["DOMAIN", "AESTAT"], [("AE", "Y")])])
        notes = validation({2: {"A": 1, "B": "ae.xpt", "C": "Variable", "D": 1,
                                "E": "AESTAT", "F": "[PRESENT]"}})
        rule = schema_rule([{"name": "--STAT", "operator": "exists"}])
        result = orthogonal_dataset_expectation(
            rule, sheets, notes, {"ae.xpt": [5]}, {"ae.xpt": {"domain": "AE"}}, ["ae.xpt"],
        )
        self.assertEqual(result, {"ae.xpt": [{"failing_row_numbers": [], "values": {}}]})

    def test_suffix_absence_marker_requires_both_spellings_absent(self):
        check = [
            {"name": "--ELTM", "operator": "not_exists"},
            {"name": "--TPTREF", "operator": "exists"},
        ]
        rule = schema_rule(check, outputs=["--TPTREF"])
        metadata = {"ec.xpt": {"domain": "EC"}}

        def probe(columns):
            sheets = workbook_sheets([("ec.xpt", columns, [tuple("EC" if c == "DOMAIN" else "1" for c in columns)])])
            notes = validation({
                2: {"A": 1, "B": "ec.xpt", "C": "Variable", "D": 1, "E": "ECTPTREF", "F": "[PRESENT]"},
                3: {"A": 1, "B": "ec.xpt", "C": "Variable", "D": 1, "E": "ELTM", "F": "[ABSENT]"},
            })
            return orthogonal_dataset_expectation(
                rule, sheets, notes, {"ec.xpt": [5]}, metadata, ["ec.xpt"],
            )

        self.assertIsNotNone(probe(["DOMAIN", "ECTPTREF"]))
        self.assertIsNone(probe(["DOMAIN", "ECTPTREF", "ELTM"]))


class JoinedGroupTests(unittest.TestCase):
    def test_group_dollar_annotation_and_match_record_evidence(self):
        sheets = workbook_sheets([
            ("dm.xpt", ["STUDYID", "DOMAIN", "USUBJID", "DTHFL"], [("S", "DM", "U1", "Y")]),
            ("ae.xpt", ["STUDYID", "DOMAIN", "USUBJID", "AEOUT", "AESDTH"],
             [("S", "AE", "U1", "RECOVERED/RESOLVED", None)]),
        ])
        notes = validation({
            2: {"A": 1, "B": "ae.xpt", "C": "Variable", "D": "N/A", "E": "$fatal", "F": "0"},
            3: {"A": 1, "B": "dm.xpt", "C": "Record", "D": 5, "E": "DTHFL", "F": "Y"},
        })
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Group",
            "Match Datasets": [{"Name": "DM", "Keys": ["USUBJID"]}],
            "Grouping_Variables": ["USUBJID"],
            "Operations": [{"id": "$fatal", "operator": "record_count", "name": "AEOUT",
                            "domain": "AE", "group": ["USUBJID"],
                            "filter": {"AEOUT": "FATAL", "AESDTH": "Y"}}],
            "Check": {"all": [
                {"name": "DTHFL", "operator": "equal_to", "value": "Y", "value_is_literal": True},
                {"name": "$fatal", "operator": "equal_to", "value": 0},
            ]},
            "Outcome": {"Output Variables": ["$fatal", "DTHFL"]},
        }
        metadata = {"dm.xpt": {"domain": "DM"}, "ae.xpt": {"domain": "AE"}}
        row_maps = {"dm.xpt": [5], "ae.xpt": [5]}
        result = orthogonal_joined_record_expectation(
            rule, sheets, notes, row_maps, metadata, ["ae.xpt"],
        )
        self.assertIsNotNone(result)
        findings, origins = result
        self.assertIsNone(origins)
        self.assertEqual(findings, {"ae.xpt": [{
            "key": {"USUBJID": "U1"},
            "contributors": [{"row_number": 1, "values": {"$fatal": 0, "DTHFL": "Y"}}],
        }]})


class JoinedDatasetMeddraTests(unittest.TestCase):
    def test_meddra_release_leaf_uses_root_tsparmcd_guard(self):
        rowspace = RowSpace({
            "TSVAL": Column(["2026-03-02", "2025-09-01", "2026-03-02", None], TEXT),
            "TSPARMCD": Column(["SSTDTC", "SSTDTC", "OTHER", "SSTDTC"], TEXT),
            "$version": Column(["28.1"] * 4, TEXT),
        }, 4)
        check = {"all": [
            {"name": "TSPARMCD", "operator": "equal_to", "value": "SSTDTC", "value_is_literal": True},
            {"name": "TSVAL", "operator": "is_not_latest_available_external_dictionary_version",
             "external_dictionary_type": "meddra", "version": "$version"},
        ]}
        self.assertEqual(check_rowspace_states(check, "AE", rowspace), [True, False, False, True])

    def test_joined_dataset_projects_original_sides_and_scalar(self):
        sheets = workbook_sheets([
            ("ts.xpt", ["STUDYID", "TSPARMCD", "TSVAL"], [("S", "SSTDTC", "2026-03-02")]),
            ("ae.xpt", ["STUDYID", "DOMAIN", "USUBJID"], [("S", "AE", "U1")]),
        ])
        notes = validation({
            2: {"A": 1, "B": "ae.xpt", "C": "Record", "D": 5, "E": "STUDYID", "F": "S"},
            3: {"A": 1, "B": "ts.xpt", "C": "Record", "D": 5, "E": "TSPARMCD", "F": "SSTDTC"},
            4: {"A": 1, "B": "ts.xpt", "C": "Record", "D": 5, "E": "TSVAL", "F": "2026-03-02"},
            5: {"A": 1, "B": "ts.xpt", "C": "Record", "D": 5, "E": "$define_meddra_version", "F": Decimal("28.1")},
        })
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Dataset",
            "Match Datasets": [{"Name": "TS", "Keys": ["STUDYID"]}],
            "Operations": [{"id": "$define_meddra_version",
                            "operator": "get_define_external_dictionary_version",
                            "external_dictionary_type": "meddra"}],
            "Check": {"all": [
                {"name": "TSPARMCD", "operator": "equal_to", "value": "SSTDTC", "value_is_literal": True},
                {"name": "TSVAL", "operator": "is_not_latest_available_external_dictionary_version",
                 "external_dictionary_type": "meddra", "version": "$define_meddra_version"},
            ]},
            "Outcome": {"Output Variables": ["STUDYID", "TSPARMCD", "TSVAL", "$define_meddra_version"]},
        }
        metadata = {"ts.xpt": {"domain": "TS"}, "ae.xpt": {"domain": "AE"}}
        row_maps = {"ts.xpt": [5], "ae.xpt": [5]}
        with tempfile.TemporaryDirectory() as temporary:
            define = Path(temporary) / "define.xml"
            define.write_text('''<ODM><MetaDataVersion OID="M"><CodeList OID="C">
<ExternalCodeList Dictionary="MedDRA" Version="28.1"/></CodeList></MetaDataVersion></ODM>''')
            result = orthogonal_joined_dataset_expectation(
                rule, sheets, notes, row_maps, metadata, ["ae.xpt"],
                references=[{"id": "define", "files": [str(define)]}],
            )
        self.assertIsNotNone(result)
        findings, origins = result
        self.assertIsNone(origins)
        finding = findings["ae.xpt"][0]
        self.assertEqual(finding["failing_row_numbers"], [1])
        self.assertEqual(finding["matched_rows"], [[1, 1]])
        self.assertEqual(finding["values"]["STUDYID"]["source_input_index"], 1)
        self.assertEqual(finding["values"]["TSPARMCD"]["source_input_index"], 0)
        self.assertEqual(finding["values"]["$define_meddra_version"],
                         {"value": "28.1", "source_input_index": None})


class MatchedProjectionTests(unittest.TestCase):
    def test_projection_skips_empty_cells_and_preserves_binary64_text(self):
        import pyarrow as pa
        column = pa.chunked_array([[1.2345678901234567, float("nan"), None]])
        self.assertEqual(_matched_column_projection(column, [0, 1, 2]), {
            "value": "1.2345678901234567",
            "contributions": [{"value": "1.2345678901234567", "row_numbers": [1]}],
        })
        text = pa.chunked_array([["", "x"]])
        self.assertEqual(_matched_column_projection(text, [0, 1]), {
            "value": "x", "contributions": [{"value": "x", "row_numbers": [2]}],
        })


class RelrecOutcomeTests(unittest.TestCase):
    def test_no_distinct_relation_and_indeterminate_rows_have_distinct_skips(self):
        sheets = workbook_sheets([
            ("fa.xpt", ["STUDYID", "DOMAIN", "USUBJID", "FASEQ", "FAOBJ", "FADECOD"],
             [("S", "FA", "U1", "1", "TERM", "TEST")]),
            ("ex.xpt", ["STUDYID", "DOMAIN", "USUBJID", "EXSEQ"],
             [("S", "EX", "U1", "1")]),
            ("relrec.xpt", ["STUDYID", "USUBJID", "RELID", "RDOMAIN", "IDVAR", "IDVARVAL", "RELTYPE"],
             [("S", None, "X", "EX", "EXSEQ", "1", None),
              ("S", None, "X", "FA", "FASEQ", "1", None)]),
        ])
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Match Datasets": [{"Name": "RELREC", "Wildcard": "FA"}],
            "Check": {"all": [
                {"name": "--DECOD", "operator": "non_empty"},
                {"name": "RELREC.FAOBJ", "operator": "non_empty"},
                {"name": "--DECOD", "operator": "not_equal_to_case_insensitive", "value": "RELREC.FAOBJ"},
            ]},
            "Outcome": {"Output Variables": ["RELREC.FAOBJ", "--DECOD"]},
        }
        metadata = {"fa.xpt": {"domain": "FA"}, "ex.xpt": {"domain": "EX"},
                    "relrec.xpt": {"domain": "RELREC"}}
        result = orthogonal_relrec_record_outcomes(rule, sheets, metadata, ["fa.xpt", "ex.xpt"])
        self.assertIsNotNone(result)
        outcomes, positions, diagnostics = result
        self.assertEqual(outcomes, {"fa.xpt": "skip", "ex.xpt": "skip"})
        self.assertEqual(positions, {})
        self.assertEqual(diagnostics, {"fa.xpt": "no_matched_rows", "ex.xpt": "row_skipped"})


if __name__ == "__main__":
    unittest.main()

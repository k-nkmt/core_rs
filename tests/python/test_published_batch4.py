"""Regression tests for the fourth batch of independent published-rule comparators."""

import json
import sys
import tempfile
import unittest
from decimal import Decimal
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))

import pyarrow as pa

from published_aggregate_expectation import (
    domain_presence_record_expectation, orthogonal_dataset_expectation,
    _group_note_value_agrees, _operation_group_expectation,
)
from published_cell_expectation import submitted_cell_expectation
from published_define_expectation import _define_item_rows, define_item_expectation
from published_row_eval import (
    check_rowspace_states, evaluate_operations, operation_columns,
    variable_metadata_expectation,
)
from published_rowspace import Column, RowSpace, TEXT


def worksheet_table(filename, columns, rows=()):
    """Minimal workbook sheet rows for `dataset_table`; data starts at row 5."""
    sheet = {
        1: {chr(ord("A") + index): name for index, name in enumerate(columns)},
        2: {chr(ord("A") + index): name for index, name in enumerate(columns)},
        3: {chr(ord("A") + index): "Char" for index, _name in enumerate(columns)},
    }
    for offset, values in enumerate(rows):
        sheet[5 + offset] = {chr(ord("A") + index): value for index, value in enumerate(values)}
    return {
        "Datasets": {1: {"A": "Filename"}, 2: {"A": filename}},
        filename: sheet,
    }


def validation_header():
    return {"A": "Error group", "B": "Sheet", "C": "Error level",
            "D": "Row num", "E": "Variable", "F": "Error value"}


def library_references(root, standard_domains=("AE",)):
    """Write a minimal IG/model pair `_library_documents` accepts."""
    ig_path = root / "sdtmig-test.json"
    model_path = root / "sdtm-2-0.json"
    ig = {
        "domains": [{"name": name} for name in standard_domains],
        "classes": [{"name": "Events", "datasets": [
            {"name": name, "datasetVariables": []} for name in standard_domains
        ]}],
        "_links": {"model": {"href": "/mdr/sdtm/2-0"}},
    }
    ig_path.write_text(json.dumps(ig))
    model_path.write_text(json.dumps({"datasets": [], "classes": []}))
    return [{"id": "sdtmig-test", "files": [str(ig_path), str(model_path)]}]


class SubmittedCellTests(unittest.TestCase):
    def test_dataset_cell_prefix_violation_projects_contributions(self):
        sheets = worksheet_table("alb.xpt", ["DOMAIN"], [("LB",), ("AL",), ("LB",)])
        validation = {
            1: validation_header(),
            2: {"A": 1, "B": "alb.xpt", "C": "Dataset", "D": "N/A", "E": "dataset_name", "F": "ALB"},
            3: {"A": 1, "B": "alb.xpt", "C": "Dataset", "D": "N/A", "E": "variable_name", "F": "DOMAIN"},
            4: {"A": 1, "B": "alb.xpt", "C": "Dataset", "D": "N/A", "E": "variable_value", "F": "LB"},
        }
        rule = {
            "Rule Type": "Value Check with Dataset Metadata", "Sensitivity": "Dataset",
            "Check": {"all": [
                {"name": "variable_name", "operator": "equal_to", "value": "DOMAIN", "value_is_literal": True},
                {"name": "dataset_name", "operator": "prefix_not_equal_to", "prefix": 2, "value": "variable_value"},
            ]},
            "Outcome": {"Output Variables": ["variable_name", "variable_value", "dataset_name"]},
        }
        findings = submitted_cell_expectation(
            rule, sheets, validation, {"alb.xpt": [5, 6, 7]}, {"alb.xpt": {"domain": "LB"}}, ["alb.xpt"],
        )
        self.assertEqual(findings, {"alb.xpt": [{
            "failing_row_numbers": [1, 3],
            "values": {
                "variable_name": {"value": "DOMAIN", "contributions": [{"value": "DOMAIN", "row_numbers": [1, 3]}]},
                "variable_value": {"value": "LB", "contributions": [{"value": "LB", "row_numbers": [1, 3]}]},
                "dataset_name": {"value": "ALB", "contributions": [{"value": "ALB", "row_numbers": [1, 3]}]},
            },
        }]})

    def test_invalid_duration_and_date_leaves(self):
        rowspace = RowSpace({"variable_value": Column(
            ["P2D", "-P2D", "P", "2020-01-01", "2020-02-30", None], TEXT)}, 6)
        duration = check_rowspace_states({"all": [{
            "name": "variable_value", "operator": "invalid_duration", "negative": True,
        }]}, "FT", rowspace)
        self.assertEqual(duration, [False, False, True, True, True, False])
        dates = check_rowspace_states({"all": [{
            "name": "variable_value", "operator": "invalid_date",
        }]}, "FT", rowspace)
        self.assertEqual(dates, [True, True, True, False, True, True])
        intervals = check_rowspace_states({"all": [{
            "name": "variable_value", "operator": "invalid_date_interval",
        }]}, "FT", RowSpace({"variable_value": Column(
            ["2020-01-01/2020-01-02", "P2D/2020-01-02", "/2020-01-02", "x/y"], TEXT)}, 4))
        self.assertEqual(intervals, [False, False, True, True])

    def test_ct_operation_name_label_is_not_a_self_dependency(self):
        bodies = {"sdtmct-2026-09-25": [("C00001", {
            "extensible": False, "terms": [("C1", "Yes")],
        })]}
        operation = {
            "id": "$codes", "name": "$codes", "operator": "get_codelist_attributes",
            "ct_attribute": "Codelist Code",
            "ct_conditions": [{"Extensible": "No"}, {"Standard Type": "sdtm"}],
        }
        bindings = evaluate_operations(
            [operation], "ae.xpt", {"ae.xpt": pa.table({"A": ["x"]})}, {"ae.xpt": {"domain": "AE"}},
            ct=(["sdtmct-2026-09-25"], bodies),
        )
        self.assertEqual(bindings["$codes"], {"kind": "list", "values": ["C00001"]})


class DefineMetadataTests(unittest.TestCase):
    def test_define_rows_read_nci_alias_ext_codes(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "define.xml"
            path.write_text('''<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3">
 <MetaDataVersion OID="M">
  <ItemGroupDef OID="IG.CM" Name="CM"><ItemRef ItemOID="IT.CM.DOMAIN"/></ItemGroupDef>
  <ItemDef OID="IT.CM.DOMAIN" Name="DOMAIN"><CodeListRef CodeListOID="CL.DOMAIN"/></ItemDef>
  <CodeList OID="CL.DOMAIN">
   <Alias Context="nci:ExtCodeID" Name="C66734"/>
   <EnumeratedItem CodedValue="CM"><Alias Context="nci:ExtCodeID" Name="C00001"/></EnumeratedItem>
  </CodeList>
 </MetaDataVersion>
</ODM>''')
            row = _define_item_rows(str(path))["CM"][0]
            self.assertEqual(row["define_variable_ccode"], "C66734")
            self.assertEqual(row["define_variable_codelist_coded_codes"], ["C00001"])

    def test_define_annotation_matches_singleton_list_and_trailing_quote_narrowly(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "define.xml"
            path.write_text('''<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3">
 <MetaDataVersion OID="M">
  <ItemGroupDef OID="IG.DM" Name="DM"><ItemRef ItemOID="IT.DM.RACE"/></ItemGroupDef>
  <ItemDef OID="IT.DM.RACE" Name="RACE"><CodeListRef CodeListOID="CL.RACE"/></ItemDef>
  <CodeList OID="CL.RACE"><EnumeratedItem CodedValue="ASIAN">
   <Alias Context="nci:ExtCodeID" Name="C00001"/></EnumeratedItem></CodeList>
 </MetaDataVersion>
</ODM>''')
            validation = {
                1: {"A": "Error group", "B": "Sheet", "C": "Error level", "D": "Variable", "E": "Error value"},
                2: {"A": 1, "B": "dm.xpt", "C": "Variable", "D": "define_variable_codelist_coded_codes", "E": "C00001"},
                3: {"A": 1, "B": "dm.xpt", "C": "Variable", "D": "define_variable_codelist_coded_values", "E": 'ASIAN"'},
            }
            rule = {
                "Rule Type": "Define Item Metadata Check", "Sensitivity": "Record",
                "Check": {"all": [{"name": "define_variable_codelist_coded_values", "operator": "non_empty"}]},
                "Outcome": {"Output Variables": [
                    "define_variable_codelist_coded_values", "define_variable_codelist_coded_codes",
                ]},
            }
            result = define_item_expectation(rule, {}, validation, {}, {"dm.xpt": {"domain": "DM"}}, ["dm.xpt"],
                                             [{"id": "define", "files": [str(path)]}])
            self.assertIsNotNone(result)
            findings, conflict = result
            self.assertEqual(conflict, "")
            self.assertEqual(findings["dm.xpt"][0]["values"], {
                "define_variable_codelist_coded_values": "ASIAN",
                "define_variable_codelist_coded_codes": ["C00001"],
            })

    def test_variable_metadata_custom_domain_and_singleton_list_annotation(self):
        with tempfile.TemporaryDirectory() as temporary:
            references = library_references(Path(temporary), standard_domains=("AE",))
            sheets = worksheet_table("zb.xpt", ["STUDYID", "DOMAIN", "LBORRES"], [("S", "ZB", "x")])
            validation = {
                1: {"A": "Error group", "B": "Sheet", "C": "Error level", "D": "Variable", "E": "Error value"},
                2: {"A": 1, "B": "zb.xpt", "C": "Variable", "D": "$domain_list", "E": "ZB"},
                3: {"A": 1, "B": "zb.xpt", "C": "Variable", "D": "variable_name", "E": "LBORRES"},
            }
            rule = {
                "Rule Type": "Variable Metadata Check", "Sensitivity": "Record",
                "Operations": [
                    {"id": "$domain_list", "name": "DOMAIN", "operator": "distinct"},
                    {"id": "$domain_is_custom", "operator": "domain_is_custom"},
                ],
                "Check": {"all": [
                    {"name": "$domain_is_custom", "operator": "equal_to", "value": True},
                    {"name": "variable_name", "operator": "is_not_contained_by",
                     "value": ["STUDYID", "DOMAIN"], "value_is_literal": True},
                    {"name": "variable_name", "operator": "prefix_is_not_contained_by", "prefix": 2,
                     "value": "$domain_list"},
                ]},
                "Outcome": {"Output Variables": ["$domain_list", "variable_name"]},
            }
            result = variable_metadata_expectation(
                rule, sheets, validation, {}, {"zb.xpt": {"domain": "ZB"}}, ["zb.xpt"], references=references,
            )
            self.assertIsNotNone(result)
            findings, conflict = result
            self.assertEqual(conflict, "")
            self.assertEqual(findings, {"zb.xpt": [{
                "variable_name": "LBORRES", "variable_order_number": 3,
                "values": {"$domain_list": ["ZB"], "variable_name": "LBORRES"},
            }]})


class AggregateAndPresenceTests(unittest.TestCase):
    def test_numeric_group_annotation_matches_the_char_source_spelling(self):
        self.assertTrue(_group_note_value_agrees(Decimal("1"), "1"))
        self.assertFalse(_group_note_value_agrees(Decimal("1"), "01"))
        self.assertFalse(_group_note_value_agrees(Decimal("1.0"), "1"))

    def test_grouped_text_distinct_sorts_members_and_projects_target_keys(self):
        table = pa.table({
            "TSGRPID": ["B", "A", "A", "C"],
            "TSPARMCD": ["z", "b", "a", None],
        })
        operation = {"id": "$values", "operator": "distinct", "name": "TSPARMCD", "group": ["TSGRPID"]}
        bindings = evaluate_operations([operation], "ts.xpt", {"ts.xpt": table}, {"ts.xpt": {"domain": "TS"}})
        self.assertEqual(bindings["$values"]["groups"], {
            ("A",): ["a", "b"], ("B",): ["z"], ("C",): [],
        })
        columns = operation_columns(bindings, table.num_rows)
        self.assertEqual(columns["$values"].values, [["z"], ["a", "b"], ["a", "b"], []])

    def test_operation_group_expectation_folds_row_scan_contributors(self):
        sheets = worksheet_table(
            "ti.xpt", ["IETESTCD", "TIVERS"],
            [("INCL01", None), ("EXCL12", None), ("INCL01", None), ("EXCL12A", None)],
        )
        validation = {
            1: validation_header(),
            2: {"A": 1, "B": "ti.xpt", "C": "Record", "D": 5, "E": "IETESTCD", "F": "INCL01"},
            3: {"A": 1, "B": "ti.xpt", "C": "Record", "D": 5, "E": "TIVERS"},
            4: {"A": 1, "B": "ti.xpt", "C": "Record", "D": 7, "E": "IETESTCD", "F": "INCL01"},
            5: {"A": 1, "B": "ti.xpt", "C": "Record", "D": 7, "E": "TIVERS"},
            6: {"A": 2, "B": "ti.xpt", "C": "Record", "D": 6, "E": "IETESTCD", "F": "EXCL12"},
            7: {"A": 2, "B": "ti.xpt", "C": "Record", "D": 6, "E": "TIVERS"},
            8: {"A": 3, "B": "ti.xpt", "C": "Record", "D": 8, "E": "IETESTCD", "F": "EXCL12A"},
            9: {"A": 3, "B": "ti.xpt", "C": "Record", "D": 8, "E": "TIVERS"},
        }
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Group", "Grouping_Variables": ["IETESTCD"],
            "Operations": [
                {"id": "$count", "operator": "record_count", "domain": "TI", "group": ["IETESTCD"]},
                {"id": "$max", "operator": "max", "name": "$count"},
            ],
            "Check": {"all": [
                {"name": "TIVERS", "operator": "exists"},
                {"name": "TIVERS", "operator": "empty"},
                {"name": "$max", "operator": "greater_than", "value": 1},
            ]},
            "Outcome": {"Output Variables": ["IETESTCD", "TIVERS"]},
        }
        findings = _operation_group_expectation(
            rule, sheets, validation, {"ti.xpt": [5, 6, 7, 8]},
            {"ti.xpt": {"domain": "TI"}}, ["ti.xpt"],
        )
        self.assertEqual(findings, {"ti.xpt": [
            {"key": {"IETESTCD": "INCL01"}, "contributors": [
                {"row_number": 1, "values": {"IETESTCD": "INCL01", "TIVERS": None}},
                {"row_number": 3, "values": {"IETESTCD": "INCL01", "TIVERS": None}},
            ]},
            {"key": {"IETESTCD": "EXCL12"}, "contributors": [
                {"row_number": 2, "values": {"IETESTCD": "EXCL12", "TIVERS": None}},
            ]},
            {"key": {"IETESTCD": "EXCL12A"}, "contributors": [
                {"row_number": 4, "values": {"IETESTCD": "EXCL12A", "TIVERS": None}},
            ]},
        ]})

    def test_domain_custom_dataset_projection_uses_boolean_note_and_no_operation_source(self):
        with tempfile.TemporaryDirectory() as temporary:
            references = library_references(Path(temporary), standard_domains=("AE",))
            sheets = worksheet_table("xa.xpt", ["STUDYID", "DOMAIN", "XATESTCD", "XASEQ"],
                                     [("S", "XA", "T", "1")])
            validation = {
                1: validation_header(),
                2: {"A": 1, "B": "xa.xpt", "C": "Dataset", "D": "N/A", "E": "dataset_name", "F": "XA"},
                3: {"A": 1, "B": "xa.xpt", "C": "Dataset", "D": "N/A", "E": "$domain_is_custom", "F": "1"},
            }
            rule = {
                "Rule Type": "Record Data", "Sensitivity": "Dataset",
                "Operations": [{"id": "$domain_is_custom", "operator": "domain_is_custom"}],
                "Check": {"all": [
                    {"name": "$domain_is_custom", "operator": "equal_to", "value": True},
                    {"any": [
                        {"all": [
                            {"name": "--TESTCD", "operator": "not_exists"},
                            {"name": "--TRT", "operator": "not_exists"},
                            {"name": "--TERM", "operator": "not_exists"},
                        ]},
                        {"any": [
                            {"name": "STUDYID", "operator": "not_exists"},
                            {"name": "USUBJID", "operator": "not_exists"},
                        ]},
                    ]},
                ]},
                "Outcome": {"Output Variables": ["dataset_name", "$domain_is_custom"]},
            }
            findings = orthogonal_dataset_expectation(
                rule, sheets, validation, {"xa.xpt": [5]}, {"xa.xpt": {"domain": "XA"}}, ["xa.xpt"],
                references=references,
            )
            self.assertEqual(findings, {"xa.xpt": [{
                "failing_row_numbers": [],
                "values": {
                    "dataset_name": {"value": "XA", "source_input_index": 0},
                    "$domain_is_custom": {"value": True, "source_input_index": None},
                },
            }]})

    def test_domain_presence_record_absent_domain_is_single_empty_row(self):
        validation = {
            1: validation_header(),
            2: {"A": 1, "B": "dm.xpt", "C": "Dataset", "D": "N/A", "E": "EX", "F": "[ABSENT]"},
        }
        rule = {
            "Rule Type": "Domain Presence Check", "Sensitivity": "Record",
            "Check": {"all": [{"name": "EX", "operator": "not_exists"}]},
            "Outcome": {"Output Variables": []},
        }
        findings = domain_presence_record_expectation(
            rule, validation, {"dm.xpt": [5]}, {"dm.xpt": {"domain": "DM"}}, ["dm.xpt"],
        )
        self.assertEqual(findings, {"dm.xpt": [{"row_number": 1, "values": {}}]})


if __name__ == "__main__":
    unittest.main()

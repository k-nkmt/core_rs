"""Regression tests for the third batch of independent published-rule comparators."""

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))

import pyarrow as pa

from published_define_expectation import _define_item_rows, define_item_expectation, define_variable_value_expectation
from published_row_eval import (
    _compare_versions, _rewrite_loinc_leaves, check_rowspace_states, evaluate_operations,
    table_rowspace, variable_metadata_expectation, variable_metadata_rowspace,
)
from published_rowspace import Column, RowSpace, TEXT


class SchemaCollectionTests(unittest.TestCase):
    def test_dataset_order_minus_and_collection_predicates(self):
        table = pa.table({"STUDYID": ["S"], "DOMAIN": ["AE"], "USUBJID": ["01"], "AESEQ": [1]})
        tables = {"ae.xpt": table}
        metadata = {"ae.xpt": {"domain": "AE"}}
        operations = [
            {"id": "$dataset", "operator": "get_column_order_from_dataset"},
            {"id": "$missing", "operator": "minus", "name": ["STUDYID", "DOMAIN", "AESEQ", "AETERM"],
             "subtract": "$dataset"},
        ]
        bindings = evaluate_operations(operations, "ae.xpt", tables, metadata)
        self.assertEqual(bindings["$dataset"]["values"], ["STUDYID", "DOMAIN", "USUBJID", "AESEQ"])
        self.assertEqual(bindings["$missing"]["values"], ["AETERM"])

        base = variable_metadata_rowspace(table)
        rowspace = base.with_columns({
            "$library": Column([["STUDYID", "DOMAIN", "USUBJID", "AESEQ"]] * base.num_rows, TEXT),
        })
        states = check_rowspace_states({"all": [
            {"name": "variable_name", "operator": "not_contains_all",
             "value": ["STUDYID", "DOMAIN", "USUBJID", "AESEQ"]},
        ]}, "AE", rowspace)
        self.assertEqual(states, [False] * table.num_columns)
        states = check_rowspace_states({"all": [
            {"name": "variable_name", "operator": "shares_no_elements_with", "value": ["XX"]},
        ]}, "AE", rowspace)
        self.assertEqual(states, [True] * table.num_columns)
        states = check_rowspace_states({"all": [
            {"name": "$dataset", "operator": "is_not_ordered_subset_of", "value": "$library"},
        ]}, "AE", rowspace.with_columns({
            "$dataset": Column([["STUDYID", "USUBJID", "DOMAIN", "AESEQ"]] * rowspace.num_rows, TEXT),
        }))
        self.assertEqual(states, [True] * table.num_columns)

    def test_set_algebra_dedupes_right_intersect_and_uses_row_scan_empty_contract(self):
        def run(operator, left, right, rows=1, row_scan=False, case_sensitive=True):
            table = pa.table({"A": pa.array([None] * rows, type=pa.string())})
            operation = {"id": "$out", "operator": operator, "name": left, "subtract": right,
                         "case_sensitive": case_sensitive}
            bindings = evaluate_operations([operation], "a.xpt", {"a.xpt": table},
                                           {"a.xpt": {"domain": "A"}}, row_scan=row_scan)
            return bindings["$out"]["values"]

        self.assertEqual(run("intersect", ["aa", "aa"], ["aa", "aa"]), ["aa"])
        self.assertEqual(run("intersect", ["aa"], ["AA"], case_sensitive=False), ["AA"])
        self.assertEqual(run("minus", ["aa", "AA", "bb"], [], case_sensitive=False), ["AA", "BB"])
        self.assertEqual(run("minus", ["A", "B"], ["A"], rows=0, row_scan=True), [])
        self.assertEqual(run("minus", ["A", "B"], ["A"], rows=0, row_scan=False), ["B"])


    def test_library_variable_operations_use_ig_then_model_order(self):
        ig = {"classes": [{"name": "Findings", "datasets": [{
            "name": "AE", "datasetVariables": [
                {"name": "AETERM", "core": "Exp", "role": "Topic", "ordinal": "2"},
                {"name": "AESEQ", "core": "Req", "role": "Identifier", "ordinal": "1"},
            ],
        }]}]}
        model = {
            "datasets": [{"name": "AE", "datasetVariables": [],
                          "_links": {"parentClass": {"title": "Findings"}}}],
            "classes": [
                {"name": "GENERAL OBSERVATIONS", "classVariables": [
                    {"name": "STUDYID", "role": "Identifier", "ordinal": "1"},
                    {"name": "--DTC", "role": "Timing", "ordinal": "2"},
                ]},
                {"name": "FINDINGS", "classVariables": [
                    {"name": "--TESTCD", "role": "Topic", "core": "Req", "ordinal": "1"},
                ]},
            ],
        }
        table = pa.table({"STUDYID": ["S"]})
        operations = [
            {"id": "$expected", "operator": "expected_variables"},
            {"id": "$required", "operator": "required_variables"},
            {"id": "$topics", "operator": "get_model_filtered_variables",
             "key_name": "role", "key_value": "Topic"},
        ]
        bindings = evaluate_operations(operations, "ae.xpt", {"ae.xpt": table},
                                       {"ae.xpt": {"domain": "AE"}}, ig=ig, model=model)
        self.assertEqual(bindings["$expected"]["values"], ["AETERM"])
        self.assertEqual(bindings["$required"]["values"], ["AESEQ", "STUDYID", "AETESTCD"])
        self.assertEqual(bindings["$topics"]["values"], ["AETESTCD"])

    def test_library_variable_projection_contains_submitted_and_joined_types(self):
        table = pa.table({"AETERM": ["x"], "AESEQ": [1]})
        lookup = {"AETERM": {"label": "Reported Term", "simpleDatatype": "Char",
                             "role": "Topic", "core": "Req", "ordinal": "4"},
                  "AESEQ": {"label": "Sequence Number", "simpleDatatype": "Num",
                            "role": "Identifier", "core": "Req", "ordinal": "3"}}.get
        rowspace = variable_metadata_rowspace(table, lookup)
        self.assertEqual(rowspace.columns["variable_data_type"].values, ["Char", "Num"])
        self.assertEqual(rowspace.columns["library_variable_label"].values,
                         ["Reported Term", "Sequence Number"])
        self.assertEqual(rowspace.columns["library_variable_order_number"].values, [4, 3])


class ExternalDictionaryTests(unittest.TestCase):
    def test_dotted_versions_compare_numerically(self):
        self.assertLess(_compare_versions("2.74", "2.82"), 0)
        self.assertLess(_compare_versions("2.7", "2.7.1"), 0)
        self.assertEqual(_compare_versions("02.74", "2.74"), 0)
        self.assertLess(_compare_versions("2.9", "2.10"), 0)

    def test_decimal_data_strings_are_not_reinterpreted_as_binding_versions(self):
        rowspace = RowSpace({
            "LBORNRLO": Column(["29.89"], TEXT),
            "LBORNRHI": Column(["29.9"], TEXT),
        }, 1)
        leaf = {"all": [{
            "name": "--ORNRHI", "operator": "less_than_or_equal_to", "value": "--ORNRLO",
        }]}
        self.assertEqual(check_rowspace_states(leaf, "LB", rowspace), [False])

    def test_operation_binding_versions_compare_numerically(self):
        rowspace = RowSpace({
            "$define_loinc_version": Column(["2.82"], TEXT),
            "$dict_loinc_version": Column(["2.74"], TEXT),
        }, 1)
        leaf = {"all": [{
            "name": "$define_loinc_version", "operator": "greater_than", "value": "$dict_loinc_version",
        }]}
        self.assertEqual(check_rowspace_states(leaf, "LB", rowspace), [True])

    def test_loinc_lookup_status_and_version_filters(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            csv_path = root / "Loinc.csv"
            csv_path.write_text(
                "LOINC_NUM,COMPONENT,STATUS,VersionLastChanged\n"
                "1-1,Term,ACTIVE,2.74\n"
                "2-2,Old,DEPRECATED,2.82\n"
            )
            references = [{"id": "loinc-2.82", "files": [str(csv_path)]}]
            table = pa.table({"LBLOINC": ["1-1", "2-2", "missing", None]})
            rowspace = table_rowspace(table, {})
            rewritten, additions = _rewrite_loinc_leaves({"any": [
                {"name": "--LOINC", "operator": "is_valid_loinc_code_reference",
                 "filter_attribute": "status", "filter_value": "DEPRECATED"},
                {"name": "--LOINC", "operator": "is_not_valid_loinc_code_reference",
                 "filter_attribute": "version", "filter_value": "2.74"},
            ]}, "LB", rowspace, references)
            self.assertEqual(len(additions), 2)
            self.assertEqual(sorted(additions.values()), [
                [0, 1, 0, 0],  # status=DEPRECATED is the violating positive lookup
                [0, 1, 1, 1],  # not valid at the 2.74 cutoff: missing, absent, or later
            ])
            self.assertEqual(rewritten["any"][0]["value"], 1)


class DefineItemTests(unittest.TestCase):
    def test_item_rows_preserve_itemref_order_and_join_coded_values(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "define.xml"
            path.write_text('''<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3">
 <MetaDataVersion OID="M">
  <ItemGroupDef OID="IG.DM" Name="DM">
   <ItemRef ItemOID="IT.DM.RACE" OrderNumber="2"/>
   <ItemRef ItemOID="IT.DM.ETHNIC" OrderNumber="1"/>
  </ItemGroupDef>
  <ItemDef OID="IT.DM.RACE" Name="RACE"><CodeListRef CodeListOID="CL.RACE"/></ItemDef>
  <ItemDef OID="IT.DM.ETHNIC" Name="ETHNIC"/>
  <CodeList OID="CL.RACE">
   <EnumeratedItem CodedValue="ASIAN"/><CodeListItem CodedValue="BLACK"/>
   <EnumeratedItem CodedValue="WHITE"/>
  </CodeList>
 </MetaDataVersion>
</ODM>''')
            rows = _define_item_rows(str(path))["DM"]
            self.assertEqual([row["define_variable_name"] for row in rows], ["RACE", "ETHNIC"])
            self.assertEqual(rows[0]["define_variable_codelist_coded_values"], "ASIAN,BLACK,WHITE")
            self.assertIsNone(rows[1]["define_variable_codelist_coded_values"])
            self.assertEqual(rows[0]["define_origin"], {
                "item_group_oid": "IG.DM", "item_oid": "IT.DM.RACE",
            })


def worksheet_table(filename, columns):
    return {
        "Datasets": {1: {"A": "Filename"}, 2: {"A": filename}},
        filename: {
            1: {chr(ord("A") + index): name for index, name in enumerate(columns)},
            2: {chr(ord("A") + index): name for index, name in enumerate(columns)},
            3: {chr(ord("A") + index): "Char" for index, _name in enumerate(columns)},
        },
    }


class IndependentExpectationShapeTests(unittest.TestCase):
    def test_dataset_variable_metadata_nested_finding_shape(self):
        sheets = worksheet_table("xx.xpt", ["STUDYID", "VERYLONGV"])
        validation = {
            1: {"A": "Error group", "B": "Sheet", "C": "Error level", "D": "Variable", "E": "Error value"},
            2: {"A": 1, "B": "xx.xpt", "C": "Dataset", "D": "variable_name", "E": "VERYLONGV"},
        }
        rule = {
            "Rule Type": "Variable Metadata Check", "Sensitivity": "Dataset",
            "Check": {"all": [{"name": "variable_name", "operator": "longer_than", "value": 8}]},
            "Outcome": {"Output Variables": ["variable_name"]},
        }
        result = variable_metadata_expectation(rule, sheets, validation, {}, {"xx.xpt": {"domain": "XX"}}, ["xx.xpt"])
        self.assertIsNotNone(result)
        findings, conflict = result
        self.assertEqual(conflict, "")
        self.assertEqual(findings, {"xx.xpt": [{
            "failing_row_numbers": [], "values": {}, "variable_findings": [{
                "variable_name": "VERYLONGV", "variable_order_number": 2,
                "values": {"variable_name": "VERYLONGV"},
            }],
        }]})

    def test_define_item_expectation_preserves_independent_row_order_and_values(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "define.xml"
            path.write_text('''<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3">
 <MetaDataVersion OID="M">
  <ItemGroupDef OID="IG.DM" Name="DM">
   <ItemRef ItemOID="IT.DM.RACE"/><ItemRef ItemOID="IT.DM.ETHNIC"/>
  </ItemGroupDef>
  <ItemDef OID="IT.DM.RACE" Name="RACE"><CodeListRef CodeListOID="CL.RACE"/></ItemDef>
  <ItemDef OID="IT.DM.ETHNIC" Name="ETHNIC"/>
  <CodeList OID="CL.RACE"><CodeListItem CodedValue="ASIAN"/><CodeListItem CodedValue="WHITE"/></CodeList>
 </MetaDataVersion>
</ODM>''')
            validation = {
                1: {"A": "Error group", "B": "Sheet", "C": "Error level", "D": "Variable", "E": "Error value"},
                2: {"A": 1, "B": "dm.xpt", "C": "Variable", "D": "define_variable_name", "E": "RACE"},
                3: {"A": 1, "B": "dm.xpt", "C": "Variable", "D": "define_variable_codelist_coded_values", "E": "ASIAN,WHITE"},
            }
            rule = {
                "Rule Type": "Define Item Metadata Check", "Sensitivity": "Record",
                "Check": {"all": [{"name": "define_variable_codelist_coded_values", "operator": "non_empty"}]},
                "Outcome": {"Output Variables": ["define_variable_name", "define_variable_codelist_coded_values"]},
            }
            result = define_item_expectation(rule, {}, validation, {}, {"dm.xpt": {"domain": "DM"}}, ["dm.xpt"],
                                             [{"id": "define", "files": [str(path)]}])
            self.assertIsNotNone(result)
            findings, conflict = result
            self.assertEqual(conflict, "")
            self.assertEqual(findings, {"dm.xpt": [{
                "variable_name": "RACE", "variable_order_number": 1,
                "values": {"define_variable_name": "RACE",
                           "define_variable_codelist_coded_values": "ASIAN,WHITE"},
                "define_origin": {"item_group_oid": "IG.DM", "item_oid": "IT.DM.RACE"},
            }]})

    def test_define_variable_value_expectation_projects_uncollected_nonempty_cells(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "define.xml"
            path.write_text('''<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
 <MetaDataVersion OID="M">
  <ItemGroupDef OID="IG.EC" Name="EC"><ItemRef ItemOID="IT.EC.ECDUR"/></ItemGroupDef>
  <ItemDef OID="IT.EC.ECDUR" Name="ECDUR"><def:Origin Type="Derived"/></ItemDef>
 </MetaDataVersion>
</ODM>''')
            sheets = worksheet_table("ec.xpt", ["ECDUR"])
            sheets["ec.xpt"][5] = {"A": "PT1H"}
            validation = {
                1: {"A": "Error group", "B": "Sheet", "C": "Row num", "D": "Variable", "E": "Error value"},
                2: {"A": 1, "B": "ec.xpt", "C": "N/A", "D": "variable_name", "E": "ECDUR"},
                3: {"A": 1, "B": "ec.xpt", "C": "N/A", "D": "variable_value", "E": "PT1H"},
                4: {"A": 1, "B": "ec.xpt", "C": "N/A", "D": "define_variable_is_collected", "E": "False"},
            }
            rule = {
                "Rule Type": "Value Check against Define XML Variable", "Sensitivity": "Record",
                "Operations": [{"id": "$dur_collected", "name": "--DUR", "operator": "define_variable_metadata",
                                "attribute_name": "define_variable_is_collected"}],
                "Check": {"all": [
                    {"name": "variable_name", "operator": "suffix_equal_to", "suffix": 3,
                     "value": "DUR", "value_is_literal": True},
                    {"name": "variable_value", "operator": "non_empty"},
                    {"name": "$dur_collected", "operator": "equal_to", "value": "False", "value_is_literal": True},
                ]},
                "Outcome": {"Output Variables": ["variable_name", "variable_value", "define_variable_is_collected"]},
            }
            findings = define_variable_value_expectation(
                rule, sheets, validation, {}, {"ec.xpt": {"domain": "EC"}}, ["ec.xpt"],
                [{"id": "define", "files": [str(path)]}],
            )
            self.assertEqual(findings, {"ec.xpt": [{
                "row_number": 1, "variable_name": "ECDUR",
                "values": {"variable_name": "ECDUR", "variable_value": "PT1H",
                           "define_variable_is_collected": False},
            }]})


if __name__ == "__main__":
    unittest.main()

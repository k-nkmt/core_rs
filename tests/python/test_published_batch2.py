"""Regression tests for the second batch of independent published-rule comparators."""

import json
import sys
import tempfile
import unittest
from decimal import Decimal
from pathlib import Path
from xml.etree import ElementTree as ET

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))

import pyarrow as pa

from published_define_expectation import define_contents_expectation
from published_join_expectation import _relrec_pairs, orthogonal_joined_record_expectation, orthogonal_joined_record_outcomes, orthogonal_supp_record_expectation
from published_row_eval import _ct_context, check_rowspace_states, evaluate_operations, table_rowspace


def write_ct(directory, package, codelists):
    path = Path(directory) / f"{package}.json"
    path.write_text(json.dumps({
        "version": package.removeprefix("sdtmct-"),
        "codelists": [{
            "conceptId": code,
            "submissionValue": submission,
            "extensible": "true",
            "terms": [{"conceptId": f"{code}T{index}", "submissionValue": value} for index, value in enumerate(values, 1)],
        } for code, submission, values in codelists],
    }))
    return {"id": package, "files": [str(path)]}


def library_sheets(*versions):
    rows = {1: {"A": "Product", "B": "Version"}, 2: {"A": "sdtmig", "B": "3-4"}}
    for row, version in enumerate(versions, 3):
        rows[row] = {"A": "sdtmct", "B": version}
    return {"Library": rows}


def minimal_library():
    def variable(name, label=None, role=None):
        result = {"name": name, "ordinal": "1"}
        if label is not None:
            result["label"] = label
        if role is not None:
            result["role"] = role
        return result
    ig = {"classes": [{"name": "Events", "datasets": [{"name": "AE", "datasetVariables": [
        variable("AETERM", "Reported Term for the Adverse Event", "Variable Qualifier"),
        variable("AESEV", "Severity/Intensity", "Variable Qualifier"),
    ]}]}]}
    model = {"classes": [{"name": "Events", "datasets": [{"name": "AE", "datasetVariables": [
        variable("STUDYID"), variable("--TERM"), variable("--SEV"),
    ]}]}]}
    return ig, model


class OperationBindingTests(unittest.TestCase):
    def test_valid_codelist_dates_reads_family_and_rejects_empty_selection(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "catalog.json"
            path.write_text(json.dumps({"package_ids": [
                "define-xmlct-2024-01-01", "sdtmct-2023-12-15",
                "sdtmct-2024-03-29", "sdtmct-2024-03-29",
            ]}))
            references = [{"id": "ct-package-id-catalog", "files": [str(path)]}]
            tables = {"ts.xpt": pa.table({"TSVCDVER": ["2024-03-29"]})}
            metadata = {"ts.xpt": {"domain": "TS"}}
            operation = {"operator": "valid_codelist_dates", "id": "$dates",
                         "ct_package_types": ["SDTM"]}
            bindings = evaluate_operations([operation], "ts.xpt", tables, metadata,
                                           references=references)
            self.assertEqual(bindings["$dates"], {"kind": "list", "values": ["2023-12-15", "2024-03-29"]})
            empty = dict(operation, ct_package_types=[])
            bindings = evaluate_operations([empty], "ts.xpt", tables, metadata,
                                           references=references)
            self.assertEqual(bindings["$dates"], {"kind": "list", "values": []})
            broken = dict(operation, id=None)
            self.assertIsNone(evaluate_operations([broken], "ts.xpt", tables, metadata,
                                                  references=references))
            path.write_text(json.dumps({"package_ids": ["sdtmct-2024-02-30"]}))
            self.assertIsNone(evaluate_operations([operation], "ts.xpt", tables, metadata,
                                                  references=references))

    def test_row_keyed_ct_uses_exact_registered_date_and_library_fallback(self):
        with tempfile.TemporaryDirectory() as temporary:
            old = write_ct(temporary, "sdtmct-2024-09-27", [("C1", "X", ["OLD"])])
            new = write_ct(temporary, "sdtmct-2025-03-28", [("C1", "X", ["NEW"])])
            ct = _ct_context(library_sheets("2024-09-27"), [old, new])
            target = pa.table({"VER": ["2025-03-28", "missing", None]})
            bindings = evaluate_operations([{
                "operator": "get_codelist_attributes", "id": "$terms", "name": "X",
                "version": "VER", "ct_attribute": "Term Signification",
            }], "x.xpt", {"x.xpt": target}, {"x.xpt": {"domain": "X"}}, ct=ct)
            self.assertEqual(bindings["$terms"], {
                "kind": "row_lists", "values": [["NEW"], ["OLD"], ["OLD"]],
            })
            target = pa.table({"VER": ["SDTMCT-2025-03-28"]})
            bindings = evaluate_operations([{
                "operator": "get_codelist_attributes", "id": "$terms", "name": "X",
                "version": "VER", "ct_attribute": "Term Signification",
            }], "x.xpt", {"x.xpt": target}, {"x.xpt": {"domain": "X"}}, ct=ct)
            self.assertEqual(bindings["$terms"]["values"], [["NEW"]])

    def test_parent_model_order_and_label_referenced_rows(self):
        ig, model = minimal_library()
        tables = {"suppae.xpt": pa.table({"FATEST": [
            "Reported Term for the Adverse Event", "Severity/Intensity", None]})}
        metadata = {"suppae.xpt": {"domain": "SUPPAE", "class": "RELATIONSHIP",
                                   "derived_attributes": {"parent_domain": {"value": "AE"}}}}
        order = {"operator": "get_parent_model_column_order", "id": "$order"}
        names = {"operator": "label_referenced_variable_metadata", "id": "$names",
                 "name": "FATEST", "attribute_name": "name"}
        roles = {"operator": "label_referenced_variable_metadata", "id": "$roles",
                 "name": "FATEST", "attribute_name": "role"}
        bindings = evaluate_operations([order, names, roles], "suppae.xpt", tables, metadata,
                                       ig=ig, model=model)
        self.assertEqual(bindings["$order"]["values"], ["STUDYID", "AETERM", "AESEV"])
        self.assertEqual(bindings["$names"]["values"], [["AETERM"], ["AESEV"], []])
        self.assertEqual(bindings["$roles"]["values"], [
            ["Variable Qualifier"], ["Variable Qualifier"], []])

        rowspace = table_rowspace(tables["suppae.xpt"], bindings)
        states = check_rowspace_states({"all": [
            {"name": "FATEST", "operator": "is_not_substring_of", "value": "$names"},
        ]}, "SUPPAE", rowspace)
        self.assertEqual(states, [True, True, False])


def sheet(headers, rows):
    result = {1: dict(zip("ABCDEFGHIJ", headers)), 2: {},
              3: dict(zip("ABCDEFGHIJ", ["Char"] * len(headers)))}
    for row_number, row in enumerate(rows, 5):
        result[row_number] = dict(zip("ABCDEFGHIJ", row))
    return result


class JoinComparatorTests(unittest.TestCase):
    def test_missing_supplemental_table_is_an_empty_pivot(self):
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "ae.xpt"}},
            "ae.xpt": sheet(["STUDYID", "USUBJID", "AESEQ", "AETERM"],
                            [["S", "01", Decimal(1), "EVENT"]]),
        }
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["AE"]}},
            "Match Datasets": [{"Name": "SUPPAE", "Keys": ["USUBJID"]}],
            "Check": {"all": [{"name": "AETRTEM", "operator": "not_exists"}]},
            "Outcome": {"Output Variables": ["AETRTEM"]},
        }
        metadata = {"ae.xpt": {"domain": "AE", "class": "EVENTS"}}
        validation = {1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
                      2: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 5, "AETRTEM", "[ABSENT]")))}
        expectation = orthogonal_supp_record_expectation(
            rule, sheets, validation, {"ae.xpt": [5]}, metadata, ["ae.xpt"])
        self.assertIsNotNone(expectation)
        self.assertEqual(expectation[0]["ae.xpt"], [{"row_number": 1, "values": {"AETRTEM": "Not in dataset"}}])

    def test_relrec_pairs_ignore_unrelated_lazy_idvar_holes(self):
        ae = pa.table({"STUDYID": ["S"], "USUBJID": ["01"], "AEGRPID": ["G1"]})
        fa = pa.table({"STUDYID": ["S"], "USUBJID": ["01"], "FAGRPID": ["G1"]})
        relrec = pa.table({
            "STUDYID": ["S", "S", "S", "S"],
            "USUBJID": ["01", "01", "01", "01"],
            "RDOMAIN": ["AE", "FA", "EX", "FA"],
            "IDVAR": ["AEGRPID", "FAGRPID", "EXLNKID", "FALNKID"],
            "IDVARVAL": ["G1", "G1", "X1", "X1"],
            "RELID": ["1", "1", "2", "2"],
        })
        self.assertEqual(_relrec_pairs(ae, fa, relrec, "AE", "FA"), [(0, 0)])

    def test_joined_skip_is_preserved_for_an_all_indeterminate_table(self):
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "dm.xpt"}, 3: {"A": "ae.xpt"}},
            "dm.xpt": sheet(["USUBJID"], [["01"]]),
            "ae.xpt": sheet(["USUBJID", "AEDTC"], [["01", "2024-01-01"]]),
        }
        rule = {
            "Rule Type": "Record Data", "Sensitivity": "Record",
            "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["ALL"]}},
            "Match Datasets": [{"Name": "DM", "Keys": ["USUBJID"]}],
            "Check": {"all": [{"name": "--DTC", "operator": "non_empty"}]},
        }
        outcomes, states = orthogonal_joined_record_outcomes(
            rule, sheets, {"dm.xpt": {"domain": "DM"}, "ae.xpt": {"domain": "AE"}},
            ["dm.xpt", "ae.xpt"])
        self.assertEqual(outcomes, {"dm.xpt": "skip", "ae.xpt": "fail"})
        self.assertEqual(states, {"ae.xpt": [1]})

        rule["Outcome"] = {"Output Variables": ["--DTC"]}
        validation = {1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
                      2: dict(zip("ABCDEF", (1, "ae.xpt", "Record", 5, "AEDTC", "2024-01-01")))}
        expectation = orthogonal_joined_record_expectation(
            rule, sheets, validation, {"dm.xpt": [5], "ae.xpt": [5]},
            {"dm.xpt": {"domain": "DM"}, "ae.xpt": {"domain": "AE"}}, ["dm.xpt", "ae.xpt"])
        self.assertEqual(expectation[0], {
            "ae.xpt": [{"row_number": 1, "values": {"AEDTC": "2024-01-01"}}],
        })


class DefineContentsComparatorTests(unittest.TestCase):
    def write_define(self, body):
        temporary = tempfile.TemporaryDirectory()
        path = Path(temporary.name) / "define.xml"
        path.write_text("""<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
 <Study OID="S"><MetaDataVersion OID="M" def:DefineVersion="2.1.0">%s</MetaDataVersion></Study>
</ODM>""" % body)
        return temporary, ET.parse(path)

    def test_record_key_sequence_projects_duplicate_rows(self):
        temporary, tree = self.write_define("""
<ItemGroupDef OID="IG.AE" Name="AE">
 <ItemRef ItemOID="IT.AE.AESEQ" OrderNumber="1" KeySequence="2"/>
 <ItemRef ItemOID="IT.AE.STUDYID" OrderNumber="2" KeySequence="1"/>
</ItemGroupDef><ItemDef OID="IT.AE.AESEQ" Name="AESEQ"/><ItemDef OID="IT.AE.STUDYID" Name="STUDYID"/>""")
        self.addCleanup(temporary.cleanup)
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "ae.xpt"}},
                  "ae.xpt": sheet(["STUDYID", "AESEQ"], [["S1", "1"], ["S1", "1"], ["S2", "1"]])}
        rule = {"Rule Type": "Dataset Contents Check against Define XML", "Sensitivity": "Record",
                "Outcome": {"Output Variables": ["define_dataset_key_sequence", "define_key_sequence_is_unique"]},
                "Check": {"all": [
                    {"name": "define_key_sequence_is_unique", "operator": "equal_to", "value": False}]}}
        validation = {1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
                      2: dict(zip("ABCDEF", (1, "ae.xpt", "Variable", 5, "define_key_sequence_is_unique", "False"))),
                      3: dict(zip("ABCDEF", (1, "ae.xpt", "Variable", 5, "define_dataset_key_sequence", "STUDYID,AESEQ"))),
                      4: dict(zip("ABCDEF", (2, "ae.xpt", "Variable", 6, "define_key_sequence_is_unique", "False"))),
                      5: dict(zip("ABCDEF", (2, "ae.xpt", "Variable", 6, "define_dataset_key_sequence", "STUDYID,AESEQ")))}
        references = [{"id": "define", "files": [str(Path(temporary.name) / "define.xml")]}]
        expectation = define_contents_expectation(rule, sheets, validation, {"ae.xpt": [5, 6, 7]},
                                                  {"ae.xpt": {"domain": "AE"}}, ["ae.xpt"], references)
        self.assertEqual(expectation["ae.xpt"], [
            {"row_number": 1, "values": {"define_dataset_key_sequence": "STUDYID,AESEQ", "define_key_sequence_is_unique": False}},
            {"row_number": 2, "values": {"define_dataset_key_sequence": "STUDYID,AESEQ", "define_key_sequence_is_unique": False}},
        ])

    def test_record_key_sequence_includes_supplemental_qval_keys(self):
        temporary, tree = self.write_define("""
<ItemGroupDef OID="IG.AE" Name="AE">
 <ItemRef ItemOID="IT.AE.STUDYID" OrderNumber="1" KeySequence="1"/>
</ItemGroupDef>
<ItemGroupDef OID="IG.SUPPAE" Name="SUPPAE">
 <ItemRef ItemOID="IT.SUPPAE.QVAL" OrderNumber="1"/>
</ItemGroupDef>
<ItemDef OID="IT.AE.STUDYID" Name="STUDYID"/>
<ItemDef OID="IT.SUPPAE.QVAL" Name="QVAL"><def:ValueListRef ValueListOID="VL.SUPPAE"/></ItemDef>
<ItemDef OID="IT.SUPPAE.QVAL.AETRTEM" Name="AETRTEM"/>
<ValueListDef OID="VL.SUPPAE"><ItemRef ItemOID="IT.SUPPAE.QVAL.AETRTEM" KeySequence="4"/></ValueListDef>""")
        self.addCleanup(temporary.cleanup)
        sheets = {
            "Datasets": {1: {"A": "Filename"}, 2: {"A": "ae.xpt"}, 3: {"A": "suppae.xpt"}},
            "ae.xpt": sheet(["STUDYID", "USUBJID", "AESEQ"], [
                ["S", "01", "1"], ["S", "01", "2"], ["S", "02", "3"],
            ]),
            "suppae.xpt": sheet(["STUDYID", "RDOMAIN", "USUBJID", "IDVAR", "IDVARVAL", "QNAM", "QVAL"], [
                ["S", "AE", "01", "AESEQ", "1", "AETRTEM", "X"],
                ["S", "AE", "01", "AESEQ", "2", "AETRTEM", "X"],
                ["S", "AE", "02", "AESEQ", "3", "AETRTEM", "Y"],
            ]),
        }
        rule = {"Rule Type": "Dataset Contents Check against Define XML", "Sensitivity": "Record",
                "Outcome": {"Output Variables": ["define_dataset_key_sequence", "define_key_sequence_is_unique"]},
                "Check": {"all": [
                    {"name": "define_key_sequence_is_unique", "operator": "equal_to", "value": False}]}}
        validation = {1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
                      2: dict(zip("ABCDEF", (1, "ae.xpt", "Variable", 5, "define_key_sequence_is_unique", "False"))),
                      3: dict(zip("ABCDEF", (1, "ae.xpt", "Variable", 5, "define_dataset_key_sequence", "STUDYID,AETRTEM"))),
                      4: dict(zip("ABCDEF", (2, "ae.xpt", "Variable", 6, "define_key_sequence_is_unique", "False"))),
                      5: dict(zip("ABCDEF", (2, "ae.xpt", "Variable", 6, "define_dataset_key_sequence", "STUDYID,AETRTEM")))}
        metadata = {
            "ae.xpt": {"domain": "AE"},
            "suppae.xpt": {"domain": "SUPPAE", "derived_attributes": {
                "dataset_kind": {"value": "supplemental"},
                "parent_domain": {"value": "AE"},
            }},
        }
        references = [{"id": "define", "files": [str(Path(temporary.name) / "define.xml")]}]
        expectation = define_contents_expectation(rule, sheets, validation, {"ae.xpt": [5, 6, 7]},
                                                  metadata, ["ae.xpt"], references)
        self.assertEqual(expectation["ae.xpt"], [
            {"row_number": 1, "values": {"define_dataset_key_sequence": "STUDYID,AETRTEM", "define_key_sequence_is_unique": False}},
            {"row_number": 2, "values": {"define_dataset_key_sequence": "STUDYID,AETRTEM", "define_key_sequence_is_unique": False}},
        ])

    def test_dataset_custom_class_and_absent_term_output(self):
        temporary, tree = self.write_define("""
<ItemGroupDef OID="IG.ZZ" Name="ZZ" def:IsNonStandard="Yes">
 <def:Class Name="EVENTS"/><ItemRef ItemOID="IT.ZZ.ZZORRES" OrderNumber="1"/>
</ItemGroupDef><ItemDef OID="IT.ZZ.ZZORRES" Name="ZZORRES"/>""")
        self.addCleanup(temporary.cleanup)
        ig_path = Path(temporary.name) / "ig.json"
        ig_path.write_text(json.dumps({"classes": []}))
        sheets = {"Datasets": {1: {"A": "Filename"}, 2: {"A": "zz.xpt"}},
                  "zz.xpt": sheet(["DOMAIN", "ZZORRES"], [["ZZ", "VALUE"]])}
        rule = {"Rule Type": "Dataset Contents Check against Define XML", "Sensitivity": "Dataset",
                "Operations": [{"id": "$domain_is_custom", "operator": "domain_is_custom"}],
                "Outcome": {"Output Variables": ["domain", "--TERM", "define_dataset_class"]},
                "Check": {"all": [
                    {"name": "$domain_is_custom", "operator": "equal_to", "value": True},
                    {"name": "define_dataset_class", "operator": "equal_to", "value": "EVENTS", "value_is_literal": True},
                    {"name": "--TERM", "operator": "not_exists"}]}}
        validation = {1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
                      2: dict(zip("ABCDEF", (1, "zz.xpt", "Dataset", "N/A", "ZZTERM", "[ABSENT]"))),
                      3: dict(zip("ABCDEF", (1, "zz.xpt", "Dataset", "N/A", "define_dataset_class", "EVENTS"))),
                      4: dict(zip("ABCDEF", (1, "zz.xpt", "Dataset", "N/A", "domain", "ZZ")))}
        references = [
            {"id": "define", "files": [str(Path(temporary.name) / "define.xml")]},
            {"id": "sdtmig-3-4", "files": [str(ig_path)]},
        ]
        expectation = define_contents_expectation(rule, sheets, validation, {"zz.xpt": [5]},
                                                  {"zz.xpt": {"domain": "ZZ"}}, ["zz.xpt"], references)
        self.assertEqual(expectation["zz.xpt"][0]["values"]["ZZTERM"]["value"], "Not in dataset")
        self.assertEqual(expectation["zz.xpt"][0]["values"]["define_dataset_class"]["value"], "EVENTS")


if __name__ == "__main__":
    unittest.main()

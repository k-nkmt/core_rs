"""Python API: Define-XML 2.1 multi-IG resolution through
`ReferenceData(additional_libraries=...)`."""

import json
import unittest

import pyarrow as pa

from core_rs import DefineMetadata, LibraryMetadata, ReferenceData, evaluate_rule

DEFINE_XML = """<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
<def:Standards>
  <def:Standard OID="STD.1" Name="STDTMIG" Type="IG" Version="3.4"/>
  <def:Standard OID="STD.2" Name="SDTMIG-MD" Type="IG" Version="1.0"/>
</def:Standards>
<ItemGroupDef OID="IG.DM" Name="DM" def:StandardOID="STD.1"/>
<ItemGroupDef OID="IG.MD" Name="MD" def:StandardOID="STD.2"/>
</MetaDataVersion></Study></ODM>"""

SDTM_JSON = json.dumps(
    {
        "version": "3.4",
        "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
        "classes": [
            {
                "name": "Special-Purpose",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "DM",
                        "ordinal": "1",
                        "datasetVariables": [
                            {"name": "STUDYID", "ordinal": "1", "core": "Req"}
                        ],
                    }
                ],
            }
        ],
    }
)

MD_JSON = json.dumps(
    {
        "version": "1.0",
        "_links": {"self": {"href": "/mdr/sdtmig-md/1-0"}},
        "classes": [
            {
                "name": "Findings",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "MD",
                        "ordinal": "1",
                        "datasetVariables": [
                            {"name": "MDTEST", "ordinal": "1", "core": "Req"}
                        ],
                    }
                ],
            }
        ],
    }
)

RULE = """Core: {Id: MULTIIG, Version: "1", Status: Draft}
Description: multi-IG probe
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Variable Metadata Check against Library Metadata
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Check:
  all:
    - name: library_variable_name
      operator: empty
Outcome:
  Message: unresolved library variable
  Output Variables: [variable_name]
"""


def table(field_name, dataset_name):
    schema = pa.schema(
        [pa.field(field_name, pa.string())],
        metadata={b"name": dataset_name.encode(), b"domain": dataset_name.encode()},
    )
    return pa.Table.from_arrays([pa.array([], type=pa.string())], schema=schema)


def libraries():
    return (
        LibraryMetadata.from_json("sdtmig", "3.4", SDTM_JSON),
        LibraryMetadata.from_json("sdtmig-md", "1.0", MD_JSON),
    )


class MultiIgReferenceTest(unittest.TestCase):
    def test_evaluate_rule_uses_each_tables_define_selected_ig(self):
        default, additional = libraries()
        references = ReferenceData(
            define=DefineMetadata.from_xml(DEFINE_XML),
            library=default,
            additional_libraries=[additional],
        )
        result = evaluate_rule(RULE, [table("STUDYID", "DM"), table("MDTEST", "MD")], references=references)
        self.assertEqual(result.status, "accepted")
        self.assertEqual(len(result.reports), 2)
        for report in result.reports:
            self.assertEqual((report.status, report.outcome), ("succeeded", "pass"))

    def test_missing_referenced_ig_is_incomplete_without_default(self):
        _default, additional = libraries()
        references = ReferenceData(
            define=DefineMetadata.from_xml(DEFINE_XML),
            additional_libraries=[additional],
        )
        result = evaluate_rule(RULE, [table("STUDYID", "DM")], references=references)
        (report,) = result.reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_library")
        self.assertIn("sdtmig", report.diagnostic.message)
        self.assertIn("3.4", report.diagnostic.message)

    def test_duplicate_normalized_library_key_raises_value_error(self):
        first, _additional = libraries()
        duplicate = LibraryMetadata.from_json("SDTMIG", "3-4", SDTM_JSON)
        with self.assertRaisesRegex(ValueError, "sdtmig.*3.4"):
            ReferenceData(library=first, additional_libraries=[duplicate])


if __name__ == "__main__":
    unittest.main()

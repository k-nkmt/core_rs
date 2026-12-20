"""`Sensitivity: Study` `Record Data` checks through the public
Python API — CORE-900002 reduced (the absent `define.xml` reports a
single `missing_define_xml` `StudyFinding`) and CORE-900001 reduced
(the Trial Design `minus` result reports `missing_trial_design_datasets`
with the typed ordered `domains` list beside the `$id` output)."""

import unittest

import pyarrow as pa

from core_rs import (
    DefineMetadata,
    LibraryMetadata,
    ReferenceData,
    evaluate_rule,
)

from case_runner import table_with_attributes


DEFINE_ABSENT_YAML = """\
Core: {Id: TESTSTUDY1, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: FDA
Rule Type: Record Data
Sensitivity: Study
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: Missing Define-XML document.
Check:
  all:
    - name: define.xml
      operator: not_exists
"""

TRIAL_DESIGN_YAML = """\
Core: {Id: TESTSTUDY2, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: FDA
Rule Type: Record Data
Sensitivity: Study
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Operations:
  - id: $trial_design_domains
    operator: standard_domains
    domain_class: "TRIAL DESIGN"
  - id: $dataset_names
    operator: dataset_names
  - id: $missing_trial_design_domains
    operator: minus
    name: $trial_design_domains
    subtract: $dataset_names
    case_sensitive: False
Outcome:
  Message: Trial Design dataset is missing.
  Output Variables: [$missing_trial_design_domains]
Check:
  all:
    - name: $missing_trial_design_domains
      operator: non_empty
"""

IG_JSON = """{
    "version": "3.4",
    "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
    "classes": [
        {
            "name": "Trial Design",
            "ordinal": "1",
            "datasets": [
                {"name": "TA", "ordinal": "1",
                 "datasetVariables": [{"name": "STUDYID", "ordinal": "1", "core": "Req"}]},
                {"name": "TI", "ordinal": "2",
                 "datasetVariables": [{"name": "STUDYID", "ordinal": "1", "core": "Req"}]}
            ]
        },
        {
            "name": "Findings",
            "ordinal": "2",
            "datasets": [
                {"name": "AE", "ordinal": "1",
                 "datasetVariables": [{"name": "STUDYID", "ordinal": "1", "core": "Req"}]}
            ]
        }
    ]
}"""

DEFINE_XML = """<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3"
     xmlns:def="http://www.cdisc.org/ns/def/v2.1" FileType="Snapshot">
<Study OID="S1"><MetaDataVersion OID="MDV1" Name="v1" def:DefineVersion="2.1">
<ItemGroupDef OID="IG.AE" Name="AE" Domain="AE" SASDatasetName="AE">
  <ItemRef ItemOID="IT.STUDYID" Mandatory="Yes"/>
</ItemGroupDef>
<ItemDef OID="IT.STUDYID" Name="STUDYID" DataType="text"/>
</MetaDataVersion></Study></ODM>"""


def entry(name):
    return table_with_attributes(
        pa.table({"DUMMY": pa.array([], type=pa.string())}), name=name
    )


class DefineAbsentRule(unittest.TestCase):
    def test_missing_define_reports_reason(self):
        result = evaluate_rule(DEFINE_ABSENT_YAML, [entry("AE")])
        self.assertEqual(result.sensitivity, "study")
        self.assertEqual(result.reports, ())
        self.assertEqual((result.study.status, result.study.outcome), ("succeeded", "fail"))
        finding = result.study_finding
        self.assertEqual(finding.message, "Missing Define-XML document.")
        self.assertEqual(finding.reason.code, "missing_define_xml")
        self.assertEqual(finding.values, {})
        payload = result.to_dict()["study"]["finding"]["reason"]
        self.assertEqual(payload, {"code": "missing_define_xml"})

    def test_supplied_define_passes(self):
        references = ReferenceData(define=DefineMetadata.from_xml(DEFINE_XML))
        result = evaluate_rule(
            DEFINE_ABSENT_YAML, [entry("AE")], references=references
        )
        self.assertEqual(result.study.outcome, "pass")
        self.assertIsNone(result.study.finding)


class TrialDesignRule(unittest.TestCase):
    def test_missing_domains_report_typed_list(self):
        references = ReferenceData(
            library=LibraryMetadata.from_json("sdtmig", "3.4", IG_JSON)
        )
        result = evaluate_rule(
            TRIAL_DESIGN_YAML,
            [entry("TS"), entry("tv")],
            references=references,
        )
        self.assertEqual((result.study.status, result.study.outcome), ("succeeded", "fail"))
        finding = result.study_finding
        self.assertEqual(finding.reason.code, "missing_trial_design_datasets")
        self.assertEqual(finding.reason.domains, ("TA", "TI"))
        values = finding.values
        self.assertEqual(
            values["$missing_trial_design_domains"]["value"], ["TA", "TI"]
        )
        self.assertIsNone(
            values["$missing_trial_design_domains"]["source_input_index"]
        )
        payload = result.to_dict()["study"]["finding"]["reason"]
        self.assertEqual(
            payload,
            {"code": "missing_trial_design_datasets", "domains": ["TA", "TI"]},
        )

    def test_full_submission_passes(self):
        references = ReferenceData(
            library=LibraryMetadata.from_json("sdtmig", "3.4", IG_JSON)
        )
        result = evaluate_rule(
            TRIAL_DESIGN_YAML,
            [entry("ta"), entry("TI"), entry("AE")],
            references=references,
        )
        self.assertEqual(result.study.outcome, "pass")
        self.assertIsNone(result.study.finding)

    def test_missing_library_incomplete(self):
        result = evaluate_rule(TRIAL_DESIGN_YAML, [entry("AE")])
        self.assertEqual(result.study.status, "incomplete")
        self.assertEqual(result.study.diagnostic.code, "missing_library")


if __name__ == "__main__":
    unittest.main()

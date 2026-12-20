"""`STF Metadata Check` (`Sensitivity: Study`) through the public
Python API — CORE-900001 reduced: the parsed STF document's declared
`file-tag` names are checked once per submission, reporting a single
`StudyFinding` with the `missing_stf_file_tags` reason and the STF
`study_id` output beside an empty `reports`."""

import unittest

import pyarrow as pa

from core_rs import BooleanLogic, Operator, ReferenceData, Rule, StfMetadata, evaluate_rule

from case_runner import table_with_attributes


RULE_YAML = """\
Core: {Id: TESTSTF1, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: FDA
Rule Type: STF Metadata Check
Sensitivity: Study
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: Missing STF file tag.
  Output Variables: [study_id]
Check:
  any:
    - name: file_tag_name
      operator: not_contains_all
      value:
        - "data-tabulation-dataset-sdtm"
      value_is_literal: true
    - name: file_tag_name
      operator: not_contains_all
      value:
        - "data-tabulation-data-definition"
      value_is_literal: true
"""

BOTH_TAGS = (
    "data-tabulation-dataset-sdtm",
    "data-tabulation-data-definition",
)


def stf_xml(study_id, tags):
    doc_content = "".join(
        f'<doc-content><file-tag name="{tag}"/></doc-content>' for tag in tags
    )
    return (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<!DOCTYPE ectd:study SYSTEM "../../../util/dtd/ich-stf-v2-2.dtd">\n'
        '<ectd:study xmlns:ectd="http://www.ich.org/ectd">'
        f"<study-identifier><study-id>{study_id}</study-id></study-identifier>"
        f"<study-document>{doc_content}</study-document>"
        "</ectd:study>"
    )


def references(xml):
    return ReferenceData(stf=StfMetadata.from_xml(xml))


def entry(domain):
    return table_with_attributes(
        pa.table({"DUMMY": pa.array([], type=pa.string())}), domain=domain
    )


class StfParser(unittest.TestCase):
    def test_from_xml_accessors(self):
        stf = StfMetadata.from_xml(stf_xml("AA-S107t", BOTH_TAGS))
        self.assertEqual(stf.study_id, "AA-S107t")
        self.assertEqual(stf.file_tags, list(BOTH_TAGS))

    def test_internal_subset_rejected(self):
        xml = (
            '<!DOCTYPE study [<!ENTITY x SYSTEM "ext.ent">]>'
            '<study xmlns="http://www.ich.org/ectd">'
            "<study-identifier><study-id>S-1</study-id></study-identifier>"
            "<study-document/></study>"
        )
        with self.assertRaises(ValueError):
            StfMetadata.from_xml(xml)


class StfRules(unittest.TestCase):
    def test_all_tags_present_passes(self):
        result = evaluate_rule(
            RULE_YAML,
            [entry("AE")],
            references=references(stf_xml("AA-S107t", BOTH_TAGS)),
        )
        self.assertEqual(result.sensitivity, "study")
        self.assertEqual(result.reports, ())
        self.assertEqual(result.study.outcome, "pass")
        self.assertIsNone(result.study.finding)

    def test_programmatic_rule_matches_yaml(self):
        rule = Rule.stf_metadata(
            check=BooleanLogic.any(
                [
                    Operator.not_contains_all(
                        "file_tag_name",
                        values=["data-tabulation-dataset-sdtm"],
                    ),
                    Operator.not_contains_all(
                        "file_tag_name",
                        values=["data-tabulation-data-definition"],
                    ),
                ]
            ),
            message="Missing STF file tag.",
            rule_id="TESTSTF1",
            output_variables=["study_id"],
        )
        tables = [entry("AE")]
        refs = references(stf_xml("AA-S107t", ("synopsis",)))
        self.assertEqual(
            rule.evaluate(tables, references=refs).to_dict(),
            evaluate_rule(RULE_YAML, tables, references=refs).to_dict(),
        )

    def test_missing_tags_report_reason_and_study_id(self):
        result = evaluate_rule(
            RULE_YAML,
            [entry("AE")],
            references=references(stf_xml("AA-S107t", ("synopsis",))),
        )
        study = result.study
        self.assertEqual((study.status, study.outcome), ("succeeded", "fail"))
        finding = result.study_finding
        self.assertEqual(finding.message, "Missing STF file tag.")
        self.assertEqual(finding.reason.code, "missing_stf_file_tags")
        self.assertEqual(finding.reason.tags, BOTH_TAGS)
        self.assertEqual(
            finding.values,
            {"study_id": {"value": "AA-S107t", "source_input_index": None}},
        )
        payload = result.to_dict()["study"]["finding"]["reason"]
        self.assertEqual(
            payload,
            {"code": "missing_stf_file_tags", "tags": list(BOTH_TAGS)},
        )

    def test_one_missing_tag(self):
        result = evaluate_rule(
            RULE_YAML,
            [],
            references=references(
                stf_xml("ABC-301", ("data-tabulation-data-definition",))
            ),
        )
        self.assertEqual(
            result.study_finding.reason.tags, ("data-tabulation-dataset-sdtm",)
        )

    def test_missing_stf_reference_is_incomplete(self):
        result = evaluate_rule(RULE_YAML, [entry("AE")])
        self.assertEqual(result.study.status, "incomplete")
        self.assertEqual(result.study.diagnostic.code, "missing_reference")

    def test_empty_submission_still_fails(self):
        result = evaluate_rule(
            RULE_YAML, [], references=references(stf_xml("S-1", ()))
        )
        self.assertEqual(result.study.outcome, "fail")
        self.assertEqual(result.study_finding.reason.tags, BOTH_TAGS)


if __name__ == "__main__":
    unittest.main()

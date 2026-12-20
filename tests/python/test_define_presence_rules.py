"""`Domain Presence Check against Define XML` through the public
Python API — reduced CORE-900001. The rule-wide result lands on
``result.define_presence`` beside an empty per-dataset ``reports``
tuple: a missing collected dataset fails once, a submitted table —
even a zero-row one — passes, and no table body is ever read."""

import unittest

import pyarrow as pa

from core_rs import (
    BooleanLogic,
    DefineDatasetFinding,
    DefineMetadata,
    DefinePresenceReport,
    Operator,
    ReferenceData,
    Rule,
    evaluate_rule,
)


DEFINE_XML = """<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.DM" Name="DM">
        <ItemRef ItemOID="IT.DM.STUDYID" OrderNumber="1" Role="Identifier"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.SE" Name="SE">
        <ItemRef ItemOID="IT.SE.SEQ" OrderNumber="1" Role="Identifier"/>
      </ItemGroupDef>
      <ItemDef OID="IT.DM.STUDYID" Name="STUDYID"/>
      <ItemDef OID="IT.SE.SEQ" Name="SESEQ"/>
    </MetaDataVersion>
  </Study>
</ODM>
"""

RULE_YAML = """\
Core: {Id: TEST, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Domain Presence Check against Define XML
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: Missing SE dataset.
  Output Variables: [define_dataset_name, define_dataset_has_no_data, filename]
Check:
  all:
    - name: define_dataset_name
      operator: equal_to
      value: SE
      value_is_literal: true
    - name: define_dataset_has_no_data
      operator: equal_to
      value: false
    - name: filename
      operator: empty
"""


def named_table(name, rows=0):
    """A table carrying only the ``name`` schema metadata."""
    return pa.Table.from_arrays(
        [pa.array([None] * rows, type=pa.string())],
        schema=pa.schema(
            [pa.field("X", pa.string())], metadata={b"name": name.encode()}
        ),
    )


class DefinePresenceRuleTest(unittest.TestCase):
    def setUp(self):
        self.references = ReferenceData(
            define=DefineMetadata.from_xml(DEFINE_XML)
        )

    def test_missing_se_fails_once_beside_empty_reports(self):
        for submission in ([], [named_table("DM")]):
            result = evaluate_rule(
                RULE_YAML, submission, references=self.references
            )
            self.assertEqual(result.status, "accepted")
            self.assertEqual(result.reports, ())
            presence = result.define_presence
            self.assertIsInstance(presence, DefinePresenceReport)
            self.assertEqual((presence.status, presence.outcome), ("succeeded", "fail"))
            self.assertEqual(presence.finding_count, 1)
            (finding,) = presence.findings
            self.assertEqual(
                finding,
                DefineDatasetFinding(
                    item_group_oid="IG.SE",
                    dataset_name="SE",
                    source_input_index=None,
                    values=finding.values,
                ),
            )
            self.assertEqual(
                dict(finding.values),
                {
                    "define_dataset_name": "SE",
                    "define_dataset_has_no_data": False,
                    "filename": None,
                },
            )
            self.assertEqual(
                result.to_dict()["define_presence"]["findings"][0],
                finding.to_dict(),
            )

    def test_programmatic_rule_matches_yaml(self):
        rule = Rule.domain_presence_against_define(
            check=BooleanLogic.all(
                [
                    Operator.equal_to("define_dataset_name", value=pa.scalar("SE")),
                    Operator.equal_to(
                        "define_dataset_has_no_data", value=pa.scalar(False)
                    ),
                    Operator.empty("filename"),
                ]
            ),
            message="Missing SE dataset.",
            rule_id="TEST",
            output_variables=[
                "define_dataset_name",
                "define_dataset_has_no_data",
                "filename",
            ],
        )
        submission = [named_table("DM")]
        self.assertEqual(
            rule.evaluate(submission, references=self.references).to_dict(),
            evaluate_rule(
                RULE_YAML, submission, references=self.references
            ).to_dict(),
        )

    def test_zero_row_table_is_submitted(self):
        result = evaluate_rule(
            RULE_YAML,
            [named_table("DM"), named_table("SE")],
            references=self.references,
        )
        presence = result.define_presence
        self.assertEqual(presence.outcome, "pass")
        self.assertEqual(presence.finding_count, 0)
        self.assertEqual(presence.findings, ())

    def test_other_rule_types_have_no_presence_report(self):
        result = evaluate_rule(
            RULE_YAML, [named_table("DM")], references=self.references
        )
        self.assertIsNotNone(result.define_presence)
        ordinary = evaluate_rule(
            RULE_YAML.replace(
                "Rule Type: Domain Presence Check against Define XML",
                "Rule Type: Record Data",
            ).replace("define_dataset_name", "X"),
            [named_table("DM")],
        )
        self.assertIsNone(ordinary.define_presence)
        self.assertNotIn("define_presence", ordinary.to_dict())


if __name__ == "__main__":
    unittest.main()

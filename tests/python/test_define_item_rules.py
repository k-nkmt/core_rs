"""`Define Item Metadata Check` through the public Python API:
a schema-only projection over the `ItemGroupDef`'s `ItemRef` list —
reduced CORE-900001 shape. Findings carry `define_origin`
(`item_group_oid`/`item_oid`) and the joined
`define_variable_codelist_coded_values` string; a zero-row table
changes nothing."""

import unittest

import pyarrow as pa

from core_rs import (
    BooleanLogic,
    DefineItemOrigin,
    DefineMetadata,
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
        <ItemRef ItemOID="IT.DM.ETHNIC" OrderNumber="1" Role="Identifier"/>
        <ItemRef ItemOID="IT.DM.BRTHDTC" OrderNumber="2" Role="Timing"/>
      </ItemGroupDef>
      <ItemDef OID="IT.DM.ETHNIC" Name="ETHNIC">
        <def:Origin Type="Collected"/>
        <CodeListRef CodeListOID="CL.ETHNIC"/>
      </ItemDef>
      <ItemDef OID="IT.DM.BRTHDTC" Name="BRTHDTC">
        <def:Origin Type="PreAssigned"/>
      </ItemDef>
      <CodeList OID="CL.ETHNIC" Name="Ethnic" DataType="text">
        <CodeListItem CodedValue="HISPANIC OR LATINO" OrderNumber="1"/>
      </CodeList>
    </MetaDataVersion>
  </Study>
</ODM>
"""

CHECK = """\
  all:
    - any:
      - name: define_variable_name
        operator: equal_to
        value: ETHNIC
        value_is_literal: true
      - name: define_variable_name
        operator: equal_to
        value: CETHNIC
        value_is_literal: true
    - any:
      - name: define_variable_codelist_coded_values
        operator: not_matches_regex
        value: '(^|,)HISPANIC OR LATINO(,|$)'
      - name: define_variable_codelist_coded_values
        operator: not_matches_regex
        value: '(^|,)NOT HISPANIC OR LATINO(,|$)'
"""


def rule_yaml():
    return f"""\
Core: {{Id: DEFTEST, Version: "1", Status: Draft}}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Define Item Metadata Check
Sensitivity: Record
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{Include: [ALL]}}
Outcome:
  Message: missing ethnicity option
  Output Variables: [define_variable_name, define_variable_codelist_coded_values]
Check:
{CHECK}"""


def dm_table(rows=0):
    """A zero-row `DM` table — the check never reads a row."""
    schema = pa.schema(
        [pa.field("ETHNIC", pa.string())],
        metadata={b"name": b"DM", b"domain": b"DM"},
    )
    return pa.Table.from_arrays([pa.array([None] * rows)], schema=schema)


class DefineItemRuleTest(unittest.TestCase):
    def setUp(self):
        self.references = ReferenceData(define=DefineMetadata.from_xml(DEFINE_XML))

    def test_finding_carries_define_origin_and_joined_values(self):
        result = evaluate_rule(
            rule_yaml(), [dm_table()], references=self.references
        )
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(finding.variable_name, "ETHNIC")
        self.assertEqual(finding.variable_order_number, 1)
        self.assertEqual(
            finding.define_origin,
            DefineItemOrigin(item_group_oid="IG.DM", item_oid="IT.DM.ETHNIC"),
        )
        self.assertEqual(
            dict(finding.values),
            {
                "define_variable_name": "ETHNIC",
                "define_variable_codelist_coded_values": "HISPANIC OR LATINO",
            },
        )
        self.assertEqual(
            finding.to_dict()["define_origin"],
            {"item_group_oid": "IG.DM", "item_oid": "IT.DM.ETHNIC"},
        )

    def test_programmatic_rule_matches_yaml(self):
        rule = Rule.define_item_metadata(
            check=BooleanLogic.all(
                [
                    BooleanLogic.any(
                        [
                            Operator.equal_to(
                                "define_variable_name", value=pa.scalar("ETHNIC")
                            ),
                            Operator.equal_to(
                                "define_variable_name", value=pa.scalar("CETHNIC")
                            ),
                        ]
                    ),
                    BooleanLogic.any(
                        [
                            Operator.not_matches_regex(
                                "define_variable_codelist_coded_values",
                                "(^|,)HISPANIC OR LATINO(,|$)",
                            ),
                            Operator.not_matches_regex(
                                "define_variable_codelist_coded_values",
                                "(^|,)NOT HISPANIC OR LATINO(,|$)",
                            ),
                        ]
                    ),
                ]
            ),
            message="missing ethnicity option",
            sensitivity="record",
            rule_id="DEFTEST",
            output_variables=[
                "define_variable_name",
                "define_variable_codelist_coded_values",
            ],
        )
        table = dm_table()
        self.assertEqual(
            rule.evaluate([table], references=self.references).to_dict(),
            evaluate_rule(rule_yaml(), [table], references=self.references).to_dict(),
        )

    def test_missing_define_reports_incomplete(self):
        (report,) = evaluate_rule(rule_yaml(), [dm_table()]).reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_define")


if __name__ == "__main__":
    unittest.main()

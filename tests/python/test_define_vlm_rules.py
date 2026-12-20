"""`Value Check against Define XML VLM` through the public Python
API: the selected variable's `def:ValueListRef` binds `ItemRef`
rows whose where clause `RangeCheck`s decide row applicability —
the reduced CORE-900001 shape flags populated `RSEVAL` cells under
the `EQ`/`IN`-gated C118971 item and preserves the original row
positions across batches."""

import unittest

import pyarrow as pa

from core_rs import BooleanLogic, DefineMetadata, Operator, ReferenceData, Rule, evaluate_rule


VLM_YAML = """\
Core: {Id: VLMTEST, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Value Check against Define XML VLM
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: RSEVAL must not be populated
  Output Variables: [variable_name, RSEVAL]
Check:
  all:
    - {name: variable_name, operator: equal_to, value: RSCAT, value_is_literal: true}
    - {name: define_vlm_ccode, operator: equal_to, value: C118971, value_is_literal: true}
    - {name: RSEVAL, operator: non_empty}
"""

DEFINE_XML = """\
<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.RS" Name="RS">
        <ItemRef ItemOID="IT.RS.RSCAT"/>
        <ItemRef ItemOID="IT.RS.RSTESTCD"/>
        <ItemRef ItemOID="IT.RS.RSEVAL"/>
      </ItemGroupDef>
      <ItemDef OID="IT.RS.RSCAT" Name="RSCAT">
        <def:ValueListRef ValueListOID="VL.RSCAT"/>
      </ItemDef>
      <ItemDef OID="IT.RS.RSTESTCD" Name="RSTESTCD"/>
      <ItemDef OID="IT.RS.RSEVAL" Name="RSEVAL"/>
      <ItemDef OID="IT.RS.RSCAT.CC" Name="RSCAT">
        <CodeListRef CodeListOID="CL.CCAT"/>
      </ItemDef>
      <CodeList OID="CL.CCAT" Name="CC">
        <Alias Context="nci:ExtCodeID" Name="C118971"/>
      </CodeList>
      <def:ValueListDef OID="VL.RSCAT">
        <ItemRef ItemOID="IT.RS.RSCAT.CC">
          <def:WhereClauseRef WhereClauseOID="WC.RSCAT.CC"/>
        </ItemRef>
      </def:ValueListDef>
      <def:WhereClauseDef OID="WC.RSCAT.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>
    </MetaDataVersion>
  </Study>
</ODM>
"""


def rs_table(chunks):
    fields = [pa.field(name, pa.string()) for name in chunks]
    arrays = [
        pa.chunked_array([pa.array(chunk, type=pa.string()) for chunk in chunks[name]])
        for name in chunks
    ]
    return pa.Table.from_arrays(
        arrays, schema=pa.schema(fields, metadata={b"name": b"RS"})
    )


class DefineVlmRuleTest(unittest.TestCase):
    def setUp(self):
        self.references = ReferenceData(define=DefineMetadata.from_xml(DEFINE_XML))

    def test_ccode_item_flags_populated_sibling(self):
        table = rs_table(
            {
                "RSCAT": [["CC-CLASS", "CC-CLASS"], ["OTHER", "CC-CLASS"]],
                "RSTESTCD": [["HAMD101", "HAMD101"], ["HAMD101", "OTHER"]],
                "RSEVAL": [["PERSON A", ""], ["PERSON B", "POP"]],
            }
        )
        (report,) = evaluate_rule(
            VLM_YAML, [table], references=self.references
        ).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        findings = report.findings
        # Rows 1 and 3 violate — row 3 applies only through the
        # second `RangeCheck` conjunct on RSCAT. Row 2's empty cell
        # and row 4's where clause keep them out.
        self.assertEqual([f.row_number for f in findings], [1, 3])
        self.assertEqual(findings[0].variable_name, "RSCAT")
        self.assertEqual(
            findings[0].values,
            {"variable_name": "RSCAT", "RSEVAL": "PERSON A"},
        )
        self.assertEqual(findings[1].values["RSEVAL"], "PERSON B")

    def test_programmatic_rule_matches_yaml(self):
        rule = Rule.value_against_define_vlm(
            check=BooleanLogic.all(
                [
                    Operator.equal_to("variable_name", value=pa.scalar("RSCAT")),
                    Operator.equal_to(
                        "define_vlm_ccode", value=pa.scalar("C118971")
                    ),
                    Operator.non_empty("RSEVAL"),
                ]
            ),
            message="RSEVAL must not be populated",
            rule_id="VLMTEST",
            output_variables=["variable_name", "RSEVAL"],
        )
        table = rs_table(
            {
                "RSCAT": [["CC-CLASS", "CC-CLASS"], ["OTHER", "CC-CLASS"]],
                "RSTESTCD": [["HAMD101", "HAMD101"], ["HAMD101", "OTHER"]],
                "RSEVAL": [["PERSON A", ""], ["PERSON B", "POP"]],
            }
        )
        self.assertEqual(
            rule.evaluate([table], references=self.references).to_dict(),
            evaluate_rule(VLM_YAML, [table], references=self.references).to_dict(),
        )

    def test_no_applicable_rows_skip(self):
        table = rs_table(
            {
                "RSCAT": [["OTHER"]],
                "RSTESTCD": [["OTHER"]],
                "RSEVAL": [["POP"]],
            }
        )
        (report,) = evaluate_rule(
            VLM_YAML, [table], references=self.references
        ).reports
        self.assertEqual(report.outcome, "skip")
        self.assertEqual(report.diagnostic.code, "no_matching_rows")

    def test_missing_define_is_incomplete(self):
        table = rs_table(
            {
                "RSCAT": [["CC-CLASS"]],
                "RSTESTCD": [["HAMD101"]],
                "RSEVAL": [["POP"]],
            }
        )
        (report,) = evaluate_rule(VLM_YAML, [table]).reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_define")


if __name__ == "__main__":
    unittest.main()

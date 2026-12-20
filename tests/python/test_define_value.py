"""`Value Check against Define XML Variable` through the public
Python API: per-cell evaluation projecting `variable_name`,
`variable_value`, `row_number`, and the `$id`
`define_variable_metadata` `is_collected` flag — the CORE-900001
shape — plus the standalone `Operations.define_variable_metadata`
lookup."""

import unittest

import pyarrow as pa

from core_rs import (
    BooleanLogic,
    DefineMetadata,
    Operator,
    Operations,
    ReferenceData,
    Rule,
    evaluate_rule,
)
from core_rs import operations as ops


DEFINE_XML = """<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.AE" Name="AE">
        <ItemRef ItemOID="IT.AE.AEDUR"/>
        <ItemRef ItemOID="IT.AE.AESEQ"/>
        <ItemRef ItemOID="IT.AE.AENUL"/>
      </ItemGroupDef>
      <ItemDef OID="IT.AE.AEDUR" Name="AEDUR">
        <def:Origin Type="Derived"/>
      </ItemDef>
      <ItemDef OID="IT.AE.AESEQ" Name="AESEQ">
        <def:Origin Type="Collected"/>
      </ItemDef>
      <ItemDef OID="IT.AE.AENUL" Name="AENUL"/>
    </MetaDataVersion>
  </Study>
</ODM>
"""


def value_yaml(check, operations):
    return f"""\
Core: {{Id: DEFTEST, Version: "1", Status: Draft}}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Value Check against Define XML Variable
Sensitivity: Record
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{Include: [ALL]}}
Outcome:
  Message: not collected
  Output Variables: [variable_name, variable_value, row_number]
{operations}
Check:
{check}"""


CORE_2001_CHECK = """\
  all:
    - name: variable_name
      operator: suffix_equal_to
      suffix: 3
      value: DUR
      value_is_literal: true
    - name: variable_value
      operator: non_empty
    - name: $dur_collected
      operator: equal_to
      value: 'False'
      value_is_literal: true
"""

COLLECTED_OP = """\
Operations:
  - id: $dur_collected
    operator: define_variable_metadata
    name: AEDUR
    attribute_name: define_variable_is_collected
"""


def ae_table(columns):
    """A table whose schema carries `name: AE`."""
    fields = [pa.field(name, pa.string()) for name in columns]
    schema = pa.schema(fields, metadata={b"name": b"AE"})
    arrays = [
        pa.chunked_array([pa.array(values, type=pa.string())])
        for values in columns.values()
    ]
    return pa.Table.from_arrays(arrays, schema=schema)


def core_2001_check():
    return BooleanLogic.all(
        [
            Operator.suffix_equal_to(
                "variable_name", 3, value="DUR"
            ),
            Operator.non_empty("variable_value"),
            Operator.equal_to("$dur_collected", value=pa.scalar("False")),
        ]
    )


class DefineValueRuleTest(unittest.TestCase):
    def setUp(self):
        self.references = ReferenceData(define=DefineMetadata.from_xml(DEFINE_XML))

    def test_derived_cell_fails_with_typed_outputs(self):
        table = ae_table({"AEDUR": ["P8", None, "P12"]})
        result = evaluate_rule(
            value_yaml(CORE_2001_CHECK, COLLECTED_OP),
            [table],
            references=self.references,
        )
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        findings = report.findings
        self.assertEqual(len(findings), 2)
        first = findings[0]
        self.assertEqual(first.variable_name, "AEDUR")
        self.assertEqual(first.row_number, 1)
        self.assertEqual(
            first.values,
            {"variable_name": "AEDUR", "variable_value": "P8", "row_number": 1},
        )
        self.assertEqual(findings[1].row_number, 3)
        # `variable_name` only appears on cell findings.
        self.assertIn("variable_name", first.to_dict())

    def test_collected_variable_passes(self):
        check = CORE_2001_CHECK.replace("value: DUR", "value: SEQ")
        operations = COLLECTED_OP.replace("name: AEDUR", "name: AESEQ")
        table = ae_table({"AESEQ": ["1", "2"]})
        (report,) = evaluate_rule(
            value_yaml(check, operations),
            [table],
            references=self.references,
        ).reports
        self.assertNotEqual(report.outcome, "fail")
        self.assertEqual(report.findings, ())

    def test_absent_input_passes_with_define_variable_present(self):
        table = ae_table({"STUDYID": ["1"], "AESEQ": ["4"]})
        (report,) = evaluate_rule(
            value_yaml(CORE_2001_CHECK, COLLECTED_OP),
            [table],
            references=self.references,
        ).reports
        self.assertEqual(report.findings, ())
        self.assertNotEqual(report.outcome, "fail")

    def test_missing_references_is_incomplete(self):
        table = ae_table({"AEDUR": ["P8"]})
        (report,) = evaluate_rule(
            value_yaml(CORE_2001_CHECK, COLLECTED_OP), [table]
        ).reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_define")

    def test_code_built_equivalent(self):
        rule = Rule.value_against_define_variable(
            check=core_2001_check(),
            message="not collected",
            output_variables=["variable_name"],
            operations=[
                ops.define_variable_metadata(
                    "$dur_collected",
                    name="AEDUR",
                    attribute_name="define_variable_is_collected",
                )
            ],
        )
        table = ae_table({"AEDUR": ["P8"]})
        (report,) = rule.evaluate([table], references=self.references).reports
        self.assertEqual(report.outcome, "fail")
        (finding,) = report.findings
        self.assertEqual(finding.variable_name, "AEDUR")
        self.assertEqual(finding.values["variable_name"], "AEDUR")


class DefineVariableMetadataOperationTest(unittest.TestCase):
    def setUp(self):
        self.define = DefineMetadata.from_xml(DEFINE_XML)

    def test_direct_lookup(self):
        self.assertEqual(
            Operations.define_variable_metadata(
                self.define,
                dataset="ae",
                name="AEDUR",
                attribute_name="define_variable_name",
            ),
            "AEDUR",
        )
        self.assertIs(
            Operations.define_variable_metadata(
                self.define,
                dataset="AE",
                name="AESEQ",
                attribute_name="define_variable_is_collected",
            ),
            True,
        )
        self.assertIsNone(
            Operations.define_variable_metadata(
                self.define,
                dataset="AE",
                name="AENUL",
                attribute_name="define_variable_origin_type",
            )
        )

    def test_direct_lookup_errors(self):
        for kwargs in (
            {"dataset": "AE", "name": "NOSUCH"},
            {"dataset": "NOSUCH", "name": "AEDUR"},
            {
                "dataset": "AE",
                "name": "AEDUR",
                "attribute_name": "define_variable_bogus",
            },
        ):
            args = {
                "dataset": "AE",
                "name": "AEDUR",
                "attribute_name": "define_variable_name",
            }
            args.update(kwargs)
            with self.assertRaises(ValueError, msg=args):
                Operations.define_variable_metadata(self.define, **args)

    def test_type_checks(self):
        with self.assertRaises(TypeError):
            Operations.define_variable_metadata(
                "not a define",
                dataset="AE",
                name="AEDUR",
                attribute_name="define_variable_name",
            )
        with self.assertRaises(TypeError):
            Operations.define_variable_metadata(
                self.define,
                dataset="AE",
                name="AEDUR",
                attribute_name=1,
            )
        with self.assertRaises(TypeError):
            ops.define_variable_metadata(
                "$x", name=1, attribute_name="define_variable_is_collected"
            )


if __name__ == "__main__":
    unittest.main()

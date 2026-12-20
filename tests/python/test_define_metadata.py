"""`Variable Metadata Check against Define XML` through the public
Python API: `DefineMetadata.from_xml` parsing, `ReferenceData`
carrying the parsed define, the dataset's `ItemGroupDef` resolved by
`itemGroupOID` then case-insensitive name, and the Boolean
`define_variable_is_collected` output — all without materializing
rows."""

import json
import unittest

import pyarrow as pa

from core_rs import (
    BooleanLogic,
    CtMetadata,
    DefineMetadata,
    LibraryMetadata,
    Operator,
    ReferenceData,
    Rule,
    evaluate_rule,
)
from core_rs import operations as ops


DEFINE_XML = """<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.DS" Name="DS">
        <ItemRef ItemOID="IT.DS.DVTERM" OrderNumber="1"/>
        <ItemRef ItemOID="IT.DS.COLV" OrderNumber="2"/>
      </ItemGroupDef>
      <ItemDef OID="IT.DS.DVTERM" Name="DVTERM">
        <Description><TranslatedText>Term</TranslatedText></Description>
        <def:Origin Type="Derived"/>
      </ItemDef>
      <ItemDef OID="IT.DS.COLV" Name="COLV">
        <def:Origin Type="Collected"/>
      </ItemDef>
    </MetaDataVersion>
  </Study>
</ODM>
"""


def define_yaml(sensitivity, check, *, outputs="[]"):
    return f"""\
Core: {{Id: DEFTEST, Version: "1", Status: Draft}}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Variable Metadata Check against Define XML
Sensitivity: {sensitivity}
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{Include: [ALL]}}
Outcome:
  Message: matched
  Output Variables: {outputs}
Check:
{check}"""


def variable_table(names, top_metadata=None):
    """A zero-row table with one `names[i]` field per submitted
    variable plus optional top-level schema metadata (`name`,
    `itemGroupOID`)."""
    fields = [pa.field(name, pa.string()) for name in names] or [
        pa.field("COL", pa.string())
    ]
    schema = pa.schema(fields, metadata=top_metadata)
    return pa.Table.from_arrays(
        [pa.chunked_array([pa.array([], type=pa.string())]) for _ in fields],
        schema=schema,
    )


CORE_348_CHECK = """\
  all:
    - name: variable_name
      operator: equal_to
      value: 'DVTERM'
      value_is_literal: true
    - name: define_variable_origin_type
      operator: equal_to
      value: 'Derived'
      value_is_literal: true
"""

CORE_348_OUTPUTS = (
    "[variable_name, define_variable_origin_type, "
    "define_variable_is_collected]"
)


def core_348_plan():
    return BooleanLogic.all(
        [
            Operator.equal_to("variable_name", value=pa.scalar("DVTERM")),
            Operator.equal_to(
                "define_variable_origin_type", value=pa.scalar("Derived")
            ),
        ]
    )


class DefineMetadataTest(unittest.TestCase):
    def test_from_xml_getters(self):
        define = DefineMetadata.from_xml(DEFINE_XML)
        self.assertEqual(define.version, "2.1")
        self.assertEqual(define.study_oid, "S1")
        self.assertEqual(define.metadata_version_oid, "M1")

    def test_from_xml_rejects_malformed(self):
        with self.assertRaises(ValueError):
            DefineMetadata.from_xml("<ODM>not a define</ODM>")


class VariableDefineRuleTest(unittest.TestCase):
    def setUp(self):
        self.references = ReferenceData(define=DefineMetadata.from_xml(DEFINE_XML))
        self.table = variable_table(
            ["DVTERM", "COLV"], {b"itemGroupOID": b"IG.DS"}
        )

    def test_dataset_sensitivity_one_finding(self):
        yaml = define_yaml(
            "Dataset", CORE_348_CHECK, outputs=CORE_348_OUTPUTS
        )
        result = evaluate_rule(yaml, [self.table], references=self.references)
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        payload = finding.to_dict()
        self.assertEqual(
            payload["variable_findings"],
            [
                {
                    "variable_name": "DVTERM",
                    "variable_order_number": 1,
                    "values": {
                        "variable_name": "DVTERM",
                        "define_variable_origin_type": "Derived",
                        "define_variable_is_collected": False,
                    },
                }
            ],
        )

    def test_record_sensitivity_boolean_output(self):
        rule = Rule.variable_metadata_against_define(
            check=BooleanLogic.all(
                [Operator.equal_to("variable_name", value=pa.scalar("COLV"))]
            ),
            message="matched",
            sensitivity="record",
            output_variables=[
                "variable_name",
                "define_variable_is_collected",
            ],
        )
        (report,) = rule.evaluate(
            [self.table], references=self.references
        ).reports
        (finding,) = report.findings
        self.assertEqual(finding.variable_name, "COLV")
        self.assertIs(
            finding.values["define_variable_is_collected"], True
        )

    def test_orphan_variable_null_outputs(self):
        table = variable_table(
            ["DVTERM", "EXTRA"], {b"itemGroupOID": b"IG.DS"}
        )
        yaml = define_yaml(
            "Record",
            "  all:\n    - name: variable_name\n      operator: equal_to\n      value: 'EXTRA'\n      value_is_literal: true\n",
            outputs="[variable_name, define_variable_name, "
            "define_variable_origin_type, define_variable_is_collected]",
        )
        (report,) = evaluate_rule(
            yaml, [table], references=self.references
        ).reports
        (finding,) = report.findings
        self.assertIsNone(finding.values["define_variable_name"])
        self.assertIsNone(finding.values["define_variable_origin_type"])
        self.assertIsNone(finding.values["define_variable_is_collected"])

    def test_missing_reference_is_incomplete(self):
        yaml = define_yaml(
            "Dataset", CORE_348_CHECK, outputs=CORE_348_OUTPUTS
        )
        (report,) = evaluate_rule(yaml, [self.table]).reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_define")

    def test_absent_group_is_incomplete(self):
        table = variable_table(["DVTERM"], {b"name": b"LB"})
        yaml = define_yaml(
            "Dataset", CORE_348_CHECK, outputs=CORE_348_OUTPUTS
        )
        (report,) = evaluate_rule(
            yaml, [table], references=self.references
        ).reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(
            report.diagnostic.code, "define_dataset_not_found"
        )

    def test_invalid_item_group_oid_is_incomplete(self):
        table = variable_table(
            ["DVTERM", "COLV"],
            {b"name": b"DS", b"itemGroupOID": b"\xff"},
        )
        yaml = define_yaml(
            "Dataset", CORE_348_CHECK, outputs=CORE_348_OUTPUTS
        )
        (report,) = evaluate_rule(
            yaml, [table], references=self.references
        ).reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(
            report.diagnostic.code, "invalid_item_group_oid"
        )
        self.assertEqual(
            report.diagnostic.message,
            "itemGroupOID must be non-empty UTF-8 text",
        )
        self.assertEqual(report.findings, ())

    def test_empty_item_group_oid_is_incomplete(self):
        table = variable_table(
            ["DVTERM", "COLV"],
            {b"name": b"DS", b"itemGroupOID": b""},
        )
        yaml = define_yaml(
            "Dataset", CORE_348_CHECK, outputs=CORE_348_OUTPUTS
        )
        (report,) = evaluate_rule(
            yaml, [table], references=self.references
        ).reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(
            report.diagnostic.code, "invalid_item_group_oid"
        )
        self.assertEqual(report.findings, ())

    def test_name_resolution_and_yaml_built_equivalence(self):
        table = variable_table(["DVTERM"], {b"name": b"DS"})
        yaml = define_yaml(
            "Record",
            "  all:\n    - name: define_variable_origin_type\n      operator: equal_to\n      value: 'Derived'\n      value_is_literal: true\n",
            outputs="[variable_name]",
        )
        rule = Rule.variable_metadata_against_define(
            check=BooleanLogic.all(
                [
                    Operator.equal_to(
                        "define_variable_origin_type",
                        value=pa.scalar("Derived"),
                    )
                ]
            ),
            message="matched",
            sensitivity="record",
            output_variables=["variable_name"],
            rule_id="DEFTEST",
        )
        yaml_result = evaluate_rule(
            yaml, [table], references=self.references
        )
        built_result = rule.evaluate([table], references=self.references)
        self.assertEqual(yaml_result.to_dict(), built_result.to_dict())
        (report,) = built_result.reports
        self.assertEqual(report.outcome, "fail")
        (finding,) = report.findings
        self.assertEqual(finding.variable_name, "DVTERM")

    def test_references_type_error(self):
        yaml = define_yaml(
            "Dataset", CORE_348_CHECK, outputs=CORE_348_OUTPUTS
        )
        with self.assertRaises(TypeError):
            evaluate_rule(yaml, self.table, references="refs")
        rule = Rule.variable_metadata_against_define(
            check=core_348_plan(),
            message="matched",
            sensitivity="dataset",
        )
        with self.assertRaises(TypeError):
            rule.evaluate(self.table, references=object())


THREE_WAY_DEFINE = """<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.LB" Name="LB">
        <ItemRef ItemOID="IT.LB.VISITNUM" OrderNumber="1"/>
        <ItemRef ItemOID="IT.LB.LBEMP" OrderNumber="2"/>
        <ItemRef ItemOID="IT.LB.LBMIS" OrderNumber="3" def:HasNoData="Yes"/>
      </ItemGroupDef>
      <ItemDef OID="IT.LB.VISITNUM" Name="VISITNUM">
        <def:Origin Type="Collected"/>
      </ItemDef>
      <ItemDef OID="IT.LB.LBEMP" Name="LBEMP">
        <def:Origin Type="Collected"/>
      </ItemDef>
      <ItemDef OID="IT.LB.LBMIS" Name="LBMIS">
        <def:Origin Type="Collected"/>
      </ItemDef>
    </MetaDataVersion>
  </Study>
</ODM>
"""

THREE_WAY_IG = json.dumps(
    {
        "version": "3.4",
        "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
        "classes": [
            {
                "name": "Findings",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "LB",
                        "ordinal": "1",
                        "datasetVariables": [
                            {
                                "name": "VISITNUM",
                                "ordinal": "1",
                                "simpleDatatype": "Num",
                                "core": "Req",
                            },
                            {
                                "name": "LBEMP",
                                "ordinal": "2",
                                "simpleDatatype": "Char",
                                "core": "Perm",
                            },
                            {
                                "name": "LBMIS",
                                "ordinal": "3",
                                "simpleDatatype": "Char",
                                "core": "Perm",
                            },
                        ],
                    }
                ],
            }
        ],
    }
)

THREE_WAY_CHECK = """  all:
    - name: define_variable_name
      operator: non_empty
    - name: library_variable_core
      operator: equal_to
      value: 'Perm'
      value_is_literal: true
    - any:
        - name: variable_name
          operator: empty
        - name: variable_is_empty
          operator: equal_to
          value: true
"""

THREE_WAY_OUTPUTS = (
    "[variable_name, variable_is_empty, define_variable_name, "
    "define_variable_is_collected, define_variable_has_no_data]"
)


def three_way_yaml():
    return f"""Core: {{Id: TRITEST, Version: "1", Status: Draft}}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Variable Metadata Check against Define XML and Library Metadata
Sensitivity: Record
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{Include: [ALL]}}
Outcome:
  Message: missing or empty
  Output Variables: {THREE_WAY_OUTPUTS}
Check:
{THREE_WAY_CHECK}"""


class ThreeWayRuleTest(unittest.TestCase):
    """The three-way projection's typed outputs over a real Arrow
    table: the submitted all-empty `LBEMP` and the Define-only
    `LBMIS` flag — `Boolean` emptiness/collection versus `Text`
    names and the raw `HasNoData` string."""

    def test_bool_vs_text_outputs(self):
        references = ReferenceData(
            define=DefineMetadata.from_xml(THREE_WAY_DEFINE),
            library=LibraryMetadata.from_json(
                "sdtmig", "3.4", THREE_WAY_IG
            ),
        )
        schema = pa.schema(
            [
                pa.field("VISITNUM", pa.string()),
                pa.field("LBEMP", pa.string()),
            ],
            metadata={b"domain": b"LB", b"name": b"LB"},
        )
        table = pa.Table.from_arrays(
            [
                pa.chunked_array([pa.array(["v"], type=pa.string())]),
                pa.chunked_array([pa.array([None], type=pa.string())]),
            ],
            schema=schema,
        )
        (report,) = evaluate_rule(
            three_way_yaml(), [table], references=references
        ).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        findings = report.findings
        self.assertEqual(
            [finding.variable_name for finding in findings],
            ["LBEMP", "LBMIS"],
        )
        submitted, absent = findings
        self.assertEqual(submitted.variable_order_number, 2)
        self.assertEqual(
            submitted.values["variable_is_empty"], True
        )
        self.assertEqual(submitted.values["variable_name"], "LBEMP")
        self.assertEqual(absent.variable_order_number, 3)
        self.assertIsNone(absent.values["variable_name"])
        self.assertIsNone(absent.values["variable_is_empty"])
        self.assertEqual(absent.values["define_variable_name"], "LBMIS")
        self.assertEqual(absent.values["define_variable_is_collected"], True)
        self.assertEqual(absent.values["define_variable_has_no_data"], "Yes")


    def test_programmatic_rule_matches_yaml(self):
        references = ReferenceData(
            define=DefineMetadata.from_xml(THREE_WAY_DEFINE),
            library=LibraryMetadata.from_json(
                "sdtmig", "3.4", THREE_WAY_IG
            ),
        )
        schema = pa.schema(
            [pa.field("VISITNUM", pa.string()), pa.field("LBEMP", pa.string())],
            metadata={b"domain": b"LB", b"name": b"LB"},
        )
        table = pa.Table.from_arrays(
            [
                pa.chunked_array([pa.array(["v"], type=pa.string())]),
                pa.chunked_array([pa.array([None], type=pa.string())]),
            ],
            schema=schema,
        )
        rule = Rule.variable_metadata_against_define_library(
            check=BooleanLogic.all(
                [
                    Operator.equal_to(
                        "library_variable_core", value=pa.scalar("Perm")
                    ),
                    BooleanLogic.any(
                        [
                            Operator.empty("variable_name"),
                            Operator.equal_to(
                                "variable_is_empty", value=pa.scalar(True)
                            ),
                        ]
                    ),
                ]
            ),
            message="missing or empty",
            sensitivity="record",
            rule_id="TRITEST",
            output_variables=[
                "variable_name",
                "variable_is_empty",
                "define_variable_name",
                "define_variable_is_collected",
                "define_variable_has_no_data",
            ],
        )
        self.assertEqual(
            rule.evaluate([table], references=references).to_dict(),
            evaluate_rule(three_way_yaml(), [table], references=references).to_dict(),
        )



DEFINE_ITEM_DEFINE = """<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.LB" Name="LB">
        <ItemRef ItemOID="IT.LB.DOMAIN" OrderNumber="1" Role="Identifier"/>
        <ItemRef ItemOID="IT.LB.LBTIM" OrderNumber="2" Role="Timing"/>
      </ItemGroupDef>
      <ItemDef OID="IT.LB.DOMAIN" Name="DOMAIN">
        <def:Origin Type="Collected"/>
        <CodeListRef CodeListOID="CL.DOMAIN"/>
      </ItemDef>
      <ItemDef OID="IT.LB.LBTIM" Name="LBTIM">
        <def:Origin Type="PreAssigned"/>
      </ItemDef>
      <CodeList OID="CL.DOMAIN" Name="Domain" DataType="text">
        <CodeListItem CodedValue="AE" OrderNumber="1">
          <Alias Context="nci:ExtCodeID" Name="C16576"/>
        </CodeListItem>
        <CodeListItem CodedValue="LB" OrderNumber="2">
          <Alias Context="nci:ExtCodeID" Name="C99999"/>
        </CodeListItem>
        <Alias Context="nci:ExtCodeID" Name="C66734"/>
      </CodeList>
    </MetaDataVersion>
  </Study>
</ODM>
"""

DEFINE_ITEM_IG = json.dumps(
    {
        "version": "3.4",
        "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
        "classes": [
            {
                "name": "Findings",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "LB",
                        "ordinal": "1",
                        "datasetVariables": [
                            {
                                "name": "DOMAIN",
                                "ordinal": "1",
                                "simpleDatatype": "Char",
                                "core": "Req",
                                "role": "Identifier",
                            },
                            {
                                "name": "LBTIM",
                                "ordinal": "2",
                                "simpleDatatype": "Char",
                                "core": "Perm",
                                "role": "Identifier",
                            },
                        ],
                    }
                ],
            }
        ],
    }
)

DEFINE_ITEM_CT = json.dumps(
    {
        "version": "2024-09-27",
        "codelists": [
            {
                "conceptId": "C66734",
                "submissionValue": "DOMAIN",
                "extensible": "false",
                "terms": [
                    {"conceptId": "C16576", "submissionValue": "AE"},
                ],
            }
        ],
    }
)


def define_item_yaml(operations, check, outputs):
    return f"""Core: {{Id: TRITEST, Version: "1", Status: Draft}}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Define Item Metadata Check against Library Metadata
Sensitivity: Record
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{Include: [ALL]}}
{operations}Outcome:
  Message: matched
  Output Variables: {outputs}
Check:
{check}"""


class DefineItemLibraryTest(unittest.TestCase):
    """`Define Item Metadata Check against Library Metadata` — a
    schema-only projection: no Arrow fields map the items, and the
    `is_not_contained_by` leaf reads the codelist-code list column
    member-wise while the `$domain_is_custom` Boolean gates it."""

    def setUp(self):
        self.references = ReferenceData(
            define=DefineMetadata.from_xml(DEFINE_ITEM_DEFINE),
            library=LibraryMetadata.from_json(
                "sdtmig", "3.4", DEFINE_ITEM_IG
            ),
            ct_packages=[CtMetadata.from_json("sdtmct-2024-09-27", DEFINE_ITEM_CT)],
        )
        schema = pa.schema(
            [pa.field("COL", pa.string())],
            metadata={b"domain": b"LB", b"name": b"LB"},
        )
        self.table = pa.Table.from_arrays(
            [pa.chunked_array([pa.array([], type=pa.string())])],
            schema=schema,
        )

    def test_codelist_codes_list_output(self):
        """Reduced CORE-900001: DOMAIN's `C99999` term is outside the
        published `C66734` codes — the list output keeps item order."""
        operations = """Operations:
  - id: $domain_is_custom
    operator: domain_is_custom
  - ct_attribute: Term CCODE
    id: $domain_lib_ccode
    operator: get_codelist_attributes
    name: DOMAIN
    ct_conditions:
      - Codelist Code: C66734
"""
        check = """  all:
    - name: $domain_is_custom
      operator: equal_to
      value: false
    - name: define_variable_ccode
      operator: equal_to
      value: C66734
      value_is_literal: true
    - name: define_variable_codelist_coded_codes
      operator: is_not_contained_by
      value: $domain_lib_ccode
"""
        yaml = define_item_yaml(
            operations,
            check,
            "[define_variable_name, define_variable_codelist_coded_codes]",
        )
        (report,) = evaluate_rule(
            yaml, [self.table], references=self.references
        ).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(finding.variable_name, "DOMAIN")
        self.assertEqual(finding.variable_order_number, 1)
        self.assertEqual(
            finding.values["define_variable_codelist_coded_codes"],
            ["C16576", "C99999"],
        )

    def test_programmatic_rule_matches_yaml(self):
        domain_custom = ops.domain_is_custom("$domain_is_custom")
        domain_codes = ops.get_codelist_attributes(
            "$domain_lib_ccode",
            ct_attribute="Term CCODE",
            ct_conditions=[{"Codelist Code": "C66734"}],
        )
        rule = Rule.define_item_metadata_against_library(
            check=BooleanLogic.all(
                [
                    Operator.equal_to(domain_custom, value=pa.scalar(False)),
                    Operator.equal_to(
                        "define_variable_ccode", value=pa.scalar("C66734")
                    ),
                    Operator.is_not_contained_by(
                        "define_variable_codelist_coded_codes", set_id=domain_codes
                    ),
                ]
            ),
            message="matched",
            sensitivity="record",
            rule_id="TRITEST",
            output_variables=[
                "define_variable_name",
                "define_variable_codelist_coded_codes",
            ],
            operations=[domain_custom, domain_codes],
        )
        operations = """Operations:
  - id: $domain_is_custom
    operator: domain_is_custom
  - ct_attribute: Term CCODE
    id: $domain_lib_ccode
    operator: get_codelist_attributes
    name: DOMAIN
    ct_conditions:
      - Codelist Code: C66734
"""
        check = """  all:
    - name: $domain_is_custom
      operator: equal_to
      value: false
    - name: define_variable_ccode
      operator: equal_to
      value: C66734
      value_is_literal: true
    - name: define_variable_codelist_coded_codes
      operator: is_not_contained_by
      value: $domain_lib_ccode
"""
        yaml = define_item_yaml(
            operations,
            check,
            "[define_variable_name, define_variable_codelist_coded_codes]",
        )
        self.assertEqual(
            rule.evaluate([self.table], references=self.references).to_dict(),
            evaluate_rule(yaml, [self.table], references=self.references).to_dict(),
        )

    def test_role_mismatch_finding(self):
        """Reduced CORE-900002: `LBTIM` — Define `Timing` vs Library
        `Identifier` — is the only flagged item, ordered by ItemRef."""
        check = """  all:
    - name: define_variable_name
      operator: non_empty
    - name: define_variable_role
      operator: non_empty
    - name: define_variable_role
      operator: not_equal_to
      value: library_variable_role
"""
        yaml = define_item_yaml(
            "",
            check,
            "[define_variable_name, define_variable_role]",
        )
        (report,) = evaluate_rule(
            yaml, [self.table], references=self.references
        ).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(finding.variable_name, "LBTIM")
        self.assertEqual(finding.variable_order_number, 2)
        self.assertEqual(finding.values["define_variable_role"], "Timing")


if __name__ == "__main__":
    unittest.main()

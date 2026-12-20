"""`Dataset Contents Check against Define XML` through the public
Python API — reduced CORE-900002: the `ItemGroupDef`'s declared
`KeySequence` columns project onto the loaded rows, a duplicated
key tuple fails every occurrence, and the Boolean flag plus
comma-joined sequence text surface as typed outputs."""

import unittest

import pyarrow as pa

from core_rs import DefineMetadata, LibraryMetadata, ReferenceData, evaluate_rule

from case_runner import submission, table_with_attributes


DEFINE_XML = """<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.AE" Name="AE">
        <ItemRef ItemOID="IT.AE.AESEQ" OrderNumber="1" KeySequence="2"/>
        <ItemRef ItemOID="IT.AE.STUDYID" OrderNumber="2" KeySequence="1"/>
      </ItemGroupDef>
      <ItemDef OID="IT.AE.AESEQ" Name="AESEQ"/>
      <ItemDef OID="IT.AE.STUDYID" Name="STUDYID"/>
    </MetaDataVersion>
  </Study>
</ODM>
"""

RULE_YAML = """\
Core: {Id: CONTEST, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Dataset Contents Check against Define XML
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: record is not unique by the dataset keys
  Output Variables: [define_dataset_key_sequence, define_key_sequence_is_unique]
Check:
  all:
    - name: define_dataset_key_sequence
      operator: non_empty
    - name: define_key_sequence_is_unique
      operator: equal_to
      value: false
      value_is_literal: true
"""


def ae_table(studyids, aeseqs):
    return pa.Table.from_arrays(
        [pa.array(studyids), pa.array(aeseqs)],
        schema=pa.schema(
            [pa.field("STUDYID", pa.string()), pa.field("AESEQ", pa.string())],
            metadata={b"name": b"AE"},
        ),
    )


class DefineContentsRuleTest(unittest.TestCase):
    def setUp(self):
        self.references = ReferenceData(define=DefineMetadata.from_xml(DEFINE_XML))

    def test_duplicated_key_tuple_fails_each_occurrence(self):
        result = evaluate_rule(
            RULE_YAML,
            [ae_table(["S1", "S1", "S2"], ["1", "1", "1"])],
            references=self.references,
        )
        self.assertEqual(result.status, "accepted")
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        # ("S1", "1") occupies rows 0 and 1 — both flag.
        self.assertEqual(
            [finding.row_number for finding in report.findings], [1, 2]
        )
        self.assertEqual(
            report.findings[0].values,
            {
                "define_dataset_key_sequence": "STUDYID,AESEQ",
                "define_key_sequence_is_unique": False,
            },
        )

    def test_unique_rows_pass(self):
        result = evaluate_rule(
            RULE_YAML,
            [ae_table(["S1", "S2"], ["1", "2"])],
            references=self.references,
        )
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "pass"))
        self.assertEqual(report.findings, ())

    def test_duplicate_key_across_fragments_reports_both_files(self):
        parts = [
            table_with_attributes(
                ae_table(["S1"], ["1"]), name=f"AE{index}", domain="AE",
                dataset_kind="split", file_name=f"ae{index}.xpt",
            )
            for index in (1, 2)
        ]
        result = evaluate_rule(RULE_YAML, parts, references=self.references)
        self.assertEqual(
            [(report.file_name, [finding.row_number for finding in report.findings])
             for report in result.reports],
            [("ae1.xpt", [1]), ("ae2.xpt", [1])],
        )

        no_keys = DEFINE_XML.replace(' KeySequence="1"', '').replace(' KeySequence="2"', '')
        references = ReferenceData(define=DefineMetadata.from_xml(no_keys))
        rule = RULE_YAML.split("Check:")[0] + (
            "Check:\n  all:\n    - {name: define_dataset_key_sequence, operator: empty}\n"
        )
        result = evaluate_rule(rule, parts, references=references)
        self.assertEqual(
            [report.findings[0].values["define_dataset_key_sequence"] for report in result.reports],
            [None, None],
        )

    def test_custom_events_domain_without_term_fails(self):
        """Reduced CORE-900001 at `Sensitivity: Dataset` — the
        custom-domain `domain_is_custom` read, the Define class, and
        the absent `--TERM` conjunct produce one dataset finding."""
        define_xml = """<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.ZZ" Name="ZZ" def:IsNonStandard="Yes">
        <def:Class Name="EVENTS"/>
        <ItemRef ItemOID="IT.ZZ.ZZORRES" OrderNumber="1"/>
      </ItemGroupDef>
      <ItemDef OID="IT.ZZ.ZZORRES" Name="ZZORRES"/>
    </MetaDataVersion>
  </Study>
</ODM>
"""
        ig_json = """{
            "version": "3.4",
            "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
            "classes": [{"name": "Findings", "ordinal": "1", "datasets": [
                {"name": "LB", "ordinal": "1", "datasetVariables": [
                    {"name": "STUDYID", "ordinal": "1", "core": "Req"}]}]}]
        }"""
        references = ReferenceData(
            define=DefineMetadata.from_xml(define_xml),
            library=LibraryMetadata.from_json("sdtmig", "3.4", ig_json),
        )
        rule = RULE_YAML.replace("Sensitivity: Record", "Sensitivity: Dataset").replace(
            "Outcome:",
            "Operations:\n  - id: $domain_is_custom\n    operator: domain_is_custom\nOutcome:",
        ).replace(
            "Output Variables: [define_dataset_key_sequence, define_key_sequence_is_unique]",
            "Output Variables: [domain, --TERM, define_dataset_class]",
        ).replace(
            """  all:
    - name: define_dataset_key_sequence
      operator: non_empty
    - name: define_key_sequence_is_unique
      operator: equal_to
      value: false
      value_is_literal: true""",
            """  all:
    - name: $domain_is_custom
      operator: equal_to
      value: true
    - name: define_dataset_class
      operator: equal_to
      value: EVENTS
      value_is_literal: true
    - name: --TERM
      operator: not_exists""",
        )
        zz = pa.Table.from_arrays(
            [pa.array(["ZZ"]), pa.array(["a"])],
            schema=pa.schema(
                [pa.field("DOMAIN", pa.string()), pa.field("ZZORRES", pa.string())],
                metadata={b"name": b"ZZ", b"domain": b"ZZ"},
            ),
        )
        result = evaluate_rule(rule, [zz], references=references)
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(finding.failing_row_numbers, (1,))
        self.assertEqual(finding.values["domain"]["value"], "ZZ")
        self.assertEqual(
            finding.values["ZZTERM"]["value"], "Not in dataset"
        )
        self.assertEqual(
            finding.values["define_dataset_class"]["value"], "EVENTS"
        )

    def test_supplemental_value_list_declares_a_virtual_parent_key(self):
        """Reduced CORE-900002 negative/02: `SUPPAE`'s `QVAL` value
        list declares `AETRTEM` as `AE`'s fourth key at ordinal 4 —
        the linked qualifier joins the uniqueness tuple while
        `SUPPAE` keeps its own physical six-key sequence."""
        define_xml = """<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.AE" Name="AE" Domain="AE">
        <ItemRef ItemOID="IT.AE.STUDYID" OrderNumber="1" KeySequence="1"/>
        <ItemRef ItemOID="IT.AE.USUBJID" OrderNumber="2" KeySequence="2"/>
        <ItemRef ItemOID="IT.AE.AEDECOD" OrderNumber="3" KeySequence="3"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.SUPPAE" Name="SUPPAE" Domain="AE">
        <ItemRef ItemOID="IT.SUPPAE.STUDYID" OrderNumber="1" KeySequence="1"/>
        <ItemRef ItemOID="IT.SUPPAE.RDOMAIN" OrderNumber="2" KeySequence="2"/>
        <ItemRef ItemOID="IT.SUPPAE.USUBJID" OrderNumber="3" KeySequence="3"/>
        <ItemRef ItemOID="IT.SUPPAE.IDVAR" OrderNumber="4" KeySequence="4"/>
        <ItemRef ItemOID="IT.SUPPAE.IDVARVAL" OrderNumber="5" KeySequence="5"/>
        <ItemRef ItemOID="IT.SUPPAE.QNAM" OrderNumber="6" KeySequence="6"/>
        <ItemRef ItemOID="IT.SUPPAE.QVAL" OrderNumber="7"/>
      </ItemGroupDef>
      <def:ValueListDef OID="VL.SUPPAE">
        <ItemRef ItemOID="IT.SUPPAE.QVAL.AETRTEM" OrderNumber="1" KeySequence="4"/>
      </def:ValueListDef>
      <ItemDef OID="IT.AE.STUDYID" Name="STUDYID"/>
      <ItemDef OID="IT.AE.USUBJID" Name="USUBJID"/>
      <ItemDef OID="IT.AE.AEDECOD" Name="AEDECOD"/>
      <ItemDef OID="IT.SUPPAE.STUDYID" Name="STUDYID"/>
      <ItemDef OID="IT.SUPPAE.RDOMAIN" Name="RDOMAIN"/>
      <ItemDef OID="IT.SUPPAE.USUBJID" Name="USUBJID"/>
      <ItemDef OID="IT.SUPPAE.IDVAR" Name="IDVAR"/>
      <ItemDef OID="IT.SUPPAE.IDVARVAL" Name="IDVARVAL"/>
      <ItemDef OID="IT.SUPPAE.QNAM" Name="QNAM"/>
      <ItemDef OID="IT.SUPPAE.QVAL" Name="QVAL">
        <def:ValueListRef ValueListOID="VL.SUPPAE"/>
      </ItemDef>
      <ItemDef OID="IT.SUPPAE.QVAL.AETRTEM" Name="AETRTEM"/>
    </MetaDataVersion>
  </Study>
</ODM>
"""
        ae = pa.table(
            {
                "STUDYID": pa.array(["S1", "S1", "S1", "S1"]),
                "USUBJID": pa.array(["U1", "U1", "U1", "U2"]),
                "AEDECOD": pa.array(["DEC", "DEC", "DEC", "DEC"]),
            }
        )
        suppae = pa.table(
            {
                name: pa.array(list(column), type=pa.string())
                for name, column in zip(
                    [
                        "STUDYID",
                        "USUBJID",
                        "RDOMAIN",
                        "QNAM",
                        "QVAL",
                        "IDVAR",
                        "IDVARVAL",
                    ],
                    zip(
                        ("S1", "U1", "AE", "AETRTEM", "Y", None, None),
                        ("S1", "U1", "AE", "AETRTEM", "Y", None, None),
                        ("S1", "U2", "AE", "AETRTEM", "N", None, None),
                    ),
                )
            }
        )
        tables = submission(
            {"ae-id": ae, "suppae-id": suppae},
            {"dataset_id": "ae-id", "name": "AE", "domain": "AE"},
            {
                "dataset_id": "suppae-id",
                "name": "SUPPAE",
                "domain": "SUPPAE",
                "dataset_kind": "supplemental",
                "parent_domain": "AE",
            },
        )
        references = ReferenceData(define=DefineMetadata.from_xml(define_xml))
        ae_report, suppae_report = evaluate_rule(
            RULE_YAML, tables, references=references
        ).reports
        # ("S1","U1","DEC","Y") repeats across the first three rows;
        # the U2 row's differing QVAL keeps it unique.
        self.assertEqual(
            (ae_report.status, ae_report.outcome), ("succeeded", "fail")
        )
        self.assertEqual(
            [finding.row_number for finding in ae_report.findings], [1, 2, 3]
        )
        self.assertEqual(
            ae_report.findings[0].values["define_dataset_key_sequence"],
            "STUDYID,USUBJID,AEDECOD,AETRTEM",
        )
        self.assertFalse(
            ae_report.findings[0].values["define_key_sequence_is_unique"]
        )
        # `SUPPAE` reads its physical keys only — its two identical
        # qualifier rows share the declared six-name tuple.
        self.assertEqual(
            (suppae_report.status, suppae_report.outcome),
            ("succeeded", "fail"),
        )
        self.assertEqual(
            [finding.row_number for finding in suppae_report.findings],
            [1, 2],
        )
        self.assertEqual(
            suppae_report.findings[0].values["define_dataset_key_sequence"],
            "STUDYID,RDOMAIN,USUBJID,IDVAR,IDVARVAL,QNAM",
        )


if __name__ == "__main__":
    unittest.main()

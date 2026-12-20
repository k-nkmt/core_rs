"""The MedDRA version leaf `is_not_latest_available_external_dictionary_version`
through the public Python API: direct `Plan.collect` over literal,
column, and symbolic version operands, and the CORE-900001-shaped
`Sensitivity: Dataset` `Match Datasets` rule in YAML and code-built
forms."""

import unittest

import pyarrow as pa

from core_rs import (
    BasicMatch,
    BooleanLogic,
    DefineMetadata,
    Operator,
    ReferenceData,
    Rule,
    Scope,
    evaluate_rule,
)
from core_rs import operations as ops

DEFINE_MEDDRA = """<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S"><MetaDataVersion OID="M" def:DefineVersion="2.1.0">
    <ItemGroupDef OID="IG.AE" Name="AE"/>
    <ItemGroupDef OID="IG.TS" Name="TS"/>
    <CodeList OID="C"><ExternalCodeList Dictionary="MedDRA" Version="28.1"/></CodeList>
  </MetaDataVersion></Study>
</ODM>"""

DEFINE_NO_MEDDRA = """<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S"><MetaDataVersion OID="M" def:DefineVersion="2.1.0">
    <ItemGroupDef OID="IG.AE" Name="AE"/>
    <CodeList OID="C"/>
  </MetaDataVersion></Study>
</ODM>"""

MEDDRA_RULE = """\
Core:
  Id: MEDVER
  Version: "1"
  Status: Draft
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Dataset
Scope:
  Classes:
    Include: [ALL]
  Domains:
    Include: [AE]
Outcome:
  Message: stale meddra
  Output Variables:
    - STUDYID
    - TSPARMCD
    - TSVAL
    - $define_meddra_version
Check:
  all:
    - name: TSPARMCD
      operator: equal_to
      value: SSTDTC
      value_is_literal: true
    - name: TSVAL
      operator: is_not_latest_available_external_dictionary_version
      external_dictionary_type: meddra
      version: $define_meddra_version
Match Datasets:
  - Name: TS
    Keys:
      - STUDYID
Operations:
  - id: $define_meddra_version
    operator: get_define_external_dictionary_version
    external_dictionary_type: meddra
"""


def references(xml=DEFINE_MEDDRA):
    return ReferenceData(define=DefineMetadata.from_xml(xml))


def ae_table(study_ids):
    return pa.table(
        {
            "STUDYID": pa.array(study_ids, type=pa.string()),
            "AETERM": pa.array(["TERM"] * len(study_ids), type=pa.string()),
        }
    ).replace_schema_metadata({b"name": b"AE", b"domain": b"AE"})


def ts_table(rows):
    return pa.table(
        {
            "STUDYID": pa.array([row[0] for row in rows], type=pa.string()),
            "TSPARMCD": pa.array([row[1] for row in rows], type=pa.string()),
            "TSVAL": pa.array([row[2] for row in rows], type=pa.string()),
        }
    ).replace_schema_metadata({b"name": b"TS", b"domain": b"TS"})


def start_table(values):
    return pa.table(
        {"TSVAL": pa.array(values, type=pa.string())}
    ).replace_schema_metadata({b"domain": b"TS"})


class MeddraVersionTest(unittest.TestCase):
    def test_direct_literal_release_in_force_at_start(self):
        plan = Operator.is_not_latest_available_external_dictionary_version(
            "TSVAL", version="28.1"
        )
        # 28.1 released 2025-09-01; 29.0 superseded it 2026-03-01.
        tags = plan.collect(
            start_table(["2025-10-01", "2025-09-01", "2025-08-31", "2026-04-01"])
        )
        self.assertEqual(tags.to_pylist(), ["pass", "pass", "fail", "fail"])

    def test_direct_null_and_malformed_starts(self):
        plan = Operator.is_not_latest_available_external_dictionary_version(
            "TSVAL", version="28.1"
        )
        tags = plan.collect(start_table([None, "2019-01-01"]))
        self.assertEqual(tags.to_pylist(), ["fail", "fail"])
        with self.assertRaises(ValueError):
            plan.collect(start_table(["not-a-date"]))

    def test_direct_column_operand_and_null_version(self):
        plan = Operator.is_not_latest_available_external_dictionary_version(
            "TSVAL", version_column="AEVER"
        )
        table = pa.table(
            {
                "TSVAL": pa.array(["2025-10-01", "2025-10-01"], type=pa.string()),
                "AEVER": pa.array(["28.1", "28.0"], type=pa.string()),
            }
        ).replace_schema_metadata({b"domain": b"TS"})
        self.assertEqual(plan.collect(table).to_pylist(), ["pass", "fail"])
        null_version = pa.table(
            {
                "TSVAL": pa.array(["2025-10-01"], type=pa.string()),
                "AEVER": pa.array([None], type=pa.string()),
            }
        ).replace_schema_metadata({b"domain": b"TS"})
        with self.assertRaises(ValueError):
            plan.collect(null_version)

    def test_operand_forms_are_exclusive(self):
        with self.assertRaises(ValueError):
            Operator.is_not_latest_available_external_dictionary_version(
                "TSVAL", version="28.1", version_column="AEVER"
            )
        with self.assertRaises(ValueError):
            Operator.is_not_latest_available_external_dictionary_version("TSVAL")
        with self.assertRaises(ValueError):
            Operator.is_not_latest_available_external_dictionary_version(
                "TSVAL", version_id="version"
            )
        # A symbolic operand binds only inside a Rule.
        symbolic = Operator.is_not_latest_available_external_dictionary_version(
            "TSVAL", version_id="$define_meddra_version"
        )
        with self.assertRaises(ValueError):
            symbolic.collect(start_table(["2025-10-01"]))

    def test_matched_dataset_finding_pairs_and_deduplicates(self):
        result = evaluate_rule(
            MEDDRA_RULE,
            [
                ae_table(["01", "01"]),
                ts_table([("01", "SSTDTC", "2026-04-01")]),
            ],
            references=references(),
        )
        report = result.reports[0]
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(len(report.findings), 1)
        finding = report.findings[0]
        self.assertEqual(finding.failing_row_numbers, (1, 2))
        self.assertEqual(finding.matched_rows, ((1, 1), (2, 1)))
        # One shared right row contributes each right output once;
        # STUDYID reads from the left (input 0), the TS columns from
        # input 1.
        values = finding.values
        self.assertEqual(values["STUDYID"]["value"], "01")
        self.assertEqual(values["STUDYID"]["source_input_index"], 0)
        self.assertEqual(values["TSPARMCD"]["source_input_index"], 1)
        self.assertEqual(values["TSVAL"]["source_input_index"], 1)
        tsval_contributions = values["TSVAL"]["contributions"]
        self.assertEqual(len(tsval_contributions), 1)
        self.assertEqual(
            tsval_contributions[0]["value"], "2026-04-01"
        )
        self.assertEqual(
            values["$define_meddra_version"]["value"], "28.1"
        )

    def test_guard_ignores_unrelated_ts_parameter_rows(self):
        result = evaluate_rule(
            MEDDRA_RULE,
            [
                ae_table(["01", "02"]),
                ts_table(
                    [
                        ("01", "SSTDTC", "2025-10-01"),
                        ("02", "RFSTDTC", "not-a-date"),
                    ]
                ),
            ],
            references=references(),
        )
        report = result.reports[0]
        self.assertEqual((report.status, report.outcome), ("succeeded", "pass"))
        self.assertEqual(report.findings, ())

    def test_missing_declaration_is_incomplete(self):
        result = evaluate_rule(
            MEDDRA_RULE,
            [ae_table(["01"]), ts_table([("01", "SSTDTC", "2026-04-01")])],
            references=references(DEFINE_NO_MEDDRA),
        )
        report = result.reports[0]
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_reference")

    def test_code_built_rule_matches_yaml(self):
        built = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.equal_to(
                        "TSPARMCD", value=pa.scalar("SSTDTC")
                    ),
                    Operator.is_not_latest_available_external_dictionary_version(
                        "TSVAL", version_id="$define_meddra_version"
                    ),
                ]
            ),
            message="stale meddra",
            sensitivity="dataset",
            basic_match=BasicMatch("TS", [("STUDYID", "STUDYID")]),
            operations=[
                ops.get_define_external_dictionary_version(
                    "$define_meddra_version", external_dictionary_type="meddra"
                )
            ],
            output_variables=[
                "STUDYID",
                "TSPARMCD",
                "TSVAL",
                "$define_meddra_version",
            ],
            scope=Scope(domains_include=["AE"]),
        )
        tables = [
            ae_table(["01", "01"]),
            ts_table([("01", "SSTDTC", "2026-04-01")]),
        ]
        yaml_report = evaluate_rule(
            MEDDRA_RULE, tables, references=references()
        ).reports[0]
        built_report = built.evaluate(tables, references=references()).reports[0]
        self.assertEqual(
            (built_report.status, built_report.outcome),
            (yaml_report.status, yaml_report.outcome),
        )
        built_finding = built_report.findings[0]
        yaml_finding = yaml_report.findings[0]
        self.assertEqual(
            built_finding.failing_row_numbers, yaml_finding.failing_row_numbers
        )
        self.assertEqual(built_finding.matched_rows, yaml_finding.matched_rows)


if __name__ == "__main__":
    unittest.main()

"""External dictionary lookups through the public Python API:
`ExternalDictionary.from_files` construction, `ReferenceData`
registration, `Operator.external_dictionary` direct `Plan.collect`
evaluation, and YAML/code-built rules sharing one loaded
dictionary — plus the missing-reference contract."""

import unittest

import pyarrow as pa

from core_rs import (
    BooleanLogic,
    DefineMetadata,
    ExternalDictionary,
    Operations,
    Operator,
    ReferenceData,
    Rule,
    evaluate_rule,
)
from core_rs import operations as ops

UNII = (
    "UNII\tDisplay Name\tRN\n"
    "0001H6R5H1\tCEROUS SALICYLATE\t526-17-0\n"
    "0002\tALPHA, BETA;  GAMMA\t\n"
    "0003\tLEADING   AND TRAILING  \t\n"
)

MEDRT_FILES = [
    ("MEDRT.txt", "MED-RT Term\tN0000000060\tMED-RT\nOther\tN0000009999\tMED-RT\n"),
    (
        "MEDRT_Release_Notes.txt",
        "April 2026 MED-RT (version name 2026.04.06)\n\nnotes\n",
    ),
]

SNOMED_ROW = "{id}\t20000000\t{active}\t999999999999999999\t{concept}\ten\t999999999999999999\t{term}\t999999999999999999\n"
SNOMED_HEADER = "id\teffectiveTime\tactive\tmoduleId\tconceptId\tlanguageCode\ttypeId\tterm\tcaseSignificanceId\n"
SNOMED = SNOMED_HEADER + SNOMED_ROW.format(
    id="0001", active="1", concept="100000000", term="Description term"
)

MEDDRA_FILES = [
    ("meddra_release.asc", "29.0$ENG$Test\n"),
    ("llt.asc", "10000001$LLT TERM$20000001$$$$$$$N$$\n"),
    ("pt.asc", "20000001$PT ONLY TERM$$30000001$$$$$$$$\n"),
    ("hlt.asc", "30000001$OVERLAPPING TERM$$$$$$$$$\n"),
    ("hlgt.asc", ""),
    ("soc.asc", ""),
]

WHODRUG_FILES = [
    ("Version.csv", '"WHODRUG GLOBAL B3 September 1, 2020",GLOBALB3Sep20\n'),
    ("INA.csv", "A01AA,4,LEVEL A01AA\n"),
    ("DDA.csv", "123456,01,001,0,A01AA,0,*\n"),
    ("DD.csv", "123456,,,,,,,,,,,DRUG A\n"),
]

LOINC = (
    "LOINC_NUM,COMPONENT,STATUS,VersionLastChanged\n"
    '"100-1","TEST A","ACTIVE","2.9"\n'
    '"100-2","TEST B","ACTIVE","2.10"\n'
)

# Rows exercising the CORE-900002 failure modes: an active code
# admitted by the declared version, a DEPRECATED code, and a code
# introduced after the declared version.
LOINC_VERSIONED = (
    "LOINC_NUM,COMPONENT,STATUS,VersionLastChanged\n"
    '"100-1","TEST A","ACTIVE","2.9"\n'
    '"100-2","TEST B","DEPRECATED","2.9"\n'
    '"100-3","TEST C","ACTIVE","2.80"\n'
)

DEFINE_LOINC = """<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.LB" Name="LB"/>
      <CodeList OID="C"><ExternalCodeList Dictionary="LOINC" Version="2.74"/></CodeList>
    </MetaDataVersion>
  </Study>
</ODM>
"""

VERSION_CHECK = """  any:
    - name: $define_v
      operator: greater_than
      value: $dict_v
    - name: --LOINC
      operator: is_valid_loinc_code_reference
      filter_attribute: status
      filter_value: DEPRECATED
    - name: --LOINC
      operator: is_not_valid_loinc_code_reference
      filter_attribute: version
      filter_value: $define_v
"""

VERSION_OPERATIONS = """Operations:
  - id: $define_v
    operator: get_define_external_dictionary_version
    external_dictionary_type: loinc
  - id: $dict_v
    operator: get_external_dictionary_version
    external_dictionary_type: loinc
"""


def loinc_versioned():
    return ExternalDictionary.from_files(
        "loinc", [("Loinc.csv", LOINC_VERSIONED)], distribution_version="2.82"
    )


def loinc_references(define_xml=DEFINE_LOINC):
    return ReferenceData(
        define=DefineMetadata.from_xml(define_xml),
        external_dictionaries=[loinc_versioned()],
    )


def loinc_table(values):
    return pa.table(
        {
            "LBLOINC": pa.array(values, type=pa.string()),
            "LBTESTCD": pa.array(["TESTA"] * len(values), type=pa.string()),
        }
    ).replace_schema_metadata({b"domain": b"LB"})



def dictionary_yaml(check):
    return f"""\
Core: {{Id: EXTDICT, Version: "1", Status: Draft}}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{Include: [ALL]}}
Outcome:
  Message: dictionary miss
Check:
{check}"""


UNII_CHECK = """\
  all:
    - name: USUBJID
      operator: is_not_valid_unii_code_reference
"""


def table(values):
    return pa.table({"USUBJID": pa.array(values, type=pa.string())})


def unii(contents=UNII):
    return ExternalDictionary.from_files(
        "unii", [("UNII_Records_10Apr2026.txt", contents)]
    )


class ExternalDictionaryTest(unittest.TestCase):
    def test_from_files_accepts_str_and_bytes(self):
        dictionary = ExternalDictionary.from_files(
            "UNII",
            [("UNII_Records_10Apr2026.txt", UNII.encode("utf-8"))],
        )
        self.assertEqual(dictionary.dictionary_type, "unii")
        self.assertEqual(dictionary.version, "10Apr2026")
        with self.assertRaises(TypeError):
            ExternalDictionary.from_files("unii", [("f.txt", 12)])
        with self.assertRaises(TypeError):
            ExternalDictionary.from_files("unii", "not-an-iterable")
        with self.assertRaises(ValueError):
            ExternalDictionary.from_files("no_such_family", [])
        with self.assertRaises(ValueError):
            ExternalDictionary.from_files("unii", [("f.txt", "x")])

    def test_snomed_malformed_rf2_name_is_value_error(self):
        # A recognized RF2 name whose language bytes are non-ASCII is
        # a malformed candidate — `ValueError`, not a silent skip.
        with self.assertRaises(ValueError):
            ExternalDictionary.from_files(
                "snomed",
                [
                    (
                        "sct2_Description_Full-日本_INT_20990101.txt",
                        "id\tterm\n1\ta\n",
                    )
                ],
            )

    def test_unii_direct_lookup(self):
        references = ReferenceData(external_dictionaries=[unii()])
        plan = Operator.external_dictionary(
            "USUBJID", operator="is_not_valid_unii_code_reference"
        )
        tags = plan.collect(
            table(["MISSING", "0001H6R5H1", None]), references=references
        )
        # A null cell is a non-match, so `is_not_valid_*` fails it.
        self.assertEqual(tags.to_pylist(), ["fail", "pass", "fail"])

    def test_yaml_and_code_built_reports_match_and_reuse_one_dictionary(self):
        references = ReferenceData(external_dictionaries=[unii()])
        yaml_result = evaluate_rule(
            dictionary_yaml(UNII_CHECK),
            [table(["MISSING", "0001H6R5H1", "0003"])],
            references=references,
        )
        (yaml_report,) = yaml_result.reports
        self.assertEqual(
            (yaml_report.status, yaml_report.outcome), ("succeeded", "fail")
        )
        self.assertEqual([f.row_number for f in yaml_report.findings], [1])
        built = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.external_dictionary(
                        "USUBJID",
                        operator="is_not_valid_unii_code_reference",
                    )
                ]
            ),
            message="dictionary miss",
            sensitivity="record",
        )
        (built_report,) = built.evaluate(
            [table(["MISSING", "0001H6R5H1", "0003"])], references=references
        ).reports
        self.assertEqual(built_report.outcome, yaml_report.outcome)
        self.assertEqual(
            [f.row_number for f in built_report.findings],
            [f.row_number for f in yaml_report.findings],
        )

    def test_missing_reference_direct_raises_and_rule_is_incomplete(self):
        plan = Operator.external_dictionary(
            "USUBJID", operator="is_not_valid_unii_code_reference"
        )
        with self.assertRaises(ValueError):
            plan.collect(table(["0002"]))
        (report,) = evaluate_rule(
            dictionary_yaml(UNII_CHECK), [table(["0002"])]
        ).reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_reference")

    def test_duplicate_family_is_rejected(self):
        dictionary = unii()
        with self.assertRaises(ValueError):
            ReferenceData(external_dictionaries=[dictionary, dictionary])
        with self.assertRaises(TypeError):
            ReferenceData(external_dictionaries=["not-a-dictionary"])

    def test_meddra_loinc_medrt_snomed_whodrug_smoke(self):
        cases = [
            (
                "meddra",
                MEDDRA_FILES,
                "is_not_valid_meddra_code_reference",
                ["MISSING", "10000001"],
                ["fail", "pass"],
            ),
            (
                "loinc",
                [("Loinc.csv", LOINC)],
                "is_not_valid_loinc_code_reference",
                ["MISSING", "100-1"],
                ["fail", "pass"],
            ),
            (
                "medrt",
                MEDRT_FILES,
                "is_not_valid_medrt_code_reference",
                ["MISSING", "N0000000060"],
                ["fail", "pass"],
            ),
            (
                "snomed",
                [("sct2_Description_Full-en_INT_20990101.txt", SNOMED)],
                "is_not_valid_snomed_code_reference",
                ["MISSING", "0001"],
                ["fail", "pass"],
            ),
            (
                "whodrug",
                WHODRUG_FILES,
                "is_not_valid_whodrug_term_reference",
                ["MISSING", "DRUG A"],
                ["fail", "pass"],
            ),
        ]
        for family, files, operator, values, expected in cases:
            with self.subTest(family):
                references = ReferenceData(
                    external_dictionaries=[
                        ExternalDictionary.from_files(family, files)
                    ]
                )
                plan = Operator.external_dictionary("USUBJID", operator=operator)
                self.assertEqual(
                    plan.collect(table(values), references=references).to_pylist(),
                    expected,
                )


class DictionaryVersionTest(unittest.TestCase):
    def test_standalone_version_operations(self):
        self.assertEqual(
            Operations.get_external_dictionary_version(loinc_versioned()),
            "2.82",
        )
        no_version = ExternalDictionary.from_files(
            "loinc", [("Loinc.csv", LOINC_VERSIONED)]
        )
        with self.assertRaises(ValueError):
            Operations.get_external_dictionary_version(no_version)
        with self.assertRaises(TypeError):
            Operations.get_external_dictionary_version("not-a-dictionary")

        define = DefineMetadata.from_xml(DEFINE_LOINC)
        self.assertEqual(
            Operations.get_define_external_dictionary_version(
                define, dictionary_type="LoInC"
            ),
            "2.74",
        )
        with self.assertRaises(ValueError):
            Operations.get_define_external_dictionary_version(
                define, dictionary_type="unii"
            )
        with self.assertRaises(ValueError):
            Operations.get_define_external_dictionary_version(
                define, dictionary_type="bogus"
            )
        with self.assertRaises(TypeError):
            Operations.get_define_external_dictionary_version(
                "not-a-define", dictionary_type="loinc"
            )

    def test_filter_id_is_exclusive_and_symbolic_only(self):
        with self.assertRaises(ValueError):
            Operator.external_dictionary(
                "LBLOINC",
                operator="is_not_valid_loinc_code_reference",
                filter_id="$v",
                filter_value="2.74",
            )
        with self.assertRaises(ValueError):
            Operator.external_dictionary(
                "LBLOINC",
                operator="is_not_valid_loinc_code_reference",
                filter_id="v",
            )
        with self.assertRaises(TypeError):
            Operator.external_dictionary(
                "LBLOINC",
                operator="is_not_valid_loinc_code_reference",
                filter_id=1,
            )
        # A symbolic leaf does not evaluate outside a rule — the
        # `$id` binds the declared version inside the rule only.
        plan = Operator.external_dictionary(
            "LBLOINC",
            operator="is_not_valid_loinc_code_reference",
            filter_id="$define_v",
        )
        with self.assertRaises(ValueError):
            plan.collect(
                loinc_table(["100-1"]), references=loinc_references()
            )

    def test_yaml_and_built_versioned_rule_match(self):
        yaml = f"""Core: {{Id: EXTVER, Version: "1", Status: Draft}}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{Include: [ALL]}}
Outcome:
  Message: bad loinc
  Output Variables: [LBLOINC, $define_v]
{VERSION_OPERATIONS}Check:
{VERSION_CHECK}"""
        references = loinc_references()
        rows = ["100-1", "100-2", "100-3"]
        (yaml_report,) = evaluate_rule(
            yaml, [loinc_table(rows)], references=references
        ).reports
        # The DEPRECATED code and the code introduced in 2.80 — past
        # the declared 2.74 — each fail independently.
        self.assertEqual(yaml_report.outcome, "fail")
        self.assertEqual(
            [f.row_number for f in yaml_report.findings], [2, 3]
        )
        self.assertEqual(
            yaml_report.findings[0].values["$define_v"], "2.74"
        )

        built = Rule.record_data(
            check=BooleanLogic.any(
                [
                    Operator.greater_than("$define_v", column="$dict_v"),
                    Operator.external_dictionary(
                        "--LOINC",
                        operator="is_valid_loinc_code_reference",
                        filter_attribute="status",
                        filter_value="DEPRECATED",
                    ),
                    Operator.external_dictionary(
                        "--LOINC",
                        operator="is_not_valid_loinc_code_reference",
                        filter_id="$define_v",
                    ),
                ]
            ),
            message="bad loinc",
            sensitivity="record",
            output_variables=["LBLOINC", "$define_v"],
            operations=[
                ops.get_define_external_dictionary_version(
                    "$define_v", external_dictionary_type="loinc"
                ),
                ops.get_external_dictionary_version(
                    "$dict_v", external_dictionary_type="loinc"
                ),
            ],
        )
        (built_report,) = built.evaluate(
            [loinc_table(rows)], references=references
        ).reports
        self.assertEqual(built_report.outcome, yaml_report.outcome)
        self.assertEqual(
            [f.row_number for f in built_report.findings],
            [f.row_number for f in yaml_report.findings],
        )

    def test_missing_version_reference_is_incomplete(self):
        yaml = f"""\
Core: {{Id: EXTVER, Version: "1", Status: Draft}}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{Include: [ALL]}}
Outcome:
  Message: bad loinc
{VERSION_OPERATIONS}Check:
{VERSION_CHECK}"""
        undeclared = DEFINE_LOINC.replace(
            '    <CodeList OID="C"><ExternalCodeList Dictionary="LOINC" Version="2.74"/></CodeList>\n',
            "",
        )
        for references in (
            # A define without the LOINC declaration.
            loinc_references(undeclared),
            # No dictionary registered at all.
            ReferenceData(define=DefineMetadata.from_xml(DEFINE_LOINC)),
        ):
            (report,) = evaluate_rule(
                yaml, [loinc_table(["100-1"])], references=references
            ).reports
            self.assertEqual(report.status, "incomplete")
            self.assertEqual(report.diagnostic.code, "missing_reference")

    def test_record_outputs_carry_arrow_numeric_family(self):
        # A MedDRA LLT code lookup on --LLTCD (CORE-900001 shape):
        # the numeric code column fails at row 1 and the Record
        # outputs surface Int32/Float32/UInt64 cells losslessly.
        references = ReferenceData(
            external_dictionaries=[
                ExternalDictionary.from_files("meddra", MEDDRA_FILES)
            ]
        )
        yaml_text = dictionary_yaml(NUMERIC_CHECK).replace(
            "  Message: dictionary miss",
            "  Message: dictionary miss\n"
            "  Output Variables:\n"
            "    - AELLTCD\n    - AETERM",
        )
        for codes, expected in (
            (pa.array([10000001, 7], type=pa.int32()), 7),
            (pa.array([10000001.0, 2.25], type=pa.float32()), 2.25),
            (
                pa.array([10000001, (1 << 64) - 1], type=pa.uint64()),
                (1 << 64) - 1,
            ),
        ):
            with self.subTest(codes=codes.type):
                data = pa.table(
                    {
                        "AELLTCD": codes,
                        "AETERM": pa.array(["TERM A", "TERM B"], type=pa.string()),
                    }
                )
                (report,) = evaluate_rule(
                    yaml_text, [data], references=references
                ).reports
                self.assertEqual(report.status, "succeeded")
                self.assertEqual(len(report.findings), 1)
                values = dict(report.findings[0].values)
                self.assertAlmostEqual(values["AELLTCD"], expected)
                self.assertEqual(values["AETERM"], "TERM B")


NUMERIC_CHECK = """  all:
    - name: AELLTCD
      operator: is_not_valid_meddra_code_reference
      filter_attribute: term_type
      filter_value: LLT
"""


class ValidDefineDictionaryVersionTest(unittest.TestCase):
    def test_standalone_compare(self):
        define = DefineMetadata.from_xml(DEFINE_LOINC)
        self.assertFalse(
            Operations.valid_define_external_dictionary_version(
                define, loinc_versioned()
            )
        )
        self.assertTrue(
            Operations.valid_define_external_dictionary_version(
                DefineMetadata.from_xml(DEFINE_LOINC.replace("2.74", "2.82")),
                loinc_versioned(),
            )
        )
        with self.assertRaises(TypeError):
            Operations.valid_define_external_dictionary_version(
                "define", loinc_versioned()
            )

    def test_yaml_and_programmatic_rule(self):
        yaml_text = """Core: {Id: EXTVERBOOL, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: bad loinc version
  Output Variables: [LBLOINC, $valid_version]
Operations:
  - id: $valid_version
    operator: valid_define_external_dictionary_version
    external_dictionary_type: loinc
Check:
  all:
    - name: $valid_version
      operator: equal_to
      value: false
"""
        table = loinc_table(["100-1"])
        references = loinc_references()
        (yaml_report,) = evaluate_rule(
            yaml_text, [table], references=references
        ).reports
        self.assertEqual((yaml_report.status, yaml_report.outcome), ("succeeded", "fail"))
        self.assertEqual(
            yaml_report.findings[0].values["$valid_version"], False
        )
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.equal_to("$valid_version", value=pa.scalar(False))]
            ),
            message="bad loinc version",
            sensitivity="record",
            rule_id="EXTVERBOOL",
            output_variables=["LBLOINC", "$valid_version"],
            operations=[
                ops.valid_define_external_dictionary_version(
                    "$valid_version", external_dictionary_type="loinc"
                )
            ],
        )
        self.assertEqual(
            rule.evaluate([table], references=references).to_dict(),
            evaluate_rule(yaml_text, [table], references=references).to_dict(),
        )

    def test_missing_define_or_version_is_incomplete(self):
        references = ReferenceData(external_dictionaries=[loinc_versioned()])
        yaml_text = """Core: {Id: EXTVERBOOL, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: bad loinc version
Operations:
  - id: $valid_version
    operator: valid_define_external_dictionary_version
    external_dictionary_type: loinc
Check:
  all:
    - name: $valid_version
      operator: equal_to
      value: false
"""
        (report,) = evaluate_rule(
            yaml_text, [loinc_table(["100-1"])], references=references
        ).reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_reference")


if __name__ == "__main__":
    unittest.main()

"""Public ``valid_external_dictionary_code`` /
``valid_external_dictionary_value`` acceptance tests: the
per-original-row typed Boolean result — null, empty, and unmatched
cells as ``False``, MedDRA ``dictionary_term_type`` filtering, case
folding, WHODrug ``MULTIPLE``, batch-order preservation, the
unsupported/invalid shapes, and the standalone scan."""

import unittest

import pyarrow as pa

from core_rs import (
    BooleanLogic,
    ExternalDictionary,
    Operations,

    Operator,
    ReferenceData,
    Rule,
    evaluate_rule,
)
from core_rs import operations as ops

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
)

UNII = "UNII\tDisplay Name\tRN\n0001H6R5H1\tCEROUS SALICYLATE\t526-17-0\n"


def meddra():
    return ExternalDictionary.from_files("meddra", MEDDRA_FILES)


def whodrug():
    return ExternalDictionary.from_files("whodrug", WHODRUG_FILES)


def loinc():
    return ExternalDictionary.from_files(
        "loinc", [("Loinc.csv", LOINC)], distribution_version="2.82"
    )


def unii():
    return ExternalDictionary.from_files(
        "unii", [("UNII_Records_10Apr2026.txt", UNII)]
    )


def table(values, name="AEDECOD", type_=None):
    return pa.table(
        {name: pa.array(values, type=type_ or pa.string())}
    ).replace_schema_metadata({b"domain": b"AE"})


def dictionary_yaml(operations, check, outputs=""):
    return f"""\
Core: {{Id: CORE-T12, Version: "1", Status: Draft}}
Description: dictionary operation check
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Check:
{check}
Operations:
{operations}
Outcome:
  Message: dictionary miss
{outputs}\
Rule Type: Record Data
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{Include: [AE]}}
Sensitivity: Record
"""


CODE_OPERATIONS = """  - id: $valid_code
    operator: valid_external_dictionary_code
    name: AEDECOD
    external_dictionary_type: meddra
    dictionary_term_type: PT
"""

TERM_OPERATIONS = """  - id: $valid_value
    operator: valid_external_dictionary_value
    name: AEDECOD
    external_dictionary_type: meddra
    dictionary_term_type: PT
"""

EQUAL_FALSE = """  all:
    - name: $valid_code
      operator: equal_to
      value: false
"""

CODE_OUTPUTS = "  Output Variables: [AEDECOD, $valid_code]\n"


class StandaloneScan(unittest.TestCase):
    def test_meddra_code_and_term_lookup(self):
        dictionary = meddra()
        flags = Operations.valid_external_dictionary_code(
            table(["20000001", "10000001", "99999999", "", None]),
            dictionary,
            name="AEDECOD",
            dictionary_term_type="PT",
        )
        self.assertEqual(flags, [True, False, False, False, False])
        flags = Operations.valid_external_dictionary_value(
            table(["PT ONLY TERM", "pt only term", "NOPE"]),
            dictionary,
            name="AEDECOD",
            dictionary_term_type="PT",
        )
        self.assertEqual(flags, [True, False, False])
        folded = Operations.valid_external_dictionary_value(
            table(["PT ONLY TERM", "pt only term", "NOPE"]),
            dictionary,
            name="AEDECOD",
            dictionary_term_type="PT",
            case_sensitive=False,
        )
        self.assertEqual(folded, [True, True, False])

    def test_meddra_numeric_code_input(self):
        dictionary = meddra()
        numeric = table(
            [20000001, 99999999, None], type_=pa.int64()
        )
        flags = Operations.valid_external_dictionary_code(
            numeric,
            dictionary,
            name="AEDECOD",
            dictionary_term_type="PT",
        )
        self.assertEqual(flags, [True, False, False])
        with self.assertRaises(ValueError):
            Operations.valid_external_dictionary_value(
                numeric, dictionary, name="AEDECOD", dictionary_term_type="PT"
            )

    def test_whodrug_multiple_and_loinc_unii(self):
        flags = Operations.valid_external_dictionary_code(
            table(["A01AA", "MULTIPLE", "123456"]),
            whodrug(),
            name="AEDECOD",
        )
        self.assertEqual(flags, [True, True, False])
        flags = Operations.valid_external_dictionary_value(
            table(["DRUG A", "MULTIPLE", "NOSUCH"]),
            whodrug(),
            name="AEDECOD",
        )
        self.assertEqual(flags, [True, True, False])
        flags = Operations.valid_external_dictionary_code(
            table(["100-1", "100-9", None]), loinc(), name="AEDECOD"
        )
        self.assertEqual(flags, [True, False, False])
        flags = Operations.valid_external_dictionary_code(
            table(["0001H6R5H1", "0001h6r5h1"]), unii(), name="AEDECOD"
        )
        self.assertEqual(flags, [True, False])
        folded = Operations.valid_external_dictionary_code(
            table(["0001H6R5H1", "0001h6r5h1"]),
            unii(),
            name="AEDECOD",
            case_sensitive=False,
        )
        self.assertEqual(folded, [True, True])

    def test_shape_errors(self):
        with self.assertRaises(ValueError):
            Operations.valid_external_dictionary_code(
                table(["x"]), meddra(), name="AEDECOD"
            )
        with self.assertRaises(ValueError):
            Operations.valid_external_dictionary_code(
                table(["x"]), unii(), name="AEDECOD", dictionary_term_type="PT"
            )
        with self.assertRaises(ValueError):
            Operations.valid_external_dictionary_value(
                table(["x"]), loinc(), name="AEDECOD"
            )
        with self.assertRaises(ValueError):
            Operations.valid_external_dictionary_code(
                table(["x"]), meddra(), name="ABSENT", dictionary_term_type="PT"
            )
        with self.assertRaises(TypeError):
            Operations.valid_external_dictionary_code(
                table(["x"]), "not-a-dictionary", name="AEDECOD"
            )
        with self.assertRaises(TypeError):
            Operations.valid_external_dictionary_code(
                table(["x"]), meddra(), name=3
            )

    def test_missing_hierarchy_file_is_an_error_even_with_zero_rows(self):
        partial = ExternalDictionary.from_files(
            "meddra",
            [
                ("meddra_release.asc", "29.0$ENG$Test\n"),
                ("llt.asc", "10000001$LLT TERM$20000001$$$$$$$N$$\n"),
            ],
        )
        with self.assertRaises(ValueError):
            Operations.valid_external_dictionary_code(
                table([]), partial, name="AEDECOD", dictionary_term_type="PT"
            )


class RuleConsumption(unittest.TestCase):
    def test_equality_consumption_and_output_rows(self):
        references = ReferenceData(external_dictionaries=[meddra()])
        yaml = dictionary_yaml(
            CODE_OPERATIONS, EQUAL_FALSE, outputs=CODE_OUTPUTS
        )
        (report,) = evaluate_rule(
            yaml,
            [table(["20000001", "99999999", None, ""])],
            references=references,
        ).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual([f.row_number for f in report.findings], [2, 3, 4])
        values = [f.values["$valid_code"] for f in report.findings]
        self.assertEqual(values, [False, False, False])

    def test_row_positions_follow_the_original_row_order(self):
        references = ReferenceData(external_dictionaries=[meddra()])
        yaml = dictionary_yaml(CODE_OPERATIONS, EQUAL_FALSE)
        (report,) = evaluate_rule(
            yaml,
            [table(["20000001", "99999999", None, "10000001"])],
            references=references,
        ).reports
        self.assertEqual([f.row_number for f in report.findings], [2, 3, 4])

    def test_negated_consumption_fails_matching_rows(self):
        references = ReferenceData(external_dictionaries=[meddra()])
        yaml = dictionary_yaml(
            CODE_OPERATIONS,
            """  all:
    - name: $valid_code
      operator: not_equal_to
      value: false
""",
        )
        (report,) = evaluate_rule(
            yaml,
            [table(["20000001", "99999999"])],
            references=references,
        ).reports
        self.assertEqual([f.row_number for f in report.findings], [1])

    def test_boolean_text_literal_coerces(self):
        references = ReferenceData(external_dictionaries=[meddra()])
        yaml = dictionary_yaml(
            TERM_OPERATIONS,
            """  all:
    - name: $valid_value
      operator: equal_to
      value: "True"
      value_is_literal: true
""",
        )
        (report,) = evaluate_rule(
            yaml,
            [table(["PT ONLY TERM", "NOPE"])],
            references=references,
        ).reports
        self.assertEqual(report.status, "succeeded")
        self.assertEqual([f.row_number for f in report.findings], [1])

    def test_missing_column_skips(self):
        references = ReferenceData(external_dictionaries=[meddra()])
        yaml = dictionary_yaml(CODE_OPERATIONS, EQUAL_FALSE)
        missing = table(["x"], name="OTHER")
        (report,) = evaluate_rule(
            yaml, [missing], references=references
        ).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "skip"))

    def test_missing_reference_is_incomplete(self):
        yaml = dictionary_yaml(CODE_OPERATIONS, EQUAL_FALSE)
        (report,) = evaluate_rule(yaml, [table(["20000001"])]).reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_reference")

    def test_shape_diagnostics(self):
        rows = [table(["x"])]
        # MedDRA without dictionary_term_type is invalid.
        yaml = dictionary_yaml(
            """  - id: $valid_code
    operator: valid_external_dictionary_code
    name: AEDECOD
    external_dictionary_type: meddra
""",
            EQUAL_FALSE,
        )
        result = evaluate_rule(
            yaml,
            rows,
            references=ReferenceData(external_dictionaries=[meddra()]),
        )
        self.assertEqual(result.diagnostic.code, "invalid_definition")
        # dictionary_term_type on UNII is unsupported.
        yaml = dictionary_yaml(
            """  - id: $valid_code
    operator: valid_external_dictionary_code
    name: AEDECOD
    external_dictionary_type: unii
    dictionary_term_type: PT
""",
            EQUAL_FALSE,
        )
        result = evaluate_rule(
            yaml,
            rows,
            references=ReferenceData(external_dictionaries=[unii()]),
        )
        self.assertEqual(result.diagnostic.code, "unsupported_definition")
        # The LOINC term lookup is unsupported.
        yaml = dictionary_yaml(
            """  - id: $valid_value
    operator: valid_external_dictionary_value
    name: AEDECOD
    external_dictionary_type: loinc
""",
            """  all:
    - name: $valid_value
      operator: equal_to
      value: false
""",
        )
        result = evaluate_rule(
            yaml,
            rows,
            references=ReferenceData(external_dictionaries=[loinc()]),
        )
        self.assertEqual(result.diagnostic.code, "unsupported_definition")

    def test_yaml_and_builder_declaration_agree(self):
        references = ReferenceData(external_dictionaries=[meddra()])
        yaml = dictionary_yaml(
            CODE_OPERATIONS, EQUAL_FALSE, outputs=CODE_OUTPUTS
        )
        rows = [table(["20000001", "99999999"])]
        (yaml_report,) = evaluate_rule(
            yaml, rows, references=references
        ).reports
        declared = ops.valid_external_dictionary_code(
            "$valid_code",
            name="AEDECOD",
            external_dictionary_type="meddra",
            dictionary_term_type="PT",
        )
        built = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.equal_to(declared, value=pa.scalar(False))]
            ),
            message="dictionary miss",
            sensitivity="record",
            output_variables=["AEDECOD", declared],
            operations=[declared],
        )
        (built_report,) = built.evaluate(rows, references=references).reports
        self.assertEqual(built_report.outcome, yaml_report.outcome)
        self.assertEqual(
            [f.row_number for f in built_report.findings],
            [f.row_number for f in yaml_report.findings],
        )


if __name__ == "__main__":
    unittest.main()

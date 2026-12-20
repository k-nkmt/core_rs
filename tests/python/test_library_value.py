"""`Value Check against Library Metadata` through the public Python
API: the CT-linked cell check — per-cell `variable_name`/
`variable_value`/`row_number` projection, the Library variable's
single linked codelist code, and the conditioned CT codelist's
submission value — the reduced CORE-900001 shape."""

import unittest

import pyarrow as pa

from core_rs import (
    BooleanLogic,
    CtMetadata,
    LibraryMetadata,
    Operator,
    ReferenceData,
    Rule,
    evaluate_rule,
)
from core_rs import operations as ops


IG_JSON = """{
    "version": "3.4",
    "_links": {
        "self": {"href": "/mdr/sdtmig/3-4"},
        "model": {"href": "/mdr/sdtm/2-0"}
    },
    "classes": [
        {
            "name": "Events",
            "ordinal": "1",
            "datasets": [
                {
                    "name": "AE",
                    "ordinal": "1",
                    "datasetVariables": [
                        {"name": "AETERM", "ordinal": "1", "simpleDatatype": "Char"},
                        {
                            "name": "AEYN",
                            "ordinal": "2",
                            "simpleDatatype": "Char",
                            "_links": {"codelist": [{"href": "/mdr/ct/sdtmct-2024-09-27/C66742"}]}
                        },
                        {
                            "name": "AEOPT",
                            "ordinal": "3",
                            "simpleDatatype": "Char",
                            "_links": {"codelist": [{"href": "/mdr/ct/sdtmct-2024-09-27/C66739"}]}
                        }
                    ]
                }
            ]
        }
    ]
}"""

SDTM_2024 = """{
    "version": "2024-09-27",
    "codelists": [
        {
            "conceptId": "C66742",
            "submissionValue": "NY",
            "extensible": "false",
            "terms": [
                {"conceptId": "C1", "submissionValue": "Y"},
                {"conceptId": "C2", "submissionValue": "N"}
            ]
        },
        {
            "conceptId": "C66739",
            "submissionValue": "OPTS",
            "extensible": "false",
            "terms": [
                {"conceptId": "C3", "submissionValue": "OPT1"},
                {"conceptId": "C4", "submissionValue": "OPT2"}
            ]
        }
    ]
}"""

RULE_YAML = """\
Core: {Id: LIBTEST, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Value Check against Library Metadata
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: value not in CT codelist
  Output Variables: [variable_name, variable_value, library_variable_ccode, library_variable_codelist_value]
Operations:
  - id: $non_extensible_codelist_codes
    operator: get_codelist_attributes
    name: $non_extensible_codelist_codes
    ct_attribute: Codelist Code
    ct_conditions:
      - Extensible: 'No'
      - Standard Type: sdtm
Check:
  all:
    - name: library_variable_ccode_values
      operator: non_empty
    - name: library_variable_ccode
      operator: is_contained_by
      value: $non_extensible_codelist_codes
    - name: variable_value
      operator: non_empty
    - name: variable_value
      operator: is_not_substring_of
      value: library_variable_ccode_values
"""


def ae_table():
    """A chunked `AE` table — an empty middle chunk keeps the
    original row coordinates meaningful."""
    fields = [
        pa.field("AETERM", pa.string()),
        pa.field("AEYN", pa.string()),
        pa.field("AEOPT", pa.string()),
    ]
    schema = pa.schema(
        fields, metadata={b"name": b"AE", b"domain": b"AE"}
    )
    columns = {
        "AETERM": [["RASH"], [], ["FEVER"]],
        "AEYN": [["Y"], [], ["U"]],
        "AEOPT": [["OPT1"], [], ["Y"]],
    }
    arrays = [
        pa.chunked_array(
            [pa.array(chunk, type=pa.string()) for chunk in chunks]
        )
        for chunks in columns.values()
    ]
    return pa.Table.from_arrays(arrays, schema=schema)


class LibraryValueRuleTest(unittest.TestCase):
    def setUp(self):
        self.references = ReferenceData(
            library=LibraryMetadata.from_json("sdtmig", "3.4", IG_JSON),
            ct_packages=[
                CtMetadata.from_json("sdtmct-2024-09-27", SDTM_2024)
            ],
        )

    def test_programmatic_rule_matches_yaml(self):
        operation = ops.get_codelist_attributes(
            "$non_extensible_codelist_codes",
            ct_attribute="Codelist Code",
            ct_conditions=[{"Extensible": "No", "Standard Type": "sdtm"}],
        )
        rule = Rule.value_against_library_metadata(
            check=BooleanLogic.all(
                [
                    Operator.non_empty("library_variable_ccode_values"),
                    Operator.is_contained_by(
                        "library_variable_ccode", set_id=operation
                    ),
                    Operator.non_empty("variable_value"),
                    Operator.is_not_substring_of(
                        "variable_value", column="library_variable_ccode_values"
                    ),
                ]
            ),
            message="value not in CT codelist",
            rule_id="LIBTEST",
            output_variables=[
                "variable_name",
                "variable_value",
                "library_variable_ccode",
                "library_variable_codelist_value",
            ],
            operations=[operation],
        )
        table = ae_table()
        self.assertEqual(
            rule.evaluate([table], references=self.references).to_dict(),
            evaluate_rule(RULE_YAML, [table], references=self.references).to_dict(),
        )

    def test_linked_cells_fail_against_their_own_codelist(self):
        result = evaluate_rule(
            RULE_YAML, [ae_table()], references=self.references
        )
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        findings = report.findings
        # `AEYN` "U" is not an `NY` term; `AEOPT` "Y" is a term of
        # `NY` only — `AETERM` carries no linked codelist at all.
        self.assertEqual(len(findings), 2)
        names = [finding.variable_name for finding in findings]
        self.assertEqual(names, ["AEYN", "AEOPT"])
        first = findings[0]
        self.assertEqual(
            first.values,
            {
                "variable_name": "AEYN",
                "variable_value": "U",
                "library_variable_ccode": "C66742",
                "library_variable_codelist_value": "NY",
            },
        )
        second = findings[1]
        self.assertEqual(second.row_number, 2)
        self.assertEqual(
            second.values["library_variable_ccode"], "C66739"
        )
        self.assertEqual(
            second.values["library_variable_codelist_value"], "OPTS"
        )

    def test_missing_ct_is_incomplete(self):
        references = ReferenceData(
            library=LibraryMetadata.from_json("sdtmig", "3.4", IG_JSON)
        )
        (report,) = evaluate_rule(
            RULE_YAML, [ae_table()], references=references
        ).reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_reference")


if __name__ == "__main__":
    unittest.main()

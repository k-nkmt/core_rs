"""`Value Check with Dataset Metadata` and `Value Check with
Variable Metadata` through the public Python API: generalized
schema-field selectors, per-cell value checks, metadata outputs, and
multi-field `Sensitivity: Dataset` aggregation."""

import unittest

import pyarrow as pa

from core_rs import BooleanLogic, Operator, Rule, evaluate_rule


DATASET_RECORD_YAML = """\
Core: {Id: SUBVAL, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Value Check with Dataset Metadata
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: a date is malformed
  Output Variables: [variable_name, variable_value]
Check:
  all:
    - any:
      - {name: variable_name, operator: ends_with, value: STDTC, value_is_literal: true}
      - {name: variable_name, operator: ends_with, value: ENDTC, value_is_literal: true}
    - {name: variable_value, operator: non_empty}
    - {name: variable_value, operator: invalid_date}
"""

DATASET_DATASET_YAML = """\
Core: {Id: SUBVAL, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Value Check with Dataset Metadata
Sensitivity: Dataset
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: a value is not prefixed by the dataset name
  Output Variables: [variable_name, variable_value, dataset_name]
Check:
  all:
    - {name: variable_name, operator: equal_to, value: AEOUT, value_is_literal: true}
    - {name: dataset_name, operator: prefix_not_equal_to, prefix: 2, value: variable_value}
"""

VARIABLE_YAML = """\
Core: {Id: SUBVAL, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Value Check with Variable Metadata
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: a character value is a lone dot
  Output Variables: [variable_name, variable_value, variable_value_length]
Check:
  all:
    - {name: variable_data_type, operator: equal_to, value: Char, value_is_literal: true}
    - {name: variable_value, operator: equal_to, value: ".", value_is_literal: true}
"""


def ae_table(columns, name=True):
    fields = []
    arrays = []
    for field_name, dtype, chunks in columns:
        fields.append(pa.field(field_name, dtype))
        arrays.append(
            pa.chunked_array(
                [pa.array(chunk, type=dtype) for chunk in chunks]
            )
        )
    metadata = {b"domain": b"AE"}
    if name:
        metadata[b"name"] = b"AE"
    return pa.Table.from_arrays(arrays, schema=pa.schema(fields, metadata=metadata))


class SubmittedValueRuleTest(unittest.TestCase):
    def test_dataset_metadata_record_date_cells(self):
        """The `any` selector scans the `*STDTC`/`*ENDTC` fields;
        the numeric and unselected fields are never checked."""
        table = ae_table(
            [
                (
                    "AESTDTC",
                    pa.string(),
                    [["2024-01-05", "oops"], [], ["2024-05-05"]],
                ),
                (
                    "AEENDTC",
                    pa.string(),
                    [["2024-02-30", "2024-03-01"], [], ["2024-06-06"]],
                ),
                ("MIDSDTC", pa.string(), [["not scanned", "x"], [], [None]]),
                ("AESEQN", pa.int64(), [[1, 2], [], [3]]),
            ]
        )
        result = evaluate_rule(DATASET_RECORD_YAML, [table])
        (report,) = result.reports
        self.assertEqual(
            (report.status, report.outcome), ("succeeded", "fail")
        )
        cells = [
            (f.variable_name, f.row_number, f.values["variable_value"])
            for f in report.findings
        ]
        self.assertEqual(
            cells,
            [
                ("AEENDTC", 1, "2024-02-30"),
                ("AESTDTC", 2, "oops"),
            ],
        )

    def test_variable_metadata_record_dot_value(self):
        """Only `Char` fields satisfy the `variable_data_type`
        selector — the numeric field is never scanned — and
        `variable_value_length` reports the cell's character count."""
        table = ae_table(
            [
                (
                    "AETOXGR",
                    pa.string(),
                    [[".", "3"]],
                ),
                ("AESEVN", pa.int64(), [[5, 5]]),
            ]
        )
        result = evaluate_rule(VARIABLE_YAML, [table])
        (report,) = result.reports
        self.assertEqual(
            (report.status, report.outcome), ("succeeded", "fail")
        )
        (finding,) = report.findings
        self.assertEqual(finding.variable_name, "AETOXGR")
        self.assertEqual(finding.row_number, 1)
        self.assertEqual(finding.values["variable_value"], ".")
        self.assertEqual(finding.values["variable_value_length"], 1)

    def test_programmatic_dataset_and_variable_rules_match_yaml(self):
        table = ae_table(
            [
                (
                    "AESTDTC",
                    pa.string(),
                    [["2024-01-05", "oops"], [], ["2024-05-05"]],
                ),
                (
                    "AEENDTC",
                    pa.string(),
                    [["2024-02-30", "2024-03-01"], [], ["2024-06-06"]],
                ),
                ("MIDSDTC", pa.string(), [["not scanned", "x"], [], [None]]),
                ("AESEQN", pa.int64(), [[1, 2], [], [3]]),
            ]
        )
        dataset_rule = Rule.value_with_dataset_metadata(
            check=BooleanLogic.all(
                [
                    BooleanLogic.any(
                        [
                            Operator.ends_with("variable_name", "STDTC"),
                            Operator.ends_with("variable_name", "ENDTC"),
                        ]
                    ),
                    Operator.non_empty("variable_value"),
                    Operator.invalid_date("variable_value"),
                ]
            ),
            message="a date is malformed",
            sensitivity="record",
            rule_id="SUBVAL",
            output_variables=["variable_name", "variable_value"],
        )
        self.assertEqual(
            dataset_rule.evaluate([table]).to_dict(),
            evaluate_rule(DATASET_RECORD_YAML, [table]).to_dict(),
        )

        variable_table = ae_table(
            [
                ("AETOXGR", pa.string(), [[".", "3"]]),
                ("AESEVN", pa.int64(), [[5, 5]]),
            ]
        )
        variable_rule = Rule.value_with_variable_metadata(
            check=BooleanLogic.all(
                [
                    Operator.equal_to("variable_data_type", value=pa.scalar("Char")),
                    Operator.equal_to("variable_value", value=pa.scalar(".")),
                ]
            ),
            message="a character value is a lone dot",
            sensitivity="record",
            rule_id="SUBVAL",
            output_variables=[
                "variable_name",
                "variable_value",
                "variable_value_length",
            ],
        )
        self.assertEqual(
            variable_rule.evaluate([variable_table]).to_dict(),
            evaluate_rule(VARIABLE_YAML, [variable_table]).to_dict(),
        )

    def test_dataset_metadata_dataset_sensitivity(self):
        """The `dataset_name` 2-char prefix leaf against
        `variable_value` — a cell fails unless its whole text equals
        the dataset name's first two characters (ASCII-insensitive)."""
        table = ae_table(
            [
                ("AEOUT", pa.string(), [["AE", "ZZ", "ae"]]),
                ("AESEQN", pa.int64(), [[1, 2, 3]]),
            ]
        )
        result = evaluate_rule(DATASET_DATASET_YAML, [table])
        (report,) = result.reports
        self.assertEqual(
            (report.status, report.outcome), ("succeeded", "fail")
        )
        (finding,) = report.findings
        self.assertEqual(finding.failing_row_numbers, (2,))
        self.assertEqual(finding.values["variable_name"]["value"], "AEOUT")
        self.assertEqual(
            finding.values["variable_value"]["value"],
            "AE, ZZ, ae",
        )
        self.assertEqual(finding.values["dataset_name"]["value"], "AE")

    def test_dataset_metadata_dataset_sensitivity_multiple_fields(self):
        """`Sensitivity: Dataset` aggregates independent selected
        fields: failing rows merge in original row order while
        whole-column output contributions stay in schema-field
        order."""
        yaml = """\
Core: {Id: SUBVAL, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Value Check with Dataset Metadata
Sensitivity: Dataset
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: a value is not an allowed term
  Output Variables: [variable_name, variable_value]
Check:
  all:
    - {name: variable_name, operator: matches_regex, value: "^C(1|2)$"}
    - name: variable_value
      operator: is_not_contained_by
      value: [OK]
"""
        table = ae_table(
            [
                ("SEQ", pa.int64(), [[1, 2, 3, 4, 5, 6]]),
                (
                    "C1",
                    pa.string(),
                    [["OK", "OK", "OK", "OK", "BAD1", "OK"]],
                ),
                (
                    "C2",
                    pa.string(),
                    [["OK", "BAD2", "OK", "OK", "BAD3", "OK"]],
                ),
            ]
        )
        result = evaluate_rule(yaml, [table])
        (report,) = result.reports
        self.assertEqual(
            (report.status, report.outcome), ("succeeded", "fail")
        )
        (finding,) = report.findings
        self.assertEqual(finding.failing_row_numbers, (2, 5))
        self.assertEqual(
            finding.values["variable_name"]["value"], "C1, C2"
        )
        self.assertEqual(
            finding.values["variable_name"]["contributions"],
            (
                {"value": "C1", "row_numbers": (1, 2, 3, 4, 5, 6)},
                {"value": "C2", "row_numbers": (1, 2, 3, 4, 5, 6)},
            ),
        )
        self.assertEqual(
            finding.values["variable_value"]["value"],
            "OK, BAD1, BAD2, BAD3",
        )
        self.assertEqual(
            finding.values["variable_value"]["contributions"],
            (
                {"value": "OK", "row_numbers": (1, 2, 3, 4, 6)},
                {"value": "BAD1", "row_numbers": (5,)},
                {"value": "BAD2", "row_numbers": (2,)},
                {"value": "BAD3", "row_numbers": (5,)},
            ),
        )


if __name__ == "__main__":
    unittest.main()

"""Public ``map`` acceptance tests: the per-original-row typed text
result — exact key-cell matching, the keyless constant assignment,
typed nulls for unmatched tuples and null key cells, indeterminacy
for physically absent key columns, and the standalone scan."""

import unittest

import pyarrow as pa

from core_rs import (
    BooleanLogic,
    Operations,
    Operator,
    Rule,
    evaluate_rule,
)
from core_rs import operations as ops

from case_runner import submission

RULE_YAML = """\
Core: {Id: CORE-T05, Version: "1", Status: Draft}
Description: map check
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Check:
  any:
    - name: $mapped
      operator: equal_to
      value: one
      value_is_literal: true
    - name: $mapped
      operator: equal_to
      value: two
      value_is_literal: true
Operations:
  - id: $mapped
    operator: map
    map:
      - USUBJID: s1
        output: one
      - USUBJID: s2
        output: two
Outcome:
  Message: mapped
  Output Variables:
    - $mapped
Rule Type: Record Data
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Sensitivity: Record
"""

DS = {"dataset_id": "ds-id", "domain": "DS", "dataset_class": "EVENTS"}


def ds_table():
    return pa.table(
        {
            "USUBJID": pa.array(["s2", "s1", "s9", None], type=pa.string()),
        }
    )


def tables(table):
    return submission({"ds-id": table}, DS)


class YamlMap(unittest.TestCase):
    def test_exact_matching_in_row_order(self):
        (ds,) = evaluate_rule(RULE_YAML, tables(ds_table())).reports
        self.assertEqual((ds.status, ds.outcome), ("succeeded", "fail"))
        # Rows 0 (s2 -> "two") and 1 (s1 -> "one") fire the
        # comparisons; the unmatched s9 row and the null-key row
        # compare null and never fire.
        rows = [finding.row_number for finding in ds.findings]
        self.assertEqual(rows, [1, 2])
        values = [finding.values["$mapped"] for finding in ds.findings]
        self.assertEqual(values, ["two", "one"])

    def test_missing_key_column_skips_every_row(self):
        yaml = RULE_YAML.replace("USUBJID: s1", "ABSENT: s1").replace(
            "USUBJID: s2", "ABSENT: s2"
        )
        (ds,) = evaluate_rule(yaml, tables(ds_table())).reports
        self.assertEqual(ds.status, "succeeded")
        self.assertEqual(ds.findings, ())

    def test_yaml_and_builder_declaration_agree(self):
        yaml = """Check:
  any:
    - name: $mapped
      operator: equal_to
      value: one
      value_is_literal: true
    - name: $mapped
      operator: equal_to
      value: two
      value_is_literal: true
Operations:
  - id: $mapped
    operator: map
    map:
      - USUBJID: s1
        output: one
      - USUBJID: s2
        output: two
Outcome:
  Message: mapped
  Output Variables: [$mapped]
"""
        yaml_result = evaluate_rule(yaml, [ds_table()], format="custom")
        mapped = ops.map(
            "$mapped",
            map=[
                {"USUBJID": "s1", "output": "one"},
                {"USUBJID": "s2", "output": "two"},
            ],
        )
        code_result = Rule.record_data(
            check=BooleanLogic.any(
                [
                    Operator.equal_to(mapped, value=pa.scalar("one")),
                    Operator.equal_to(mapped, value=pa.scalar("two")),
                ]
            ),
            message="mapped",
            sensitivity="record",
            output_variables=[mapped],
            operations=[mapped],
        ).evaluate([ds_table()])
        self.assertEqual(yaml_result.to_dict(), code_result.to_dict())


class StandaloneMap(unittest.TestCase):
    def test_scan_orders_by_row_and_nulls_unmatched(self):
        result = Operations.map(
            ds_table(),
            map=[
                {"USUBJID": "s1", "output": "one"},
                {"USUBJID": "s2", "output": "two"},
            ],
        )
        self.assertEqual(result, ["two", "one", None, None])

    def test_multiple_exact_physical_keys(self):
        table = pa.table(
            {
                "parent_entity": pa.array(
                    ["Timing", "Timing", "timing"], type=pa.string()
                ),
                "parent_rel.Code": pa.array(
                    ["type", "relativeToFrom", "type"], type=pa.string()
                ),
            }
        )
        result = Operations.map(
            table,
            map=[
                {
                    "parent_entity": "Timing",
                    "parent_rel.Code": "type",
                    "output": "C201264",
                },
                {
                    "parent_entity": "Timing",
                    "parent_rel.Code": "relativeToFrom",
                    "output": "C201265",
                },
            ],
        )
        self.assertEqual(result, ["C201264", "C201265", None])

    def test_constant_assignment_covers_every_row(self):
        result = Operations.map(ds_table(), map=[{"output": "fixed"}])
        self.assertEqual(result, ["fixed"] * 4)

    def test_missing_column_raises(self):
        with self.assertRaises(ValueError):
            Operations.map(ds_table(), map=[{"ABSENT": "x", "output": "y"}])

    def test_missing_output_key_raises(self):
        with self.assertRaises(ValueError):
            Operations.map(ds_table(), map=[{"USUBJID": "s1"}])


if __name__ == "__main__":
    unittest.main()

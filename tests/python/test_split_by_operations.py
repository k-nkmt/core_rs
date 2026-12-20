"""Public ``split_by`` acceptance tests: literal per-row splitting,
same-row membership, outer-null/list output distinction, and the
standalone scan."""

import unittest

import pyarrow as pa

from core_rs import BooleanLogic, Operations, Operator, Rule, evaluate_rule
from core_rs import operations as ops

from case_runner import submission

RULE_YAML = """\
Core: {Id: CORE-T06, Version: "1", Status: Draft}
Description: split_by check
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Check:
  all:
    - name: CELL
      operator: is_not_contained_by
      value: $parts
Operations:
  - id: $parts
    operator: split_by
    name: PPSPEC
    delimiter: ";"
Outcome:
  Message: not contained
  Output Variables:
    - $parts
Rule Type: Record Data
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Sensitivity: Record
"""

DS = {"dataset_id": "ds-id", "domain": "DS", "dataset_class": "EVENTS"}


def split_table():
    return pa.table(
        {
            "PPSPEC": pa.array(
                ["A;B", "A;;A", None, "A;B"], type=pa.string()
            ),
            "CELL": pa.array(["C", "", "A", "A"], type=pa.string()),
        }
    )


def tables(table):
    return submission({"ds-id": table}, DS)


class YamlSplitBy(unittest.TestCase):
    def test_same_row_exact_membership_and_list_output(self):
        (ds,) = evaluate_rule(RULE_YAML, tables(split_table())).reports
        self.assertEqual((ds.status, ds.outcome), ("succeeded", "fail"))
        # Row 0: "C" is not in ["A", "B"]. Row 1: "" is not a member
        # under negative membership even though the list has an empty
        # element. Row 2 skips on the outer null. Row 3 passes on exact
        # case-sensitive membership.
        rows = [finding.row_number for finding in ds.findings]
        self.assertEqual(rows, [1, 2])
        self.assertEqual(ds.findings[0].values["$parts"], ["A", "B"])

    def test_yaml_and_builder_declaration_agree(self):
        yaml = """Check:
  all:
    - name: CELL
      operator: is_not_contained_by
      value: $parts
Operations:
  - id: $parts
    operator: split_by
    name: PPSPEC
    delimiter: ";"
Outcome:
  Message: not contained
  Output Variables: [$parts]
"""
        yaml_result = evaluate_rule(yaml, [split_table()], format="custom")
        parts = ops.split_by("$parts", name="PPSPEC", delimiter=";")
        code_result = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.is_not_contained_by("CELL", set_id=parts)]
            ),
            message="not contained",
            sensitivity="record",
            output_variables=[parts],
            operations=[parts],
        ).evaluate([split_table()])
        self.assertEqual(yaml_result.to_dict(), code_result.to_dict())


class StandaloneSplitBy(unittest.TestCase):
    def test_empty_elements_duplicates_order_and_nulls(self):
        result = Operations.split_by(
            pa.table({"PPSPEC": pa.array(["A;;A", "", None], type=pa.string())}),
            name="PPSPEC",
            delimiter=";",
        )
        self.assertEqual(result, [["A", "", "A"], [""], None])

    def test_unicode_multicharacter_delimiter_is_literal(self):
        result = Operations.split_by(
            pa.table({"PPSPEC": pa.array(["α🦀μβ🦀μ🦀μγ"], type=pa.string())}),
            name="PPSPEC",
            delimiter="🦀μ",
        )
        self.assertEqual(result, [["α", "β", "", "γ"]])

    def test_empty_delimiter_missing_column_and_wrong_type_raise(self):
        table = pa.table({"PPSPEC": pa.array(["A"], type=pa.string())})
        with self.assertRaises(ValueError):
            Operations.split_by(table, name="PPSPEC", delimiter="")
        with self.assertRaises(ValueError):
            Operations.split_by(table, name="ABSENT", delimiter=";")
        numeric = pa.table({"N": pa.array([1], type=pa.int64())})
        with self.assertRaises(ValueError):
            Operations.split_by(numeric, name="N", delimiter=";")


if __name__ == "__main__":
    unittest.main()

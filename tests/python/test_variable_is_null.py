import unittest

import pyarrow as pa

from core_rs import BooleanLogic, Operations, Operator, Rule, evaluate_rule
from core_rs import operations as ops


class VariableIsNullTest(unittest.TestCase):
    def test_standalone_missing_cell_contract(self):
        table = pa.table(
            {
                "TEXT": pa.array([None, " \t\n\r"], type=pa.string()),
                "VALUE": pa.array([0, 1], type=pa.int64()),
                "FLAG": pa.array([False, None], type=pa.bool_()),
                "FLOAT": pa.array([float("nan"), None], type=pa.float64()),
            }
        )
        self.assertTrue(Operations.variable_is_null(table, name="TEXT"))
        self.assertTrue(Operations.variable_is_null(table, name="FLOAT"))
        self.assertTrue(Operations.variable_is_null(table, name="ABSENT"))
        self.assertFalse(Operations.variable_is_null(table, name="VALUE"))
        self.assertFalse(Operations.variable_is_null(table, name="FLAG"))
        empty = pa.table({"TEXT": pa.array([], type=pa.string())})
        self.assertTrue(Operations.variable_is_null(empty, name="TEXT"))

    def test_standalone_logical_nulls_and_additional_arrow_types(self):
        nulls = pa.table({"A": pa.array([None, None])})
        self.assertTrue(Operations.variable_is_null(nulls, name="A"))

        dictionary_type = pa.dictionary(pa.int8(), pa.string())
        dictionary_nulls = pa.table(
            {"A": pa.array([None, None], type=dictionary_type)}
        )
        self.assertTrue(Operations.variable_is_null(dictionary_nulls, name="A"))
        dictionary_values = pa.table(
            {"A": pa.array([None, "x"], type=dictionary_type)}
        )
        self.assertFalse(Operations.variable_is_null(dictionary_values, name="A"))

        float16 = pa.table(
            {"A": pa.array([float("nan"), None], type=pa.float16())}
        )
        self.assertTrue(Operations.variable_is_null(float16, name="A"))
        float16_zero = pa.table({"A": pa.array([0.0], type=pa.float16())})
        self.assertFalse(Operations.variable_is_null(float16_zero, name="A"))

        view = pa.table({"A": pa.array([" \t\n\r"], type=pa.string_view())})
        self.assertTrue(Operations.variable_is_null(view, name="A"))
        view_zero = pa.table({"A": pa.array(["0"], type=pa.string_view())})
        self.assertFalse(Operations.variable_is_null(view_zero, name="A"))

    def test_prefixed_standalone_name_uses_domain(self):
        table = pa.table(
            {"DMA": pa.array([None], type=pa.string())},
            schema=pa.schema([pa.field("DMA", pa.string())], metadata={b"domain": b"DM"}),
        )
        self.assertTrue(Operations.variable_is_null(table, name="--A"))

    def test_declarative_rule_boolean_result(self):
        nulls = pa.table({"A": pa.array([None, ""], type=pa.string())})
        operation = ops.variable_is_null("$null", name="A")
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.equal_to(operation, value=pa.scalar(True, type=pa.bool_()))]
            ),
            message="null only",
            sensitivity="dataset",
            operations=[operation],
            output_variables=[operation],
        )
        (report,) = rule.evaluate([nulls]).reports
        self.assertEqual(report.outcome, "fail")
        self.assertEqual(report.findings[0].values["$null"]["value"], True)

        values = pa.table({"A": pa.array([None, "0"], type=pa.string())})
        (report,) = rule.evaluate([values]).reports
        self.assertEqual(report.outcome, "pass")

    def yaml(self, extra=""):
        return """Check:
  all:
    - name: $null
      operator: equal_to
      value: true
Operations:
  - id: $null
    operator: variable_is_null
    name: A
%sOutcome: {Message: null-only}
""" % extra

    def test_yaml_source_shape_boundaries(self):
        table = pa.table({"A": pa.array([None], type=pa.string())})
        accepted = evaluate_rule(self.yaml(), [table], format="custom")
        self.assertEqual(accepted.status, "accepted")
        accepted = evaluate_rule(
            self.yaml("    source: submission\n    use_rule_type_table: false\n"),
            [table],
            format="custom",
        )
        self.assertEqual(accepted.status, "accepted")

        unsupported = evaluate_rule(
            self.yaml("    source: evaluation\n"), [table], format="custom"
        )
        self.assertEqual(unsupported.status, "unsupported")
        unsupported = evaluate_rule(
            self.yaml("    level: row\n"), [table], format="custom"
        )
        self.assertEqual(unsupported.status, "unsupported")
        conflict = evaluate_rule(
            self.yaml("    source: submission\n    use_rule_type_table: true\n"),
            [table],
            format="custom",
        )
        self.assertEqual(conflict.status, "error")
        self.assertEqual(conflict.diagnostic.code, "invalid_definition")
        filtered = evaluate_rule(
            self.yaml("    filter: {A: x}\n"), [table], format="custom"
        )
        self.assertEqual(filtered.status, "error")
        self.assertEqual(filtered.diagnostic.path, "Operations[0].filter")


if __name__ == "__main__":
    unittest.main()

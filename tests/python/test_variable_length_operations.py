"""Public smoke tests for the variable-length aggregations —
``Operations.global_max_variable_length`` /
``global_min_variable_length`` over ``variable_length`` and
``max_variable_value_length`` over ``variable_max_value_length``,
grouped by ``variable_name`` on the length-summary table shape."""

import unittest

import pyarrow as pa

from core_rs import Operations


def summary_table():
    return pa.table(
        {
            "variable_name": pa.array(
                ["AEDECOD", "AESEQ", "AETERM", None, "AEDECOD", "AETERM", ""],
                type=pa.string(),
            ),
            "variable_length": pa.array(
                [3, None, 1, 7, 9, None, 99], type=pa.int64()
            ),
            "variable_max_value_length": pa.array(
                [0, None, 0, 9, 2, None, 8], type=pa.int64()
            ),
        }
    )


class VariableLengthOperations(unittest.TestCase):
    def test_declared_extremes(self):
        table = summary_table()
        self.assertEqual(
            Operations.global_max_variable_length(table),
            {"AEDECOD": 9, "AESEQ": None, "AETERM": 1},
        )
        self.assertEqual(
            Operations.global_min_variable_length(table),
            {"AEDECOD": 3, "AESEQ": None, "AETERM": 1},
        )

    def test_measured_max_preserves_zero(self):
        self.assertEqual(
            Operations.max_variable_value_length(summary_table()),
            {"AEDECOD": 2, "AESEQ": None, "AETERM": 0},
        )

    def test_typed_empty_and_errors(self):
        empty = pa.table(
            {
                "variable_name": pa.array([], type=pa.string()),
                "variable_length": pa.array([], type=pa.int64()),
                "variable_max_value_length": pa.array([], type=pa.int64()),
            }
        )
        self.assertEqual(Operations.global_max_variable_length(empty), {})
        # A missing required column still fails on a zero-row table.
        with self.assertRaises(ValueError):
            Operations.global_max_variable_length(
                pa.table({"variable_name": pa.array([], type=pa.string())})
            )
        with self.assertRaises(TypeError):
            Operations.max_variable_value_length("not a table")


if __name__ == "__main__":
    unittest.main()

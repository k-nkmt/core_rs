"""Converted equality (`type_insensitive`) — public API tests.

`Text` compares both operands' text byte-exactly; `Numeric` compares
through the safe numeric cast, where two unconvertible cells are
equal to each other and to nothing valid.
"""

import unittest
from decimal import Decimal

import pyarrow as pa

from core_rs import BooleanLogic, Operator, Plan, Rule


def _tags(plan: Plan, table: pa.Table) -> list[str]:
    result = plan.collect(table)
    assert isinstance(result, pa.ChunkedArray)
    assert result.type == pa.string()
    return result.to_pylist()


class TestConvertedEquality(unittest.TestCase):
    def test_not_equal_to_numeric(self):
        table = pa.table(
            {
                "STRESC": pa.array(
                    ["1.20e2", "bad", "", None, "9007199254740993"],
                    type=pa.string(),
                ),
                "STRESN": pa.array(
                    [120, 17, 0, None, 9007199254740993], type=pa.int64()
                ),
            }
        )
        plan = Operator.not_equal_to(
            "STRESC", column="STRESN", type_insensitive="numeric"
        )
        # 1.20e2 == 120; bad != 17; "" and the null pair are absent.
        self.assertEqual(
            _tags(plan, table), ["pass", "fail", "fail", "pass", "pass"]
        )

    def test_equal_to_text(self):
        table = pa.table(
            {
                "TDSTOFF": pa.array(
                    ["0", "00", "0.0", "", None], type=pa.string()
                )
            }
        )
        plan = Operator.equal_to(
            "TDSTOFF",
            value=pa.scalar(0, type=pa.int64()),
            type_insensitive=True,
        )
        # Byte-exact: only "0" equals the Int64 0's formatted "0".
        self.assertEqual(
            _tags(plan, table), ["fail", "pass", "pass", "pass", "pass"]
        )


    def test_numeric_conversion_float32_and_decimal128(self):
        for array, scalar in [
            (
                pa.array([0.1, 0.5, None], type=pa.float32()),
                pa.scalar("0.1"),
            ),
            (
                pa.array(
                    [Decimal("0.10"), Decimal("0.50"), None],
                    type=pa.decimal128(3, 2),
                ),
                pa.scalar("0.1"),
            ),
        ]:
            with self.subTest(array_type=array.type):
                table = pa.table({"X": array})
                plan = Operator.equal_to(
                    "X", value=scalar, type_insensitive="numeric"
                )
                self.assertEqual(_tags(plan, table), ["fail", "pass", "pass"])

    def test_text_conversion_decimal_canonicalizes_trailing_zeroes(self):
        table = pa.table(
            {
                "X": pa.array(
                    [Decimal("1.00"), Decimal("1.20"), None],
                    type=pa.decimal128(3, 2),
                )
            }
        )
        plan = Operator.equal_to(
            "X", value=pa.scalar("1"), type_insensitive=True
        )
        self.assertEqual(_tags(plan, table), ["fail", "pass", "pass"])

    def test_code_built_rule_accepts_float32_and_decimal128_scalars(self):
        cases = [
            (
                pa.array([0.0, -0.0], type=pa.float32()),
                pa.scalar(0.0, type=pa.float32()),
                [1, 2],
            ),
            (
                pa.array(
                    [Decimal("0.00"), Decimal("1.00")],
                    type=pa.decimal128(3, 2),
                ),
                pa.scalar(Decimal("0.0"), type=pa.decimal128(2, 1)),
                [1],
            ),
        ]
        for array, scalar, rows in cases:
            with self.subTest(array_type=array.type):
                table = pa.table({"X": array})
                rule = Rule.record_data(
                    check=BooleanLogic.all(
                        [Operator.equal_to("X", value=scalar)]
                    ),
                    message="value mismatch",
                    sensitivity="record",
                )
                result = rule.evaluate([table])
                self.assertEqual(result.status, "accepted")
                (report,) = result.reports
                self.assertEqual(report.status, "succeeded")
                self.assertEqual([f.row_number for f in report.findings], rows)

    def test_type_insensitive_validates_value(self):
        with self.assertRaises(TypeError):
            Operator.equal_to(
                "X", value=pa.scalar(0, type=pa.int64()), type_insensitive=1
            )
        with self.assertRaises(TypeError):
            Operator.equal_to(
                "X",
                value=pa.scalar(0, type=pa.int64()),
                type_insensitive="yes",
            )
        # Ordering comparisons adopt the keyword with the same validation.
        with self.assertRaises(TypeError):
            Operator.less_than(
                "X",
                value=pa.scalar(0, type=pa.int64()),
                type_insensitive="yes",
            )

    def test_code_built_rule_report(self):
        table = pa.table(
            {
                "STRESC": pa.array(["120", "bad", ""], type=pa.string()),
                "STRESN": pa.array([120, 17, 0], type=pa.int64()),
            }
        )
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.not_equal_to(
                        "STRESC", column="STRESN", type_insensitive="numeric"
                    )
                ]
            ),
            message="value mismatch",
            sensitivity="record",
        )
        result = rule.evaluate([table])
        self.assertEqual(result.status, "accepted")
        (report,) = result.reports
        self.assertEqual(report.status, "succeeded")
        # bad != 17 and "" is absent-vs-present; 120 casts equal.
        self.assertEqual([f.row_number for f in report.findings], [2, 3])


if __name__ == "__main__":
    unittest.main()

"""Public ``Operations`` scalar-aggregate acceptance tests:
``min_date``/``max_date`` over complete local calendar dates,
``max`` over the numeric and text dtypes, and the ``dy`` study-day
difference — all table-level calls returning plain Python values."""

import sys
import unittest
from decimal import Decimal

import pyarrow as pa

from core_rs import BooleanLogic, Operations, Operator, Rule, Scope
from core_rs import operations as ops

from case_runner import table_with_attributes


def dtc_table():
    return pa.table(
        {
            "DTC": pa.array(
                [
                    None,
                    "2020-02",
                    "2019-02-29",
                    "2020-02-29T23:30-05:00",
                    "2021-02-03 invalid time ignored",
                    "0000-01-01",
                ],
                type=pa.string(),
            )
        }
    )


class DateAggregateTest(unittest.TestCase):
    def test_min_and_max_date_select_complete_calendar_dates(self):
        table = dtc_table()
        self.assertEqual(Operations.min_date(table, name="DTC"), "2020-02-29")
        self.assertEqual(Operations.max_date(table, name="DTC"), "2021-02-03")

    def test_date_aggregate_filter_and_empty_result(self):
        table = pa.table(
            {
                "DTC": pa.array(
                    ["2020-01-05", "2019-12-30", "2020-03-01"],
                    type=pa.string(),
                ),
                "KIND": pa.array(["x", "y", "x"], type=pa.string()),
            }
        )
        self.assertEqual(
            Operations.min_date(table, name="DTC", filter={"KIND": "x"}),
            "2020-01-05",
        )
        # No qualifying cell reports "".
        self.assertEqual(
            Operations.min_date(table, name="DTC", filter={"KIND": "z"}),
            "",
        )
        zero_rows = pa.table({"DTC": pa.array([], type=pa.string())})
        self.assertEqual(Operations.max_date(zero_rows, name="DTC"), "")

    def test_date_aggregate_binding_errors(self):
        table = pa.table({"N": pa.array([1], type=pa.int64())})
        with self.assertRaises(ValueError):
            Operations.min_date(table, name="MISSING")
        with self.assertRaises(ValueError):
            Operations.max_date(table, name="N")
        with self.assertRaises(TypeError):
            Operations.min_date(table, name=1)


class MaxAggregateTest(unittest.TestCase):
    def test_max_compares_uint64_exactly(self):
        table = pa.table(
            {"V": pa.array([(1 << 63) + 1, (1 << 63) + 2], type=pa.uint64())}
        )
        self.assertEqual(Operations.max(table, name="V"), (1 << 63) + 2)
        table = pa.table({"V": pa.array([-5, 0, -3], type=pa.int64())})
        self.assertEqual(Operations.max(table, name="V"), 0)
        table = pa.table({"V": pa.array([3, 7, 7], type=pa.int8())})
        self.assertEqual(Operations.max(table, name="V"), 7)

    def test_max_text_and_float(self):
        table = pa.table(
            {"V": pa.array(["2025-2", "2025-10", "", None], type=pa.large_string())}
        )
        self.assertEqual(Operations.max(table, name="V"), "2025-2")
        table = pa.table(
            {
                "V": pa.array(
                    [float("nan"), 1.5, float("inf"), None],
                    type=pa.float64(),
                )
            }
        )
        self.assertEqual(Operations.max(table, name="V"), float("inf"))
        table = pa.table({"V": pa.array([1.5, 2.25], type=pa.float32())})
        self.assertEqual(Operations.max(table, name="V"), 2.25)

    def test_max_no_competing_value_is_none(self):
        table = pa.table({"V": pa.array([], type=pa.int64())})
        self.assertIsNone(Operations.max(table, name="V"))
        table = pa.table(
            {"V": pa.array([float("nan"), None], type=pa.float64())}
        )
        self.assertIsNone(Operations.max(table, name="V"))

    def test_max_unadopted_type_and_missing_column(self):
        table = pa.table({"V": pa.array([], type=pa.bool_())})
        with self.assertRaises(ValueError):
            Operations.max(table, name="V")
        with self.assertRaises(ValueError):
            Operations.max(table, name="MISSING")
        with self.assertRaises(TypeError):
            Operations.max("not a table", name="V")

    def test_max_filter(self):
        table = pa.table(
            {
                "V": pa.array(["a", "zz", "b"], type=pa.string()),
                "KIND": pa.array(["x", "y", "x"], type=pa.string()),
            }
        )
        self.assertEqual(
            Operations.max(table, name="V", filter={"KIND": "x"}), "b"
        )


class DyTest(unittest.TestCase):
    def test_dy_day_differences(self):
        self.assertEqual(Operations.dy("2020-01-01", "2020-01-01"), 1)
        self.assertEqual(Operations.dy("2019-12-31", "2020-01-01"), -1)
        self.assertEqual(Operations.dy("2020-03-01", "2020-02-28"), 3)
        self.assertEqual(Operations.dy("2020", "2020-06-15"), 1)
        self.assertEqual(Operations.dy("2020-02", "2020-01-15"), 32)
        self.assertEqual(
            Operations.dy("2020-02-29T23:30-05:00", "2020-02-28"), 2
        )
        self.assertEqual(
            Operations.dy("2020-02-29T23:30-0500", "2020-02-29"), 1
        )

    def test_dy_invalid_or_absent_is_none(self):
        self.assertIsNone(Operations.dy(None, "2020-01-01"))
        self.assertIsNone(Operations.dy("2020-01-01", None))
        self.assertIsNone(Operations.dy("2020-02-30", "2020-01-01"))
        self.assertIsNone(Operations.dy("202", "2020-01-01"))
        self.assertIsNone(Operations.dy("2020-02-29T99:00", "2020-01-01"))

    def test_dy_argument_types(self):
        with self.assertRaises(TypeError):
            Operations.dy(20200101, "2020-01-01")
        with self.assertRaises(TypeError):
            Operations.dy("2020-01-01", object())


def ts_table():
    return table_with_attributes(
        pa.table(
            {
                "TSPARMCD": pa.array(
                    ["SSTDTC", "SSTDTC", "OTHER", "SSTDTC"],
                    type=pa.string(),
                ),
                "TSVAL": pa.array(
                    ["2021-01-04", "2021-01-02", "2021-01-04", ""],
                    type=pa.string(),
                ),
            }
        ),
        name="ts",
        domain="TS",
        dataset_class="TRIAL DESIGN",
        file_name="ts.xpt",
    )


def dm_table():
    return table_with_attributes(
        pa.table(
            {
                "RFICDTC": pa.array(
                    ["2021-01", "2021-01-02T00:01", "2021-02-03", "2021-02-30"],
                    type=pa.string(),
                )
            }
        ),
        name="dm",
        domain="DM",
        dataset_class="SPECIAL PURPOSE",
        file_name="dm.xpt",
    )


class RuleBoundDateAggregateTest(unittest.TestCase):
    """A code-built ``min_date`` reading an out-of-scope ``domain``
    source, bound into a ``date_not_equal_to`` operand — the
    CORE-900001 shape."""

    def test_min_date_binds_date_operand(self):
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.equal_to(
                        "TSPARMCD", value=pa.scalar("SSTDTC")
                    ),
                    Operator.non_empty("TSVAL"),
                    Operator.date_not_equal_to("TSVAL", column="$min"),
                ]
            ),
            message="TSVAL is not the expected date",
            sensitivity="record",
            output_variables=["TSVAL", "$min"],
            operations=[
                ops.min_date(
                    "$min", name="RFICDTC", domain="DM"
                )
            ],
            scope=Scope(domains_include=["TS"]),
        )
        result = rule.evaluate([ts_table(), dm_table()])
        self.assertEqual(result.status, "accepted")
        ts_report, dm_report = result.reports
        self.assertEqual(dm_report.outcome, "skip")
        self.assertEqual(ts_report.outcome, "fail")
        (finding,) = ts_report.findings
        self.assertEqual(finding.row_number, 1)
        self.assertEqual(finding.values["TSVAL"], "2021-01-04")
        self.assertEqual(finding.values["$min"], "2021-01-02")


if __name__ == "__main__":
    unittest.main()


class MinAggregateTest(unittest.TestCase):
    def test_min_int_float_nan_filter_and_empty(self):
        table = pa.table(
            {
                "V": pa.array([3, 2, None], type=pa.int64()),
                "K": pa.array(["x", "y", "x"], type=pa.string()),
            }
        )
        self.assertEqual(Operations.min(table, name="V"), 2)
        self.assertEqual(Operations.min(table, name="V", filter={"K": "x"}), 3)
        empty = pa.table({"V": pa.array([], type=pa.int64())})
        self.assertIsNone(Operations.min(empty, name="V"))

        floats = pa.table(
            {"V": pa.array([float("nan"), 2.5, None], type=pa.float64())}
        )
        self.assertEqual(Operations.min(floats, name="V"), 2.5)
        unsigned = pa.table({"V": pa.array([1], type=pa.uint64())})
        with self.assertRaises(ValueError):
            Operations.min(unsigned, name="V")
        with self.assertRaises(TypeError):
            Operations.min(floats, name=1)

    def test_min_scans_multiple_batches(self):
        batches = [
            pa.record_batch([pa.array([5, None], type=pa.int64())], names=["V"]),
            pa.record_batch([pa.array([2, 4], type=pa.int64())], names=["V"]),
        ]
        table = pa.Table.from_batches(batches)
        self.assertEqual(Operations.min(table, name="V"), 2)

    def test_missing_min_column_is_indeterminate_not_false(self):
        table = pa.table({"V": pa.array([1], type=pa.int64())})
        minimum = ops.min("$min", name="MISSING")
        result = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.equal_to(minimum, value=pa.scalar(1, type=pa.int64()))]
            ),
            message="missing input",
            sensitivity="record",
            operations=[minimum],
        ).evaluate([table])
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "skip"))
        self.assertEqual(report.findings, ())

    def test_empty_min_output_is_typed_null(self):
        table = pa.table({"V": pa.array([None], type=pa.float64())})
        minimum = ops.min("$min", name="V")
        result = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.not_equal_to(minimum, value=pa.scalar(1.0, type=pa.float64()))]
            ),
            message="empty",
            sensitivity="record",
            operations=[minimum],
            output_variables=[minimum],
        ).evaluate([table])
        (report,) = result.reports
        self.assertEqual(report.outcome, "fail")
        self.assertEqual([finding.values["$min"] for finding in report.findings], [None])

    def test_grouped_min_by_preserves_type_and_null_groups(self):
        table = pa.table(
            {
                "G": pa.array(["a", "a", "b", "b"], type=pa.string()),
                "V": pa.array([3.5, None, None, None], type=pa.float64()),
            }
        )
        self.assertEqual(
            Operations.grouped_min_by(table, name="V", group=["G"]),
            {("a",): 3.5, ("b",): None},
        )

    def test_min_rule_scalar_float_equality_reverse_and_output(self):
        table = pa.table({"V": pa.array([3.5, 2.5], type=pa.float64())})
        minimum = ops.min("$min", name="V")
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.equal_to(minimum, value=pa.scalar(2.5, type=pa.float64()))]
            ),
            message="minimum matched",
            sensitivity="record",
            operations=[minimum],
            output_variables=["V", minimum],
        )
        (report,) = rule.evaluate([table]).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(
            [(finding.row_number, finding.values["$min"]) for finding in report.findings],
            [(1, 2.5), (2, 2.5)],
        )

        reverse = Rule.record_data(
            check=BooleanLogic.all([Operator.equal_to("V", column=minimum)]),
            message="row equals minimum",
            sensitivity="record",
            operations=[minimum],
        )
        (report,) = reverse.evaluate([table]).reports
        self.assertEqual([finding.row_number for finding in report.findings], [2])

    def test_grouped_min_rule_and_exact_integer_comparison(self):
        table = pa.table(
            {
                "G": pa.array(["a", "a", "b"], type=pa.string()),
                "V": pa.array([3, 2, 10], type=pa.int64()),
            }
        )
        minimum = ops.min("$min", name="V", group=["G"])
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.less_than_or_equal_to(minimum, value=pa.scalar(2, type=pa.int64()))]
            ),
            message="group minimum is small",
            sensitivity="record",
            operations=[minimum],
            output_variables=["G", "V", minimum],
        )
        (report,) = rule.evaluate([table]).reports
        self.assertEqual(
            [(finding.row_number, finding.values["$min"]) for finding in report.findings],
            [(1, 2), (2, 2)],
        )

        big = 1 << 53
        exact = pa.table({"V": pa.array([big + 1], type=pa.int64())})
        minimum = ops.min("$min", name="V")
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.not_equal_to(minimum, value=pa.scalar(float(big), type=pa.float64()))]
            ),
            message="large integers remain exact",
            sensitivity="record",
            operations=[minimum],
        )
        (report,) = rule.evaluate([exact]).reports
        self.assertEqual((report.outcome, len(report.findings)), ("fail", 1))

    def test_min_yaml_and_code_built_rule_agree(self):
        table = pa.table({"V": pa.array([3, 2, None], type=pa.int64())})
        yaml = """Check:
  all:
    - name: $min
      operator: equal_to
      value: 2
Operations:
  - id: $min
    operator: min
    name: V
Outcome: {Message: x, Output Variables: [V, $min]}
"""
        from core_rs import evaluate_rule

        yaml_result = evaluate_rule(yaml, [table], format="custom")
        minimum = ops.min("$min", name="V")
        code_result = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.equal_to(minimum, value=pa.scalar(2, type=pa.int64()))]
            ),
            message="x",
            sensitivity="record",
            operations=[minimum],
            output_variables=["V", minimum],
        ).evaluate([table])
        self.assertEqual(yaml_result.to_dict(), code_result.to_dict())

    def test_numeric_ordering_accepts_numeric_text_equality_does_not(self):
        table = pa.table(
            {
                "V": pa.array([1], type=pa.int64()),
                "T": pa.array(["0"], type=pa.string()),
            }
        )
        minimum = ops.min("$min", name="V")

        result = Rule.record_data(
            check=BooleanLogic.all([Operator.equal_to("T", column=minimum)]),
            message="bad physical type",
            sensitivity="record",
            operations=[minimum],
        ).evaluate([table])
        (report,) = result.reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "evaluation_error")

        result = Rule.record_data(
            check=BooleanLogic.all([Operator.less_than("T", column=minimum)]),
            message="numeric text ordering",
            sensitivity="record",
            operations=[minimum],
        ).evaluate([table])
        (report,) = result.reports
        self.assertEqual(report.status, "succeeded")
        self.assertEqual(report.outcome, "fail")

    def test_min_rejects_text_comparison_and_unadopted_source_type(self):
        table = pa.table({"V": pa.array([1], type=pa.int64())})
        minimum = ops.min("$min", name="V")
        result = Rule.record_data(
            check=BooleanLogic.all([Operator.equal_to(minimum, value=pa.scalar("1"))]),
            message="bad type",
            sensitivity="record",
            operations=[minimum],
        ).evaluate([table])
        self.assertEqual(result.status, "error")
        self.assertEqual(result.diagnostic.code, "invalid_definition")

        invalid_name = Rule.record_data(
            check=BooleanLogic.all([Operator.exists("V")]),
            message="bad operation name",
            sensitivity="record",
            operations=[ops.min("$min", name="$not_a_column")],
        ).evaluate([table])
        self.assertEqual(invalid_name.status, "error")
        self.assertEqual(invalid_name.diagnostic.path, "Operations[0].name")

        text = pa.table({"V": pa.array(["1"], type=pa.string())})
        result = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.equal_to(minimum, value=pa.scalar(1, type=pa.int64()))]
            ),
            message="bad source",
            sensitivity="record",
            operations=[minimum],
        ).evaluate([text])
        (report,) = result.reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "evaluation_error")


class MeanAggregateTest(unittest.TestCase):
    def test_mean_int_float_nan_filter_infinity_and_empty(self):
        table = pa.table(
            {
                "V": pa.array([2, 3, None], type=pa.int64()),
                "K": pa.array(["x", "x", "y"], type=pa.string()),
            }
        )
        self.assertEqual(Operations.mean(table, name="V"), 2.5)
        self.assertEqual(Operations.mean(table, name="V", filter={"K": "x"}), 2.5)
        empty = pa.table({"V": pa.array([], type=pa.int64())})
        self.assertIsNone(Operations.mean(empty, name="V"))

        floats = pa.table(
            {"V": pa.array([float("nan"), 2.5, None, 3.5], type=pa.float64())}
        )
        self.assertEqual(Operations.mean(floats, name="V"), 3.0)
        for infinity in (float("inf"), float("-inf")):
            infinite = pa.table({"V": pa.array([infinity], type=pa.float64())})
            with self.assertRaises(ValueError):
                Operations.mean(infinite, name="V")
        unsigned = pa.table({"V": pa.array([1], type=pa.uint64())})
        with self.assertRaises(ValueError):
            Operations.mean(unsigned, name="V")
        with self.assertRaises(TypeError):
            Operations.mean(floats, name=1)

    def test_mean_preserves_exact_zero_and_the_finite_boundary(self):
        table = pa.table({"V": pa.array([1.0, 2.0, -3.0], type=pa.float64())})
        self.assertEqual(Operations.mean(table, name="V"), 0.0)

        maximum = sys.float_info.max
        table = pa.table({"V": pa.array([maximum] * 11, type=pa.float64())})
        self.assertEqual(Operations.mean(table, name="V"), maximum)

        table = pa.table({"V": pa.array([0.1, 0.1, 0.1], type=pa.float64())})
        self.assertEqual(Operations.mean(table, name="V"), 0.1)
        table = pa.table({"V": pa.array([maximum] * 5, type=pa.float64())})
        self.assertEqual(Operations.mean(table, name="V"), maximum)

    def test_mean_preserves_small_terms_through_cancellation_in_either_order(self):
        for values in ([1e16, 1.0, -1e16], [1e16, -1e16, 1.0]):
            table = pa.table({"V": pa.array(values, type=pa.float64())})
            self.assertAlmostEqual(
                Operations.mean(table, name="V"), 1.0 / 3.0, places=15
            )

    def test_mean_rule_equality_output_and_yaml_equivalence(self):
        table = pa.table({"V": pa.array([2, 3], type=pa.int64())})
        mean = ops.mean("$mean", name="V")
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.equal_to(mean, value=pa.scalar(2.5, type=pa.float64()))]
            ),
            message="x",
            sensitivity="record",
            operations=[mean],
            output_variables=["V", mean],
        )
        code_result = rule.evaluate([table])
        (report,) = code_result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(
            [(finding.row_number, finding.values["$mean"]) for finding in report.findings],
            [(1, 2.5), (2, 2.5)],
        )

        yaml = """Check:
  all:
    - name: $mean
      operator: equal_to
      value: 2.5
Operations:
  - id: $mean
    operator: mean
    name: V
Outcome: {Message: x, Output Variables: [V, $mean]}
"""
        from core_rs import evaluate_rule

        yaml_result = evaluate_rule(yaml, [table], format="custom")
        self.assertEqual(yaml_result.to_dict(), code_result.to_dict())

    def test_empty_mean_output_is_float_null(self):
        table = pa.table({"V": pa.array([None], type=pa.float64())})
        mean = ops.mean("$mean", name="V")
        result = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.not_equal_to(mean, value=pa.scalar(1.0, type=pa.float64()))]
            ),
            message="empty",
            sensitivity="record",
            operations=[mean],
            output_variables=[mean],
        ).evaluate([table])
        (report,) = result.reports
        self.assertEqual(report.outcome, "fail")
        self.assertEqual([finding.values["$mean"] for finding in report.findings], [None])

    def test_mean_float32_widens_exactly_and_decimal_returns_exact_decimal(self):
        table = pa.table({"V": pa.array([0.1, 0.2], type=pa.float32())})
        expected = (
            pa.scalar(0.1, type=pa.float32()).as_py()
            + pa.scalar(0.2, type=pa.float32()).as_py()
        ) / 2
        self.assertEqual(Operations.mean(table, name="V"), expected)

        decimals = pa.table(
            {
                "V": pa.array(
                    [Decimal("0.10"), Decimal("0.11")], type=pa.decimal128(5, 2)
                )
            }
        )
        self.assertEqual(
            Operations.mean(decimals, name="V"),
            Decimal("0.10500000000000000000000000000000000"),
        )

        empty = pa.table({"V": pa.array([], type=pa.decimal128(5, 2))})
        self.assertIsNone(Operations.mean(empty, name="V"))

    def test_decimal_mean_keeps_representable_result_when_intermediate_widens(self):
        decimal_type = pa.decimal128(1, 0)
        table = pa.table({"V": pa.array([9, 9], type=decimal_type)})
        expected = Decimal("9." + "0" * 37)
        result = Operations.mean(table, name="V")
        self.assertEqual(result, expected)
        self.assertEqual(result.as_tuple().exponent, -37)

        mean = ops.mean("$mean", name="V")
        rule_result = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.equal_to(mean, value=pa.scalar(expected, type=pa.decimal128(38, 37)))]
            ),
            message="mean boundary",
            sensitivity="record",
            operations=[mean],
        ).evaluate([table])
        self.assertEqual(rule_result.reports[0].outcome, "fail")

    def test_mean_interval_boundaries_across_float64_and_decimal_entry_points(self):
        decimal_type = pa.decimal128(38, 18)
        tables = {
            "float64": pa.table(
                {
                    "V": pa.array([0.1, 0.2], type=pa.float64()),
                    "BOUND": pa.array([0.15, 0.15], type=pa.float64()),
                }
            ),
            "decimal": pa.table(
                {
                    "V": pa.array(
                        [Decimal("0.1"), Decimal("0.2")], type=decimal_type
                    ),
                    "BOUND": pa.array(
                        [Decimal("0.15"), Decimal("0.15")], type=decimal_type
                    ),
                }
            ),
        }
        self.assertEqual(
            Operations.mean(tables["float64"], name="V"), 0.15000000000000002
        )
        self.assertEqual(
            Operations.mean(tables["decimal"], name="V"),
            Decimal("0.150000000000000000"),
        )

        def outcome(table, operator, scalar, decimal=False):
            mean = ops.mean("$mean", name="V")
            method = getattr(Operator, operator)
            code = Rule.record_data(
                check=BooleanLogic.all([method(mean, value=scalar)]),
                message="boundary",
                sensitivity="record",
                operations=[mean],
            ).evaluate([table])
            literal = "0.15" if scalar.as_py() in (0.15, Decimal("0.15")) else "0.16"
            yaml = f"""Check:
  all:
    - name: $mean
      operator: {operator}
      value: {literal}
Operations:
  - id: $mean
    operator: mean
    name: V
Outcome: {{Message: boundary}}
"""
            from core_rs import evaluate_rule

            yaml_result = evaluate_rule(yaml, [table], format="custom")
            self.assertEqual(yaml_result.to_dict(), code.to_dict())
            (report,) = code.reports
            if report.outcome == "fail":
                self.assertEqual(
                    [finding.row_number for finding in report.findings], [1, 2]
                )
            return report.outcome

        expectations = {
            "float64": {
                "greater_than_or_equal_to": "fail",
                "less_than": "fail",
                "equal_to": "pass",
                "less_than_or_equal_to": "pass",
            },
            "decimal": {
                "greater_than_or_equal_to": "fail",
                "less_than": "fail",
                "equal_to": "fail",
                "less_than_or_equal_to": "fail",
            },
        }
        for kind, table in tables.items():
            decimal = kind == "decimal"
            lower = pa.scalar(
                Decimal("0.15") if decimal else 0.15,
                type=decimal_type if decimal else pa.float64(),
            )
            upper = pa.scalar(
                Decimal("0.16") if decimal else 0.16,
                type=decimal_type if decimal else pa.float64(),
            )
            for operator, scalar in (
                ("greater_than_or_equal_to", lower),
                ("less_than", upper),
                ("equal_to", lower),
                ("less_than_or_equal_to", lower),
            ):
                with self.subTest(kind=kind, operator=operator):
                    self.assertEqual(
                        outcome(table, operator, scalar, decimal),
                        expectations[kind][operator],
                    )

            mean = ops.mean("$mean", name="V")
            column_rule = Rule.record_data(
                check=BooleanLogic.all(
                    [Operator.less_than_or_equal_to(mean, column="BOUND")]
                ),
                message="column boundary",
                sensitivity="record",
                operations=[mean],
            ).evaluate([table])
            self.assertEqual(
                column_rule.reports[0].outcome,
                expectations[kind]["less_than_or_equal_to"],
            )

        for kind, values in (
            ("float64", [0.15, 0.17]),
            ("decimal", [Decimal("0.15"), Decimal("0.17")]),
        ):
            decimal = kind == "decimal"
            type_ = decimal_type if decimal else pa.float64()
            table = pa.table({"V": pa.array(values, type=type_)})
            mean = ops.mean("$mean", name="V")
            result = Rule.record_data(
                check=BooleanLogic.all(
                    [
                        Operator.less_than(
                            mean,
                            value=pa.scalar(
                                Decimal("0.16") if decimal else 0.16,
                                type=type_,
                            ),
                        )
                    ]
                ),
                message="upper exclusive",
                sensitivity="record",
                operations=[mean],
            ).evaluate([table])
            self.assertEqual((kind, result.reports[0].outcome), (kind, "pass"))

    def test_mean_infinity_is_evaluation_error_and_group_is_unsupported(self):
        table = pa.table({"V": pa.array([float("inf")], type=pa.float64())})
        mean = ops.mean("$mean", name="V")
        result = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.equal_to(mean, value=pa.scalar(1.0, type=pa.float64()))]
            ),
            message="infinite",
            sensitivity="record",
            operations=[mean],
        ).evaluate([table])
        (report,) = result.reports
        self.assertEqual(report.status, "error")
        self.assertEqual(report.diagnostic.code, "evaluation_error")

        yaml = """Check:
  all:
    - name: $mean
      operator: equal_to
      value: 2.5
Operations:
  - id: $mean
    operator: mean
    name: V
    group: [V]
Outcome: {Message: x}
"""
        from core_rs import evaluate_rule

        grouped = evaluate_rule(
            yaml,
            [pa.table({"V": pa.array([2], type=pa.int64())})],
            format="custom",
        )
        self.assertEqual(grouped.status, "unsupported")
        self.assertEqual(grouped.diagnostic.code, "unsupported_definition")
        self.assertEqual(grouped.diagnostic.path, "Operations[0].group")

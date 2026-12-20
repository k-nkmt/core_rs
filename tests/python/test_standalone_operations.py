"""Public ``Operations`` acceptance tests: standalone ``record_count``,
``distinct``, and ``grouped_record_count`` over ``pyarrow.Table``
inputs, plus feeding a derived count or distinct list into a direct
check (the CORE-900002 and CORE-900001 shapes)."""

import unittest
from decimal import Decimal

import pyarrow as pa

from core_rs import BooleanLogic, Operations, Operator

from case_runner import tables_of
from cases import CASES

TS = tables_of(CASES["operations.record_count"])["ts-id"]
DISTINCT_TABLES = tables_of(CASES["operations.distinct"])
DM = DISTINCT_TABLES["dm-id"]
TA = DISTINCT_TABLES["ta-id"]
GROUPED_TS = tables_of(CASES["operations.grouped_record_count.same_table"])[
    "ts-id"
]
FIXED_CODES = ["SCRNFAIL", "NOTASSGN", "NOTTRT", "UNPLAN"]


def text_table(columns: dict) -> pa.Table:
    return pa.table(
        {name: pa.array(values, type=pa.string()) for name, values in columns.items()}
    )


def armcd_check(ta: pa.Table):
    """The CORE-900001 check: ACTARMCD must be a fixed code or appear
    in TA's ARMCD set."""
    return BooleanLogic.all(
        [
            Operator.is_not_contained_by("ACTARMCD", FIXED_CODES),
            Operator.is_not_contained_by(
                "ACTARMCD", Operations.distinct(ta, name="ARMCD")
            ),
        ]
    )


class RecordCountTest(unittest.TestCase):
    def test_randqt_counts(self):
        self.assertEqual(
            Operations.record_count(TS, filter={"TSPARMCD": "TRT"}), 1
        )
        self.assertEqual(
            Operations.record_count(
                TS, name="TSPARMCD", filter={"TSPARMCD": "TRT"}
            ),
            1,
        )
        self.assertEqual(
            Operations.record_count(TS, filter={"TSPARMCD": "RANDQT"}), 0
        )
        self.assertEqual(Operations.record_count(TS), 1)

    def test_counts_feed_a_dataset_shape_check(self):
        counts = pa.table(
            {
                "$trt_count": pa.array(
                    [
                        Operations.record_count(
                            TS, filter={"TSPARMCD": "TRT"}
                        )
                    ],
                    type=pa.int64(),
                ),
                "$randqt_count": pa.array(
                    [
                        Operations.record_count(
                            TS, filter={"TSPARMCD": "RANDQT"}
                        )
                    ],
                    type=pa.int64(),
                ),
            }
        )
        check = BooleanLogic.all(
            [
                Operator.equal_to("$trt_count", value=pa.scalar(1)),
                Operator.less_than("$randqt_count", value=pa.scalar(1)),
            ]
        )
        self.assertEqual(check.collect(counts).to_pylist(), ["fail"])

    def test_typed_zero_row_table_counts_zero(self):
        empty = pa.table({"TSPARMCD": pa.array([], type=pa.string())})
        self.assertEqual(
            Operations.record_count(
                empty, name="TSPARMCD", filter={"TSPARMCD": "TRT"}
            ),
            0,
        )

    def test_count_without_columns(self):
        table = pa.table({"X": [1, 2]}).select([])
        self.assertEqual(Operations.record_count(table), 2)

    def test_multi_condition_filter_is_a_conjunction(self):
        table = text_table({"A": ["x", "x", "y"], "B": ["1", "2", "1"]})
        self.assertEqual(
            Operations.record_count(table, filter={"A": "x", "B": "1"}), 1
        )


class DistinctTest(unittest.TestCase):
    def test_actarmcd_ta_values(self):
        self.assertEqual(Operations.distinct(TA, name="ARMCD"), ["A"])

    def test_values_sorted_deduplicated_and_preserved(self):
        table = text_table({"V": ["b", "A", "b", None, "", " a "]})
        self.assertEqual(
            Operations.distinct(table, name="V"), ["", " a ", "A", "b"]
        )

    def test_distinct_chain_against_dm(self):
        self.assertEqual(
            tuple(armcd_check(TA).collect(DM).to_pylist()),
            ("pass", "pass", "fail", "fail", "fail"),
        )

    def test_distinct_chain_with_typed_empty_source(self):
        empty = pa.table({"ARMCD": pa.array([], type=pa.string())})
        self.assertEqual(
            tuple(armcd_check(empty).collect(DM).to_pylist()),
            ("fail", "pass", "fail", "fail", "fail"),
        )


class GroupedRecordCountTest(unittest.TestCase):
    def test_keyed_counts(self):
        counts = Operations.grouped_record_count(
            GROUPED_TS, group="TSGRPID", name="TSPARMCD"
        )
        self.assertEqual(counts, {"A": 2, "B": 1})
        self.assertEqual(counts.get("ABSENT", 0), 0)

        filtered = Operations.grouped_record_count(
            GROUPED_TS, group="TSGRPID", filter={"TSPARMCD": "ADDON"}
        )
        self.assertEqual(filtered, {"A": 1, "B": 1})

    def test_null_and_empty_string_keys(self):
        table = text_table({"G": ["A", None, ""]})
        counts = Operations.grouped_record_count(table, group="G")
        self.assertEqual(counts, {"A": 1, "": 1, None: 1})

    def test_typed_zero_row_table_gives_empty_counts(self):
        empty = pa.table({"G": pa.array([], type=pa.string())})
        self.assertEqual(
            Operations.grouped_record_count(empty, group="G"), {}
        )


class ArgumentShapeTest(unittest.TestCase):
    def test_source_must_be_a_table(self):
        for source in ([TS], "A", None, 1):
            with self.subTest(source=source):
                with self.assertRaises(TypeError):
                    Operations.record_count(source)

    def test_filter_shape(self):
        for bad in (
            ["TSPARMCD"],
            {1: "x"},
            {"TSPARMCD": 1},
            {"TSPARMCD": None},
        ):
            with self.subTest(filter=bad):
                with self.assertRaises(TypeError):
                    Operations.record_count(TS, filter=bad)
        with self.assertRaises(ValueError):
            Operations.record_count(TS, filter={"TSPARMCD": ""})
        with self.assertRaises(ValueError):
            Operations.record_count(TS, filter={"MISSING": "x"})

    def test_name_and_group_types_and_existence(self):
        for factory in (
            lambda: Operations.record_count(TS, name=1),
            lambda: Operations.distinct(TS, name=1),
            lambda: Operations.grouped_record_count(TS, group=1),
            lambda: Operations.grouped_record_count(TS, group=None),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(TypeError):
                    factory()
        for factory in (
            lambda: Operations.record_count(TS, name="MISSING"),
            lambda: Operations.distinct(TS, name="MISSING"),
            lambda: Operations.grouped_record_count(TS, group="MISSING"),
            lambda: Operations.grouped_record_count(
                TS, group="TSPARMCD", name="MISSING"
            ),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(ValueError):
                    factory()

    def test_distinct_supports_numeric_columns(self):
        ints = pa.table(
            {
                "N": pa.array(
                    [9007199254740993, 9007199254740992, 9007199254740993, None],
                    type=pa.int64(),
                )
            }
        )
        self.assertEqual(
            Operations.distinct(ints, name="N"),
            [9007199254740992, 9007199254740993],
        )
        floats = pa.table(
            {
                "N": pa.array(
                    [1.5, -0.0, float("nan"), None, 0.0],
                    type=pa.float64(),
                )
            }
        )
        self.assertEqual(Operations.distinct(floats, name="N"), [0.0, 1.5])

    def test_numeric_distinct_set_feeds_membership(self):
        floats = pa.table(
            {
                "V": pa.array(
                    [9007199254740992.0, -0.0, float("nan"), None],
                    type=pa.float64(),
                )
            }
        )
        ints = pa.table(
            {
                "V": pa.array(
                    [9007199254740992, 9007199254740993, 0, None],
                    type=pa.int64(),
                )
            }
        )
        # The float set is {0.0, 2^53.0}; only the 2^53+1 int cell has
        # no exact double representation and so is not a member.
        check = Operator.is_not_contained_by(
            "V", Operations.distinct(floats, name="V"), numeric=True
        )
        self.assertEqual(
            check.collect(ints).to_pylist(), ["pass", "fail", "pass", "fail"]
        )
        # An int set compares the same way against a double column:
        # 2^53.0 and -0.0 are exact members of {0, 2^53, 2^53+1}, so
        # `is_contained_by` flags them.
        check = Operator.is_contained_by(
            "V", Operations.distinct(ints, name="V"), numeric=True
        )
        self.assertEqual(
            check.collect(floats).to_pylist(), ["fail", "fail", "pass", "pass"]
        )

    def test_numeric_membership_edges(self):
        ints = pa.table({"V": pa.array([0, None], type=pa.int64())})
        empty = pa.table({"V": pa.array([], type=pa.int64())})
        empty_set = Operations.distinct(empty, name="V")
        check = Operator.is_contained_by("V", empty_set, numeric=True)
        self.assertEqual(check.collect(ints).to_pylist(), ["pass", "pass"])
        check = Operator.is_not_contained_by("V", empty_set, numeric=True)
        self.assertEqual(check.collect(ints).to_pylist(), ["fail", "fail"])
        floats = pa.table({"V": pa.array([float("nan"), None, 1.0], type=pa.float64())})
        self.assertEqual(check.collect(floats).to_pylist(), ["fail", "fail", "fail"])
        # A numeric set never binds a text column — even zero rows.
        text = pa.table({"V": pa.array([], type=pa.string())})
        with self.assertRaises(ValueError):
            check.collect(text)

    def test_float32_and_decimal_distinct_keep_exact_numeric_identity(self):
        floats = pa.table(
            {"N": pa.array([1.01, -0.0, 0.0, None], type=pa.float32())}
        )
        self.assertEqual(
            Operations.distinct(floats, name="N"), [0.0, float(pa.scalar(1.01, type=pa.float32()).as_py())]
        )

        decimals = pa.table(
            {
                "N": pa.array(
                    [Decimal("1.20"), Decimal("1.2"), Decimal("-1"), None],
                    type=pa.decimal128(10, 2),
                )
            }
        )
        self.assertEqual(
            Operations.distinct(decimals, name="N"),
            [Decimal("-1.00"), Decimal("1.20")],
        )

    def test_numeric_membership_distinguishes_float_widths(self):
        float32_set = pa.array([1.01], type=pa.float32())
        check = Operator.is_contained_by("V", float32_set, numeric=True)
        self.assertEqual(
            check.collect(
                pa.table({"V": pa.array([1.01], type=pa.float32())})
            ).to_pylist(),
            ["fail"],
        )
        self.assertEqual(
            check.collect(
                pa.table({"V": pa.array([1.01], type=pa.float64())})
            ).to_pylist(),
            ["pass"],
        )
        decimal = pa.table(
            {"V": pa.array([Decimal("1.01")], type=pa.decimal128(4, 2))}
        )
        with self.assertRaises(ValueError):
            check.collect(decimal)

    def test_decimal_membership_is_scale_independent_and_rejects_floats(self):
        check = Operator.is_contained_by(
            "V", [Decimal("1.20"), Decimal("1")], numeric=True
        )
        decimals = pa.table(
            {
                "V": pa.array(
                    [Decimal("1.2"), Decimal("1.0"), Decimal("2")],
                    type=pa.decimal128(3, 1),
                )
            }
        )
        self.assertEqual(check.collect(decimals).to_pylist(), ["fail", "fail", "pass"])
        ints = pa.table({"V": pa.array([1, 2], type=pa.int64())})
        self.assertEqual(check.collect(ints).to_pylist(), ["fail", "pass"])
        floats = pa.table({"V": pa.array([1.2], type=pa.float64())})
        with self.assertRaises(ValueError):
            check.collect(floats)

    def test_decimal_membership_preserves_38_digit_distinct_values(self):
        value = Decimal("1.2345678901234567890123456789012345678")
        decimal_type = pa.decimal128(38, 37)
        table = pa.table({"V": pa.array([value], type=decimal_type)})
        members = Operations.distinct(table, name="V")
        check = Operator.is_contained_by("V", members, numeric=True)
        self.assertEqual(check.collect(table).to_pylist(), ["fail"])

    def test_numeric_membership_consumes_iterators_once(self):
        table = pa.table({"V": pa.array([1, 2, 3], type=pa.int64())})
        for values in ([1, 2], iter([1, 2])):
            with self.subTest(values=type(values).__name__):
                check = Operator.is_contained_by("V", values, numeric=True)
                self.assertEqual(
                    check.collect(table).to_pylist(), ["fail", "fail", "pass"]
                )

    def test_numeric_membership_accepts_typed_arrays_including_empty_decimal(self):
        values = pa.array([], type=pa.decimal128(10, 2))
        check = Operator.is_contained_by("V", values, numeric=True)
        decimals = pa.table(
            {"V": pa.array([Decimal("1")], type=pa.decimal128(10, 2))}
        )
        self.assertEqual(check.collect(decimals).to_pylist(), ["pass"])
        with self.assertRaises(TypeError):
            Operator.is_contained_by(
                "V", pa.array([], type=pa.int32()), numeric=True
            )

    def test_numeric_membership_argument_shapes(self):
        for bad in ([1, 2.5], [True], ["1"], [None], "1", 1):
            with self.subTest(values=bad):
                with self.assertRaises(TypeError):
                    Operator.is_not_contained_by("V", bad, numeric=True)
        with self.assertRaises(OverflowError):
            Operator.is_not_contained_by("V", [1 << 63], numeric=True)
        with self.assertRaises(OverflowError):
            Operator.is_not_contained_by("V", [-(1 << 63) - 1], numeric=True)
        with self.assertRaises(ValueError):
            Operator.is_not_contained_by("V", numeric=True)
        with self.assertRaises(ValueError):
            Operator.is_not_contained_by("V", [1], set_id="$s", numeric=True)
        with self.assertRaises(TypeError):
            Operator.is_not_contained_by("V", [1], numeric="yes")

    def test_grouped_operations_require_string_columns(self):
        ints = pa.table({"N": pa.array([1, 2], type=pa.int64())})
        with self.assertRaises(ValueError):
            Operations.grouped_record_count(ints, group="N")
        table = text_table({"G": ["a"]}).append_column(
            "N", pa.array([1], type=pa.int64())
        )
        self.assertEqual(
            Operations.grouped_record_count(table, group="G", name="N"),
            {"a": 1},
        )


class MinusTest(unittest.TestCase):
    def test_minus_first_occurrence_difference(self):
        self.assertEqual(
            Operations.minus(
                ["EGBLIND", "EGCTMON", "EGBLIND", "EGRDMETH"],
                ["EGCTMON", "EGRDMETH"],
            ),
            ["EGBLIND"],
        )
        self.assertEqual(Operations.minus(["", "a", "a"], []), ["", "a"])
        self.assertEqual(Operations.minus([], ["x"]), [])

    def test_minus_argument_types(self):
        with self.assertRaises(TypeError):
            Operations.minus("EGBLIND", [])
        with self.assertRaises(TypeError):
            Operations.minus(["A"], "A")
        with self.assertRaises(TypeError):
            Operations.minus(["A", 1], [])
        with self.assertRaises(TypeError):
            Operations.minus(None, [])


class IntersectTest(unittest.TestCase):
    LEFT = ["beta", None, "ALPHA", "alpha", ""]
    RIGHT = ["ALPHA", "BETA", None, ""]

    def test_intersect_is_case_sensitive_by_default(self):
        self.assertEqual(
            Operations.intersect(self.LEFT, self.RIGHT),
            ["ALPHA", ""],
        )

    def test_intersect_case_insensitive_reports_the_right_fold(self):
        self.assertEqual(
            Operations.intersect(self.LEFT, self.RIGHT, case_sensitive=False),
            ["BETA", "ALPHA", ""],
        )

    def test_intersect_empty_right_and_consumed_matches(self):
        self.assertEqual(Operations.intersect(["a", "a"], []), [])
        self.assertEqual(Operations.intersect(["a", "a"], ["a"]), ["a"])

    def test_intersect_argument_types(self):
        with self.assertRaises(TypeError):
            Operations.intersect("beta", [])
        with self.assertRaises(TypeError):
            Operations.intersect([], "ALPHA")
        with self.assertRaises(TypeError):
            Operations.intersect(["a", 1], [])
        with self.assertRaises(TypeError):
            Operations.intersect(["a"], [], case_sensitive="yes")


class GetCountriesTest(unittest.TestCase):
    def test_named_lists(self):
        iso = Operations.get_countries(codelist="ISO 3166")
        self.assertIn("KOR", iso)
        self.assertIn("USA", iso)
        self.assertNotIn("AX2", iso)
        self.assertEqual(iso, sorted(iso))

        genc = Operations.get_countries(codelist="GENC")
        self.assertIn("AX2", genc)
        self.assertIn("USA", genc)
        self.assertNotIn("KOR", genc)

    def test_default_and_unknown_select_combined(self):
        for codelist in (None, "anything else"):
            combined = Operations.get_countries(codelist=codelist)
            for code in ("AX2", "KOR", "USA"):
                self.assertIn(code, combined)

    def test_codelist_argument_type(self):
        with self.assertRaises(TypeError):
            Operations.get_countries(codelist=3166)


class DistinctEmptyFilterTest(unittest.TestCase):
    def test_distinct_empty_string_filter_never_matches_null(self):
        table = text_table(
            {"TAG": ["a", "b", "c"], "F": ["", None, "x"]}
        )
        self.assertEqual(
            Operations.distinct(table, name="TAG", filter={"F": ""}),
            ["a"],
        )

    def test_record_count_still_rejects_empty_filter(self):
        table = text_table({"F": [""]})
        with self.assertRaises(ValueError):
            Operations.record_count(table, filter={"F": ""})


if __name__ == "__main__":
    unittest.main()

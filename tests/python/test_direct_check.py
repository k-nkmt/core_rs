import unittest
from decimal import Decimal

import pyarrow as pa

from core_rs import BooleanLogic, Operations, Operator, Plan, Rule, evaluate_rule


def _tags(plan: Plan, table: pa.Table) -> list[str]:
    result = plan.collect(table)
    assert isinstance(result, pa.ChunkedArray)
    assert result.type == pa.string()
    return result.to_pylist()


class TestDirectCheck(unittest.TestCase):
    def setUp(self):
        self.age = pa.Table.from_batches(
            [
                pa.record_batch([pa.array([-1, 0])], names=["AGE"]),
                pa.record_batch([pa.array([], type=pa.int64())], names=["AGE"]),
                pa.record_batch([pa.array([1, None], type=pa.int64())], names=["AGE"]),
            ]
        )
        self.idvar = pa.table(
            {
                "IDVAR": ["VISIT", "VISITNUM", None],
                "VISIT": ["SCREENING", "VISITNUM", None],
            }
        )

    def test_ordering_against_int64_literal(self):
        cases = [
            (Operator.greater_than, ["pass", "pass", "fail", "pass"]),
            (Operator.greater_than_or_equal_to, ["pass", "fail", "fail", "pass"]),
            (Operator.less_than, ["fail", "pass", "pass", "pass"]),
            (Operator.less_than_or_equal_to, ["fail", "fail", "pass", "pass"]),
        ]
        for factory, expected in cases:
            with self.subTest(factory=factory.__name__):
                plan = factory("AGE", value=pa.scalar(0, type=pa.int64()))
                self.assertEqual(_tags(plan, self.age), expected)


    def test_zero_equality_float32_and_decimal128(self):
        float_table = pa.table(
            {"X": pa.array([0.0, -0.0, float("nan"), None], type=pa.float32())}
        )
        float_plan = Operator.equal_to(
            "X", value=pa.scalar(0.0, type=pa.float32())
        )
        self.assertEqual(
            _tags(float_plan, float_table), ["fail", "fail", "pass", "pass"]
        )

        decimal_type = pa.decimal128(3, 2)
        decimal_table = pa.table(
            {
                "X": pa.array(
                    [Decimal("0.00"), Decimal("1.00"), None], type=decimal_type
                )
            }
        )
        decimal_plan = Operator.equal_to(
            "X", value=pa.scalar(Decimal("0.0"), type=pa.decimal128(2, 1))
        )
        self.assertEqual(_tags(decimal_plan, decimal_table), ["fail", "pass", "pass"])

    def test_decimal128_float_is_incompatible_without_conversion(self):
        decimal_type = pa.decimal128(3, 2)
        table = pa.table({"X": pa.array([Decimal("1.00")], type=decimal_type)})
        plan = Operator.equal_to("X", value=pa.scalar(1.0, type=pa.float64()))
        with self.assertRaises(ValueError):
            plan.collect(table)
        empty = pa.table({"X": pa.array([], type=decimal_type)})
        with self.assertRaises(ValueError):
            plan.collect(empty)

    def test_numeric_whole_table_and_regex_types(self):
        decimal_type = pa.decimal128(38, 18)
        batches = [
            pa.record_batch(
                [
                    pa.array([0.1, float("nan")], type=pa.float32()),
                    pa.array([Decimal("1.00"), None], type=decimal_type),
                ],
                names=["F", "D"],
            ),
            pa.record_batch(
                [
                    pa.array([0.1, 0.0, -0.0], type=pa.float32()),
                    pa.array(
                        [Decimal("1.00"), Decimal("0"), Decimal("0")],
                        type=decimal_type,
                    ),
                ],
                names=["F", "D"],
            ),
        ]
        table = pa.Table.from_batches(batches)
        plan = Operator.is_not_unique_set("F", keys=["D"])
        self.assertEqual(
            _tags(plan, table), ["fail", "pass", "fail", "fail", "fail"]
        )

        regex_table = pa.table(
            {
                "D": pa.array(
                    [Decimal("1.000000000000000000"), Decimal("1.5"), None],
                    type=decimal_type,
                )
            }
        )
        regex_plan = Operator.not_matches_regex("D", r"^(-?[1-9]\d*|0)$")
        self.assertEqual(_tags(regex_plan, regex_table), ["pass", "fail", "pass"])

    def test_strict_decimal_sequence_direct(self):
        decimal_type = pa.decimal128(38, 18)
        table = pa.table(
            {
                "USUBJID": ["S1", "S1", "S1"],
                "SESEQ": pa.array(
                    [Decimal("1"), Decimal("3"), Decimal("3")], type=decimal_type
                ),
                "DTC": ["2024-01-01", "2024-01-02", "2024-01-03"],
            }
        )
        plan = Operator.target_is_not_sorted_by(
            "SESEQ",
            within="USUBJID",
            value=[{"name": "DTC", "sort_order": "asc"}],
            strict_incremental_ordering=True,
        )
        self.assertEqual(_tags(plan, table), ["pass", "fail", "pass"])

    def test_literal_and_column_operands(self):
        literal_eq = Operator.equal_to("IDVAR", value=pa.scalar("VISIT"))
        column_eq = Operator.equal_to("IDVAR", column="VISIT")
        column_neq = Operator.not_equal_to("IDVAR", column="VISIT")
        self.assertEqual(_tags(literal_eq, self.idvar), ["fail", "pass", "pass"])
        self.assertEqual(_tags(column_eq, self.idvar), ["pass", "fail", "pass"])
        self.assertEqual(_tags(column_neq, self.idvar), ["fail", "pass", "pass"])

    def test_boolean_composition_reuses_plans(self):
        a = Operator.equal_to("IDVAR", value=pa.scalar("VISIT"))
        b = Operator.equal_to("IDVAR", column="VISIT")
        self.assertEqual(
            _tags(BooleanLogic.all([a, b]), self.idvar),
            ["pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(BooleanLogic.any([a, b]), self.idvar),
            ["fail", "fail", "pass"],
        )
        self.assertEqual(
            _tags(BooleanLogic.not_(a), self.idvar),
            ["pass", "fail", "fail"],
        )
        self.assertEqual(
            _tags(
                BooleanLogic.all([BooleanLogic.any([a, b]), BooleanLogic.not_(a)]),
                self.idvar,
            ),
            ["pass", "fail", "pass"],
        )

    def test_typed_null_literal(self):
        table = pa.table({"TXT": pa.array(["A", None], type=pa.string())})
        plan = Operator.not_equal_to("TXT", value=pa.scalar(None, type=pa.string()))
        self.assertEqual(_tags(plan, table), ["fail", "pass"])

    def test_empty_table(self):
        table = pa.table({"AGE": pa.array([], type=pa.int64())})
        plan = Operator.greater_than("AGE", value=pa.scalar(0, type=pa.int64()))
        result = plan.collect(table)
        self.assertIsInstance(result, pa.ChunkedArray)
        self.assertEqual(result.type, pa.string())
        self.assertEqual(len(result), 0)

    def test_collect_errors(self):
        # An absent column is not an error: the rows skip.
        plan = Operator.equal_to("IDVAR", value=pa.scalar("VISIT"))
        self.assertEqual(_tags(plan, pa.table({"OTHER": ["x"]})), ["skip"])
        incompatible = Operator.greater_than("IDVAR", value=pa.scalar(True))
        with self.assertRaises(ValueError):
            incompatible.collect(self.idvar)
        with self.assertRaises(TypeError):
            plan.collect(42)

    def test_operand_errors(self):
        with self.assertRaises(ValueError):
            Operator.equal_to("IDVAR")
        with self.assertRaises(ValueError):
            Operator.equal_to(
                "IDVAR", column="VISIT", value=pa.scalar("x")
            )
        with self.assertRaises(TypeError):
            Operator.equal_to("IDVAR", column=1)
        with self.assertRaises(TypeError):
            Operator.equal_to("IDVAR", value="VISIT")
        with self.assertRaises(TypeError):
            Operator.equal_to(1, value=pa.scalar(1))

    def test_regex_construction_errors(self):
        for factory in (
            lambda: Operator.prefix_matches_regex("TXT", "AB", 0),
            lambda: Operator.prefix_matches_regex("TXT", "AB", -1),
            lambda: Operator.suffix_matches_regex("TXT", "AB", 0),
            lambda: Operator.not_prefix_matches_regex_case_insensitive(
                "TXT", "AB", -2
            ),
            lambda: Operator.prefix_matches_regex_case_insensitive("TXT", "AB", 0),
            lambda: Operator.suffix_matches_regex_case_insensitive(
                "TXT", "AB", -1
            ),
            lambda: Operator.not_suffix_matches_regex_case_insensitive(
                "TXT", "AB", 0
            ),
            lambda: Operator.not_matches_regex_case_insensitive("TXT", "("),
            lambda: Operator.matches_regex("TXT", "("),
            lambda: Operator.matches_regex("TXT", "(?x)a b"),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(ValueError):
                    factory()
        with self.assertRaises(TypeError):
            Operator.matches_regex("TXT", 1)
        with self.assertRaisesRegex(TypeError, "width"):
            Operator.prefix_matches_regex("TXT", "AB", True)

    def test_membership_construction_errors(self):
        for values in ("Ab", b"Ab", 42):
            with self.subTest(values=values):
                with self.assertRaises(TypeError):
                    Operator.is_contained_by("ARM", values)
        with self.assertRaises(TypeError):
            Operator.is_contained_by("ARM", ["Ab", 1])

    def test_membership_empty_list(self):
        table = pa.table({"ARM": pa.array(["A", None], type=pa.string())})
        self.assertEqual(
            _tags(Operator.is_contained_by("ARM", []), table),
            ["pass", "pass"],
        )
        self.assertEqual(
            _tags(Operator.is_not_contained_by("ARM", []), table),
            ["fail", "fail"],
        )

    def test_suffix_equal_to(self):
        table = pa.table(
            {
                "AEDUR": ["AEDUR", "aedur", "DUR", "UR", "", None],
                "SUFFIX": ["dur", "DUR", "dur", "DUR", "DUR", "DUR"],
            }
        )
        literal = Operator.suffix_equal_to("AEDUR", 3, value="dUr")
        self.assertEqual(
            _tags(literal, table),
            ["fail", "fail", "fail", "pass", "pass", "pass"],
        )
        column = Operator.suffix_equal_to("AEDUR", 3, column="SUFFIX")
        self.assertEqual(
            _tags(column, table),
            ["fail", "fail", "fail", "pass", "pass", "pass"],
        )
        with self.assertRaises(ValueError):
            Operator.suffix_equal_to("AEDUR", 0, value="DUR")

    def test_ordering_type_insensitive(self):
        table = pa.table({"A": ["10", "2", "bad", "", None], "B": ["2", "10", "5", "5", "5"]})
        self.assertEqual(
            _tags(Operator.less_than("A", column="B", type_insensitive=True), table),
            ["fail", "pass", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(Operator.less_than("A", column="B", type_insensitive="numeric"), table),
            ["pass", "fail", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.greater_than_or_equal_to("A", column="B", type_insensitive="numeric"),
                table,
            ),
            ["fail", "pass", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(Operator.greater_than("A", column="B", type_insensitive=True), table),
            ["pass", "fail", "fail", "pass", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.less_than_or_equal_to(
                    "A", value=pa.scalar("1.0"), type_insensitive="numeric"
                ),
                table,
            ),
            ["pass", "pass", "pass", "pass", "pass"],
        )
        with self.assertRaises(TypeError):
            Operator.less_than("A", column="B", type_insensitive=1)

    def test_ordering_type_insensitive_yaml_matches_programmatic_rule(self):
        table = pa.table({"A": ["10", "2", "bad"], "B": ["2", "10", "5"]})
        yaml = """Rule Type: Record Data
Sensitivity: Record
Outcome: {Message: ordering mismatch}
Check:
  all:
    - {name: A, operator: less_than, value: B, type_insensitive: numeric}
"""
        yaml_result = evaluate_rule(yaml, [table], format="custom")
        built = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.less_than("A", column="B", type_insensitive="numeric")]
            ),
            message="ordering mismatch",
            sensitivity="record",
        )
        built_result = built.evaluate([table])
        self.assertEqual(yaml_result.to_dict(), built_result.to_dict())
        (report,) = yaml_result.reports
        self.assertEqual([finding.row_number for finding in report.findings], [2])

    def test_string_part_type_insensitive(self):
        table = pa.table({"V": ["01", "1", "bad", "bad", "", None, "2"]})
        self.assertEqual(
            _tags(
                Operator.equals_string_part(
                    "V", "V([0-9.]+)", value="V1.0", type_insensitive="numeric"
                ),
                table,
            ),
            ["fail", "fail", "pass", "pass", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.does_not_equal_string_part(
                    "V", "V([0-9.]+)", value="V1.0", type_insensitive="numeric"
                ),
                table,
            ),
            ["pass", "pass", "fail", "fail", "pass", "pass", "fail"],
        )
        # Text conversion is verbatim: `01` and `1` differ from `1.0`.
        self.assertEqual(
            _tags(
                Operator.equals_string_part(
                    "V", "V([0-9.]+)", value="V1.0", type_insensitive=True
                ),
                table,
            ),
            ["pass", "pass", "pass", "pass", "pass", "pass", "pass"],
        )
        # Two unparseable texts are equal under the numeric cast.
        self.assertEqual(
            _tags(
                Operator.equals_string_part(
                    "V", "V(.*)", value="Vxyz", type_insensitive="numeric"
                ),
                table,
            ),
            ["pass", "pass", "fail", "fail", "pass", "pass", "pass"],
        )
        with self.assertRaises(TypeError):
            Operator.equals_string_part("V", "V(1)", value="V1", type_insensitive=1)

    def test_string_part_type_insensitive_numeric_columns(self):
        table = pa.table(
            {
                "CODE": pa.array([42, 43, None], type=pa.int64()),
                "LABEL": ["ID-42", "ID-42", "ID-42"],
            }
        )
        self.assertEqual(
            _tags(
                Operator.equals_string_part(
                    "CODE", "ID-(\\d+)", column="LABEL", type_insensitive=True
                ),
                table,
            ),
            ["fail", "pass", "pass"],
        )

    def test_string_part_type_insensitive_yaml_matches_programmatic_rule(self):
        table = pa.table({"V": ["01", "1", "2"]})
        yaml = """Rule Type: Record Data
Sensitivity: Record
Outcome: {Message: part mismatch}
Check:
  all:
    - {name: V, operator: equals_string_part, value: V1.0, regex: "V([0-9.]+)", type_insensitive: numeric}
"""
        yaml_result = evaluate_rule(yaml, [table], format="custom")
        built = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.equals_string_part(
                        "V", "V([0-9.]+)", value="V1.0", type_insensitive="numeric"
                    )
                ]
            ),
            message="part mismatch",
            sensitivity="record",
        )
        built_result = built.evaluate([table])
        self.assertEqual(yaml_result.to_dict(), built_result.to_dict())
        (report,) = yaml_result.reports
        self.assertEqual([finding.row_number for finding in report.findings], [1, 2])

    def test_is_title_case(self):
        table = pa.table(
            {
                "TERM": [
                    "Adverse Event",
                    "Adverse event",
                    "Date of Birth",
                    "Date Of Birth",
                    "Study: The Overview",
                    "Look In",
                    "Look in",
                    "ECG Result",
                    "Visit A Day",
                    "A Day",
                    "Up-to-Date",
                    "(Adverse Event)",
                    "Patient's Visit",
                    "123",
                    "",
                    None,
                ]
            }
        )
        self.assertEqual(
            _tags(Operator.is_title_case("TERM"), table),
            [
                "fail", "pass", "fail", "pass", "fail", "fail", "pass", "fail",
                "pass", "fail", "fail", "fail", "fail", "pass", "pass", "pass",
            ],
        )
        self.assertEqual(
            _tags(Operator.is_not_title_case("TERM"), table),
            [
                "pass", "fail", "pass", "fail", "pass", "pass", "fail", "pass",
                "fail", "pass", "pass", "pass", "pass", "pass", "pass", "pass",
            ],
        )

    def test_title_case_yaml_matches_programmatic_rule(self):
        table = pa.table({"TERM": ["Date of Birth", "Date Of Birth", "", None]})
        yaml = """Rule Type: Record Data
Sensitivity: Record
Outcome: {Message: title mismatch}
Check:
  all:
    - {name: TERM, operator: is_title_case}
"""
        yaml_result = evaluate_rule(yaml, [table], format="custom")
        built = Rule.record_data(
            check=BooleanLogic.all([Operator.is_title_case("TERM")]),
            message="title mismatch",
            sensitivity="record",
        )
        built_result = built.evaluate([table])
        self.assertEqual(yaml_result.to_dict(), built_result.to_dict())
        (report,) = yaml_result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual([finding.row_number for finding in report.findings], [1])

    def test_title_case_yaml_definition_errors(self):
        table = pa.table({"TERM": ["X"]})
        for leaf in (
            "{name: TERM, operator: is_title_case, value: x}",
            "{name: TERM, operator: is_title_case, separator: '/'}",
            "{name: TERM, operator: is_not_title_case, value_is_literal: true}",
        ):
            yaml = (
                "Rule Type: Record Data\nSensitivity: Record\n"
                "Outcome: {Message: m}\nCheck:\n  all:\n    - " + leaf + "\n"
            )
            with self.subTest(leaf=leaf):
                result = evaluate_rule(yaml, [table], format="custom")
                self.assertEqual(result.status, "error")
                self.assertEqual(result.diagnostic.code, "invalid_definition")

    def test_split_parts_have_equal_length(self):
        table = pa.table(
            {
                "CODE": [
                    "ab/cd",
                    "ab/c",
                    "ab/cd/ef",
                    "ab/cd/e",
                    "plain",
                    "/abc",
                    "/",
                    "",
                    None,
                    "あい/うえ",
                    "あい/x",
                ]
            }
        )
        self.assertEqual(
            _tags(Operator.split_parts_have_equal_length("CODE"), table),
            [
                "fail", "pass", "fail", "pass", "pass", "pass",
                "fail", "pass", "pass", "fail", "pass",
            ],
        )
        self.assertEqual(
            _tags(Operator.split_parts_have_unequal_length("CODE"), table),
            [
                "pass", "fail", "pass", "fail", "pass", "fail",
                "pass", "pass", "pass", "pass", "fail",
            ],
        )

    def test_split_parts_custom_separator(self):
        table = pa.table({"CODE": ["aa--bb", "aa--b", "aa/bb", "--"]})
        self.assertEqual(
            _tags(Operator.split_parts_have_equal_length("CODE", "--"), table),
            ["fail", "pass", "pass", "fail"],
        )
        self.assertEqual(
            _tags(Operator.split_parts_have_unequal_length("CODE", "--"), table),
            ["pass", "fail", "pass", "pass"],
        )

    def test_split_parts_argument_shapes(self):
        for factory in (
            lambda: Operator.split_parts_have_equal_length("CODE", 1),
            lambda: Operator.split_parts_have_equal_length("CODE", None),
            lambda: Operator.split_parts_have_unequal_length("CODE", 1.5),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(TypeError):
                    factory()
        for factory in (
            lambda: Operator.split_parts_have_equal_length("CODE", ""),
            lambda: Operator.split_parts_have_unequal_length("CODE", ""),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(ValueError):
                    factory()

    def test_split_parts_yaml_matches_programmatic_rule(self):
        table = pa.table({"CODE": ["ab--cd", "ab--c", "plain", "", None]})
        yaml = """Rule Type: Record Data
Sensitivity: Record
Outcome: {Message: split mismatch}
Check:
  all:
    - {name: CODE, operator: split_parts_have_equal_length, separator: "--"}
"""
        yaml_result = evaluate_rule(yaml, [table], format="custom")
        built = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.split_parts_have_equal_length("CODE", "--")]
            ),
            message="split mismatch",
            sensitivity="record",
        )
        built_result = built.evaluate([table])
        self.assertEqual(yaml_result.to_dict(), built_result.to_dict())
        (report,) = yaml_result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual([finding.row_number for finding in report.findings], [1])

    def test_split_parts_yaml_definition_errors(self):
        table = pa.table({"CODE": ["ab/cd"]})
        for leaf in (
            "{name: CODE, operator: split_parts_have_equal_length, separator: ''}",
            "{name: CODE, operator: split_parts_have_equal_length, separator: 5}",
            "{name: CODE, operator: split_parts_have_equal_length, value: x}",
        ):
            yaml = (
                "Rule Type: Record Data\nSensitivity: Record\n"
                "Outcome: {Message: m}\nCheck:\n  all:\n    - " + leaf + "\n"
            )
            with self.subTest(leaf=leaf):
                result = evaluate_rule(yaml, [table], format="custom")
                self.assertEqual(result.status, "error")
                self.assertEqual(result.diagnostic.code, "invalid_definition")

    def test_string_operand_shapes(self):
        for factory in (
            lambda: Operator.equal_to_case_insensitive("TXT"),
            lambda: Operator.equal_to_case_insensitive(
                "TXT", column="B", value="x"
            ),
            lambda: Operator.has_not_equal_length("TXT"),
            lambda: Operator.has_not_equal_length("TXT", column="B", value=2),
            lambda: Operator.has_equal_length("TXT"),
            lambda: Operator.has_equal_length("TXT", column="B", value=2),
            lambda: Operator.prefix_equal_to("TXT", 2),
            lambda: Operator.prefix_equal_to("TXT", 2, column="B", value="AP"),
            lambda: Operator.suffix_not_equal_to("TXT", 2),
            lambda: Operator.suffix_not_equal_to(
                "TXT", 2, column="B", value="AP"
            ),
            lambda: Operator.equals_string_part("TXT", "a"),
            lambda: Operator.equals_string_part(
                "TXT", "a", column="B", value="x"
            ),
            lambda: Operator.contains_case_insensitive("TXT"),
            lambda: Operator.contains_case_insensitive(
                "TXT", column="B", value="x"
            ),
            lambda: Operator.does_not_contain_case_insensitive("TXT"),
            lambda: Operator.does_not_contain_case_insensitive(
                "TXT", column="B", value="x"
            ),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(ValueError):
                    factory()
        for factory in (
            lambda: Operator.equal_to_case_insensitive("TXT", column=1),
            lambda: Operator.equal_to_case_insensitive("TXT", value=1),
            lambda: Operator.starts_with("TXT", 1),
            lambda: Operator.longer_than("TXT", "1"),
            lambda: Operator.longer_than("TXT", True),
            lambda: Operator.has_not_equal_length("TXT", value="2"),
            lambda: Operator.has_equal_length("TXT", value="2"),
            lambda: Operator.longer_than_or_equal_to("TXT", "1"),
            lambda: Operator.longer_than_or_equal_to("TXT", True),
            lambda: Operator.equals_string_part("TXT", 1, value="x"),
            lambda: Operator.equals_string_part("TXT", "a", value=1),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(TypeError):
                    factory()

    def test_string_threshold_ranges(self):
        for factory in (
            lambda: Operator.longer_than("TXT", -1),
            lambda: Operator.shorter_than("TXT", -2),
            lambda: Operator.shorter_than_or_equal_to("TXT", -1),
            lambda: Operator.has_not_equal_length("TXT", value=-1),
            lambda: Operator.has_not_equal_length("TXT", value=2**64),
            lambda: Operator.longer_than("TXT", 1 << 200),
            lambda: Operator.shorter_than("TXT", -(1 << 200)),
            lambda: Operator.has_not_equal_length("TXT", value=1 << 200),
            lambda: Operator.prefix_not_equal_to("TXT", 0, value="AP"),
            lambda: Operator.prefix_not_equal_to("TXT", -2, value="AP"),
            lambda: Operator.prefix_not_equal_to(
                "TXT", 1 << 200, value="AP"
            ),
            lambda: Operator.does_not_equal_string_part(
                "TXT", "[", value="x"
            ),
            lambda: Operator.does_not_equal_string_part(
                "TXT", "(?x)a", value="x"
            ),
            lambda: Operator.longer_than_or_equal_to("TXT", -1),
            lambda: Operator.longer_than_or_equal_to("TXT", 1 << 200),
            lambda: Operator.has_equal_length("TXT", value=-1),
            lambda: Operator.has_equal_length("TXT", value=2**64),
            lambda: Operator.prefix_equal_to("TXT", 0, value="AP"),
            lambda: Operator.suffix_not_equal_to("TXT", 0, value="AP"),
            lambda: Operator.suffix_not_equal_to("TXT", -2, value="AP"),
            lambda: Operator.equals_string_part("TXT", "[", value="x"),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(ValueError):
                    factory()

    def test_string_part_argument_shapes(self):
        for factory in (
            lambda: Operator.prefix_not_equal_to("TXT", 2),
            lambda: Operator.prefix_not_equal_to(
                "TXT", 2, column="B", value="AP"
            ),
            lambda: Operator.does_not_equal_string_part("TXT", "a"),
            lambda: Operator.does_not_equal_string_part(
                "TXT", "a", column="B", value="x"
            ),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(ValueError):
                    factory()
        for factory in (
            lambda: Operator.prefix_not_equal_to("TXT", "2", value="AP"),
            lambda: Operator.prefix_not_equal_to("TXT", True, value="AP"),
            lambda: Operator.prefix_not_equal_to("TXT", 2, column=1),
            lambda: Operator.prefix_not_equal_to("TXT", 2, value=1),
            lambda: Operator.does_not_equal_string_part(
                "TXT", 1, value="x"
            ),
            lambda: Operator.does_not_equal_string_part(
                "TXT", None, value="x"
            ),
            lambda: Operator.does_not_equal_string_part(
                "TXT", "a", column=1
            ),
            lambda: Operator.does_not_equal_string_part("TXT", "a", value=1),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(TypeError):
                    factory()

    def test_affix_membership_argument_shapes(self):
        for factory in (
            lambda: Operator.prefix_is_not_contained_by("TXT", "2", ["AP"]),
            lambda: Operator.prefix_is_not_contained_by("TXT", True, ["AP"]),
            lambda: Operator.suffix_is_not_contained_by("TXT", 2, [1]),
            lambda: Operator.prefix_is_not_contained_by("TXT", 2, set_id=5),
            lambda: Operator.prefix_is_contained_by("TXT", "2", ["AP"]),
            lambda: Operator.suffix_is_contained_by("TXT", 2, [1]),
            lambda: Operator.prefix_is_contained_by_case_insensitive(
                "TXT", 2, set_id=5
            ),
            lambda: Operator.suffix_is_contained_by_case_insensitive(
                "TXT", True, ["DM"]
            ),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(TypeError):
                    factory()
        for factory in (
            lambda: Operator.prefix_is_not_contained_by("TXT", 0, ["AP"]),
            lambda: Operator.suffix_is_not_contained_by_case_insensitive(
                "TXT", -1, ["DM"]
            ),
            lambda: Operator.prefix_is_contained_by("TXT", 0, ["AP"]),
            lambda: Operator.prefix_is_contained_by_case_insensitive(
                "TXT", -1, ["AP"]
            ),
            lambda: Operator.suffix_is_contained_by("TXT", 0, ["DM"]),
            lambda: Operator.suffix_is_contained_by_case_insensitive(
                "TXT", -1, ["DM"]
            ),
            lambda: Operator.prefix_is_not_contained_by("TXT", 2),
            lambda: Operator.prefix_is_not_contained_by(
                "TXT", 2, ["AP"], set_id="$s"
            ),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(ValueError):
                    factory()

    def test_date_argument_shapes(self):
        for factory in (
            lambda: Operator.date_equal_to("D"),
            lambda: Operator.date_equal_to("D", column="B", value="2020"),
            lambda: Operator.date_equal_to("D", value="not a date"),
            lambda: Operator.date_equal_to(
                "D", column="B", date_component="century"
            ),
            lambda: Operator.date_less_than("D", value=""),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(ValueError):
                    factory()
        for factory in (
            lambda: Operator.date_equal_to("D", column=1),
            lambda: Operator.date_equal_to("D", value=1),
            lambda: Operator.date_equal_to("D", column="B", date_component=1),
            lambda: Operator.invalid_duration("D", negative=1),
            lambda: Operator.invalid_duration("D", negative="true"),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(TypeError):
                    factory()

    def test_date_operators_evaluate(self):
        table = pa.table(
            {
                "AESTDTC": pa.array(
                    ["2023-02-25", "2023-02", None], type=pa.string()
                ),
            }
        )
        self.assertEqual(
            _tags(
                Operator.date_equal_to("AESTDTC", value="2023-02-25"),
                table,
            ),
            ["fail", "fail", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.date_not_equal_to("AESTDTC", value="2023-02-25"),
                table,
            ),
            ["pass", "pass", "fail"],
        )
        self.assertEqual(
            _tags(
                Operator.date_greater_than_or_equal_to(
                    "AESTDTC", value="2023-02-25"
                ),
                table,
            ),
            ["fail", "fail", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.date_less_than("AESTDTC", value="2023-04"),
                table,
            ),
            ["fail", "fail", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.date_less_than_or_equal_to(
                    "AESTDTC", value="2023-02"
                ),
                table,
            ),
            ["fail", "fail", "pass"],
        )

    def test_string_operators_evaluate(self):
        table = pa.table(
            {
                "TXT": pa.array(
                    ["é😀", "ab", "", None], type=pa.string()
                ),
                "OTHER": pa.array(
                    ["É😀", "abc", "x", "y"], type=pa.string()
                ),
            }
        )
        self.assertEqual(
            _tags(Operator.longer_than("TXT", 1), table),
            ["fail", "fail", "pass", "pass"],
        )
        self.assertEqual(
            _tags(Operator.longer_than("TXT", 2), table),
            ["pass", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.equal_to_case_insensitive("TXT", column="OTHER"),
                table,
            ),
            ["fail", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.has_not_equal_length("TXT", column="OTHER"), table
            ),
            ["pass", "fail", "pass", "pass"],
        )
        self.assertEqual(
            _tags(Operator.longer_than_or_equal_to("TXT", 2), table),
            ["fail", "fail", "pass", "pass"],
        )
        self.assertEqual(
            _tags(Operator.has_equal_length("TXT", value=2), table),
            ["fail", "fail", "pass", "pass"],
        )
        self.assertEqual(
            _tags(Operator.has_equal_length("TXT", column="OTHER"), table),
            ["fail", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(Operator.prefix_equal_to("TXT", 1, value="É"), table),
            ["fail", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(Operator.suffix_not_equal_to("TXT", 1, value="B"), table),
            ["fail", "pass", "fail", "fail"],
        )
        self.assertEqual(
            _tags(Operator.equals_string_part("TXT", "^(.+)", value="ab"), table),
            ["pass", "fail", "pass", "pass"],
        )
        self.assertEqual(
            _tags(Operator.contains_case_insensitive("TXT", value="É"), table),
            ["fail", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.does_not_contain_case_insensitive("TXT", value="É"),
                table,
            ),
            ["pass", "fail", "fail", "fail"],
        )

    def test_enumerated_argument_shapes(self):
        for factory in (
            lambda: Operator.not_in_enumerated_columns("RACE", None),
            lambda: Operator.not_in_enumerated_columns("RACE", 1),
            lambda: Operator.not_in_enumerated_columns("RACE"),
            lambda: Operator.not_in_enumerated_columns(1, "X"),
            lambda: Operator.inconsistent_enumerated_columns("TSVAL", "x"),
            lambda: Operator.inconsistent_enumerated_columns(1),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(TypeError):
                    factory()

    def test_enumerated_operators_evaluate(self):
        table = pa.table(
            {
                "TSVAL": ["a", None, "b"],
                "TSVAL1": [None, "c", None],
                "TSVALNF": ["z", "z", "z"],
            }
        )
        self.assertEqual(
            _tags(Operator.inconsistent_enumerated_columns("TSVAL"), table),
            ["pass", "fail", "pass"],
        )
        race = pa.table(
            {
                "RACE": ["MULTIPLE", "MULTIPLE", None],
                "RACE1": ["BLACK OR AFRICAN AMERICAN", "WHITE", None],
            }
        )
        self.assertEqual(
            _tags(
                Operator.not_in_enumerated_columns(
                    "RACE", "BLACK OR AFRICAN AMERICAN"
                ),
                race,
            ),
            ["pass", "fail", "fail"],
        )

    def test_table_argument_shapes(self):
        for factory in (
            lambda: Operator.is_not_unique_relationship("ARM", []),
            lambda: Operator.is_unique_relationship("ARM", []),
            lambda: Operator.shares_at_least_one_element_with("A"),
            lambda: Operator.shares_at_least_one_element_with(
                "A", values=["x"], column="B"
            ),
            lambda: Operator.shares_exactly_one_element_with("A"),
            lambda: Operator.is_ordered_subset_of("A"),
            lambda: Operator.is_inconsistent_across_dataset("V", []),
            lambda: Operator.is_inconsistent_across_dataset(
                "V", ["G"], where_populated_columns=[]
            ),
            lambda: Operator.present_on_multiple_rows_within("A", "G", 0),
            lambda: Operator.present_on_multiple_rows_within("A", "G", -1),
            lambda: Operator.not_present_on_multiple_rows_within(
                "A", "G", 1 << 200
            ),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(ValueError):
                    factory()
        for factory in (
            lambda: Operator.is_not_unique_set("A", "K"),
            lambda: Operator.is_not_unique_set("A", b"K"),
            lambda: Operator.is_not_unique_set("A", ["K", 1]),
            lambda: Operator.is_not_unique_set("A", {"K": "v"}),
            lambda: Operator.is_not_unique_set("A", {"K"}),
            lambda: Operator.is_not_unique_relationship("A", "K"),
            lambda: Operator.is_not_unique_relationship("A", {"K": "v"}),
            lambda: Operator.is_inconsistent_across_dataset("A", "K"),
            lambda: Operator.is_inconsistent_across_dataset(
                "A", ["K"], where_populated=1
            ),
            lambda: Operator.is_inconsistent_across_dataset(
                "A", ["K"], where_populated_columns="C"
            ),
            lambda: Operator.present_on_multiple_rows_within("A", "G", True),
            lambda: Operator.present_on_multiple_rows_within("A", 1, 1),
            lambda: Operator.has_same_values(1),
            lambda: Operator.has_different_values(1),
            lambda: Operator.is_unique_set("A", "K"),
            lambda: Operator.is_unique_relationship("A", {"K": "v"}),
            lambda: Operator.contains_all("A", values="K"),
            lambda: Operator.contains_all("A", values=[1]),

            lambda: Operator.does_not_have_next_corresponding_record(
                "A", "B", "G", 1
            ),
            lambda: Operator.does_not_have_next_corresponding_record(
                "A", "B", "G"
            ),
            lambda: Operator.empty_within_except_last_row("A", "G", 1),
            lambda: Operator.empty_within_except_last_row("A", 1),
            lambda: Operator.has_next_corresponding_record("A", "B", "G", 1),
            lambda: Operator.has_next_corresponding_record("A", "B", 1, "O"),
            lambda: Operator.non_empty_within_except_last_row("A", "G", 1),
            lambda: Operator.non_empty_within_except_last_row("A", 1),
            lambda: Operator.is_ordered_by("A", order=1),
            lambda: Operator.is_not_ordered_by("A", order=1),
            lambda: Operator.target_is_sorted_by(
                "A",
                within="G",
                value=[{"name": "B", "sort_order": "asc"}],
                strict_incremental_ordering=1,
            ),
            lambda: Operator.target_is_not_sorted_by(
                "A",
                within="G",
                value=[{"name": "B", "sort_order": "asc"}],
                strict_incremental_ordering="yes",
            ),
        ):
            with self.subTest(factory=factory):
                with self.assertRaises(TypeError):
                    factory()

    def test_order_and_adjacent_complements_evaluate(self):
        # Whole-table ordering in both directions.
        descending_table = pa.table({"S": ["c", "b", "a"]})
        self.assertEqual(
            _tags(Operator.is_ordered_by("S", order="dsc"), descending_table),
            ["fail"] * 3,
        )
        self.assertEqual(
            _tags(Operator.is_not_ordered_by("S", order="dsc"), descending_table),
            ["pass"] * 3,
        )
        self.assertEqual(
            _tags(Operator.is_not_ordered_by("S", order="asc"), descending_table),
            ["fail"] * 3,
        )
        for bad in ("ascending", "", "ASC"):
            with self.subTest(order=bad):
                with self.assertRaises(ValueError):
                    Operator.is_ordered_by("S", order=bad)

        # Positive strict sorted-by polarity.
        table = pa.table(
            {
                "G": ["a", "a", "a"],
                "SEQ": pa.array([1, 2, 9], type=pa.int64()),
                "DTC": ["2024-01-01", "2024-01-02", "2024-01-03"],
            }
        )
        keys = [{"name": "DTC", "sort_order": "asc"}]
        self.assertEqual(
            _tags(
                Operator.target_is_sorted_by(
                    "SEQ", within="G", value=keys, strict_incremental_ordering=True
                ),
                table,
            ),
            ["fail", "fail", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.target_is_not_sorted_by(
                    "SEQ", within="G", value=keys, strict_incremental_ordering=True
                ),
                table,
            ),
            ["pass", "pass", "fail"],
        )

        # Non-strict mode (the default): comparator ties and target
        # gaps are consistent, a swapped pair is attributed to both
        # rows, and overlapping partial dates flag the rows they touch.
        relaxed = pa.table(
            {
                "G": ["g", "g", "g"],
                "SEQ": pa.array([1, 10, 20], type=pa.int64()),
                "DTC": ["2024-01-01", "2024-01-01", "2024-01-03"],
            }
        )
        self.assertEqual(
            _tags(
                Operator.target_is_not_sorted_by("SEQ", within="G", value=keys),
                relaxed,
            ),
            ["pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.target_is_sorted_by("SEQ", within="G", value=keys),
                relaxed,
            ),
            ["fail", "fail", "fail"],
        )
        swapped = pa.table(
            {
                "G": ["g", "g", "g"],
                "SEQ": pa.array([1, 3, 2], type=pa.int64()),
                "DTC": ["2024-01-01", "2024-01-02", "2024-01-03"],
            }
        )
        self.assertEqual(
            _tags(
                Operator.target_is_not_sorted_by("SEQ", within="G", value=keys),
                swapped,
            ),
            ["pass", "fail", "fail"],
        )
        overlapping = pa.table(
            {
                "G": ["g", "g", "g"],
                "SEQ": pa.array([1, 2, 3], type=pa.int64()),
                "DTC": ["2024-05", "2024-05-08", "2024-06-01"],
            }
        )
        self.assertEqual(
            _tags(
                Operator.target_is_not_sorted_by("SEQ", within="G", value=keys),
                overlapping,
            ),
            ["fail", "fail", "pass"],
        )

        # Adjacent positive complements share the negative forms'
        # group-final-row contract.
        events = pa.table(
            {
                "G": ["g", "g", "g"],
                "O": pa.array([1, 2, 3], type=pa.int64()),
                "N": ["b", "y", "z"],
                "V": ["x", "b", "b"],
            }
        )
        self.assertEqual(
            _tags(
                Operator.has_next_corresponding_record("N", "V", "G", "O"),
                events,
            ),
            ["fail", "pass", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.non_empty_within_except_last_row("N", "G", "O"),
                events,
            ),
            ["fail", "fail", "pass"],
        )

    def test_unique_relationship_uses_available_comparison_columns(self):
        table = pa.table({"K": ["a", "b", "c"], "V": ["x", "x", "y"]})
        relationship = Operator.is_not_unique_relationship
        self.assertEqual(_tags(relationship("K", ["MISSING", "V"]), table),
                         ["fail", "fail", "pass"])
        self.assertEqual(_tags(relationship("K", ["MISSING"]), table), ["skip"] * 3)
        self.assertEqual(_tags(relationship("MISSING", ["V"]), table), ["skip"] * 3)
        self.assertEqual(_tags(Operator.is_not_unique_set("K", ["V", "MISSING"]), table),
                         ["skip"] * 3)

        nulls = table.append_column("N", pa.nulls(3, type=pa.string()))
        self.assertEqual(_tags(relationship("K", ["N", "MISSING"]), nulls),
                         ["fail"] * 3)
        wrong_type = table.append_column("FLAG", pa.array([True, False, False]))
        with self.assertRaises(ValueError):
            _tags(relationship("K", ["MISSING", "V", "FLAG"]), wrong_type)

    def test_table_operators_evaluate(self):
        table = pa.table(
            {
                "K": ["a", "b", "a", "b"],
                "G": ["x", "x", "x", "x"],
                "V": ["p", "q", "p", "r"],
            }
        )
        self.assertEqual(
            _tags(Operator.is_not_unique_set("K", ["G"]), table),
            ["fail", "fail", "fail", "fail"],
        )
        self.assertEqual(
            _tags(
                Operator.is_not_unique_relationship("K", ["V"]), table
            ),
            ["pass", "fail", "pass", "fail"],
        )
        self.assertEqual(
            _tags(
                Operator.present_on_multiple_rows_within("K", "G"), table
            ),
            ["fail", "fail", "fail", "fail"],
        )
        self.assertEqual(
            _tags(
                Operator.present_on_multiple_rows_within("K", "G", 2),
                table,
            ),
            ["pass", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.not_present_on_multiple_rows_within("K", "G"),
                table,
            ),
            ["pass", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(Operator.has_same_values("G"), table),
            ["fail", "fail", "fail", "fail"],
        )
        self.assertEqual(
            _tags(
                Operator.is_inconsistent_across_dataset("V", ["G"]), table
            ),
            ["fail", "fail", "fail", "fail"],
        )
        cross_batch = pa.Table.from_batches(
            [
                pa.record_batch([pa.array(["a", "b"])], names=["K"]),
                pa.record_batch([pa.array(["a"])], names=["K"]),
            ]
        )
        self.assertEqual(
            _tags(Operator.is_not_unique_set("K"), cross_batch),
            ["fail", "pass", "fail"],
        )
        # An absent column is not an error: the rows skip.
        self.assertEqual(
            _tags(Operator.is_not_unique_set("NOPE"), table),
            ["skip", "skip", "skip", "skip"],
        )
        # The positive complements invert row by row / verdict by verdict.
        self.assertEqual(
            _tags(Operator.is_unique_set("V"), table),
            ["pass", "fail", "pass", "fail"],
        )
        self.assertEqual(
            _tags(Operator.is_unique_relationship("K", ["V"]), table),
            ["fail", "pass", "fail", "pass"],
        )
        self.assertEqual(
            _tags(Operator.has_different_values("G"), table),
            ["pass", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(Operator.has_different_values("V"), table),
            ["fail", "fail", "fail", "fail"],
        )
        self.assertEqual(
            _tags(Operator.contains_all("K", values=["a", "b"]), table),
            ["fail", "fail", "fail", "fail"],
        )
        self.assertEqual(
            _tags(Operator.contains_all("K", values=["a", "z"]), table),
            ["pass", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.shares_at_least_one_element_with("V", values=["p", "z"]),
                table,
            ),
            ["fail", "fail", "fail", "fail"],
        )
        self.assertEqual(
            _tags(
                Operator.shares_at_least_one_element_with("V", values=["z"]),
                table,
            ),
            ["pass", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.shares_exactly_one_element_with("V", values=["p", "z"]),
                table,
            ),
            ["fail", "fail", "fail", "fail"],
        )
        self.assertEqual(
            _tags(
                Operator.shares_exactly_one_element_with("V", values=["p", "q"]),
                table,
            ),
            ["pass", "pass", "pass", "pass"],
        )
        self.assertEqual(
            _tags(Operator.is_ordered_subset_of("V", values=["p", "q", "r"]), table),
            ["pass", "pass", "pass", "pass"],
        )
        ordered = pa.table({"S": ["a", "b", None]})
        self.assertEqual(
            _tags(Operator.is_ordered_subset_of("S", values=["a", "b", "c"]), ordered),
            ["fail", "fail", "fail"],
        )
        self.assertEqual(
            _tags(Operator.is_ordered_subset_of("S", column="S"), ordered),
            ["fail", "fail", "fail"],
        )
        reversed_table = pa.table({"S": ["b", "a"]})
        self.assertEqual(
            _tags(
                Operator.is_ordered_subset_of("S", values=["a", "b", "c"]),
                reversed_table,
            ),
            ["pass", "pass"],
        )

    def test_adjacent_operators_evaluate(self):
        table = pa.table(
            {
                "END": ["", "x", "", "z"],
                "STD": ["b1", "a1", "a3", "c1"],
                "GRP": ["g", "g", "g", "h"],
            }
        )
        self.assertEqual(
            _tags(
                Operator.does_not_have_next_corresponding_record(
                    "END", "STD", "GRP", "STD"
                ),
                table,
            ),
            ["pass", "fail", "fail", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.empty_within_except_last_row("END", "GRP", "STD"),
                table,
            ),
            ["pass", "pass", "fail", "pass"],
        )
        self.assertEqual(
            _tags(
                Operator.empty_within_except_last_row("END", "GRP"), table
            ),
            ["fail", "pass", "pass", "pass"],
        )

    def test_direct_prefix_metadata_and_missing_domain(self):
        check = Operator.exists("--OCCUR")
        plain = pa.table({"MHOCCUR": ["Y"]})
        ae = plain.replace_schema_metadata({b"domain": b"AE"})
        mh = plain.replace_schema_metadata({b"domain": b"MH", b"other": b"\xff"})
        self.assertEqual(check.collect(ae).to_pylist(), ["pass"])
        self.assertEqual(check.collect(mh).to_pylist(), ["fail"])
        for metadata in (None, {b"domain": b""}, {b"domain": b"\xff"}):
            with self.subTest(metadata=metadata):
                table = plain.replace_schema_metadata(metadata)
                with self.assertRaisesRegex(ValueError, "--OCCUR.*domain"):
                    check.collect(table)
                self.assertEqual(
                    Operator.exists("MHOCCUR").collect(table).to_pylist(), ["fail"]
                )
        empty_schema = mh.select([])
        self.assertEqual(check.collect(empty_schema).to_pylist(), ["pass"])

    def test_dollar_prefixed_physical_column_operand(self):
        table = pa.table(
            {
                "CELL": ["ABC", "XXX"],
                "$needle": ["BC", "BC"],
            }
        )
        contains = Operator.contains("CELL", column="$needle")
        self.assertEqual(_tags(contains, table), ["fail", "pass"])

        case_table = pa.table(
            {
                "CELL": ["ABC", "XXX"],
                "$needle": ["abc", "no"],
            }
        )
        equality = Operator.equal_to_case_insensitive("CELL", column="$needle")
        self.assertEqual(_tags(equality, case_table), ["fail", "pass"])

    def test_grouped_contains(self):
        """`Operations.grouped_distinct` output feeds `grouped_values`."""
        ds = pa.table(
            {
                "USUBJID": ["A", "B", "C", "A"],
                "DSDECOD": ["DEATH", "NON-DEATH", "OTHER", "DEATH"],
            }
        )
        groups = Operations.grouped_distinct(
            ds, name="DSDECOD", group="USUBJID"
        )
        self.assertEqual(
            groups,
            {"A": ["DEATH"], "B": ["NON-DEATH"], "C": ["OTHER"]},
        )
        ss = pa.table(
            {"USUBJID": ["A", "B", "C", None], "SSSTRESC": list("DDDA")}
        )
        contains = Operator.contains(
            "USUBJID", value="DEATH", grouped_values=groups
        )
        self.assertEqual(
            _tags(contains, ss), ["fail", "pass", "pass", "pass"]
        )
        negated = Operator.does_not_contain(
            "USUBJID", value="DEATH", grouped_values=groups
        )
        self.assertEqual(
            _tags(negated, ss), ["pass", "fail", "fail", "fail"]
        )

    def test_grouped_contains_shapes(self):
        with self.assertRaises(ValueError):
            Operator.does_not_contain(
                "USUBJID", column="DSDECOD", grouped_values={}
            )
        with self.assertRaises(TypeError):
            Operator.does_not_contain(
                "USUBJID", value="DEATH", grouped_values={"A": "B"}
            )

    def test_grouped_contains_operation_symbolic(self):
        symbolic = Operator.does_not_contain_grouped_operation(
            "$ds_dsdecod", value="DEATH"
        )
        table = pa.table({"USUBJID": ["A"]})
        with self.assertRaises(Exception):
            symbolic.collect(table)

    def test_order_operators_evaluate(self):
        table = pa.table(
            {
                "SEQ": pa.array([2, 1, 4], type=pa.int64()),
                "DTC": ["2024-01-02", "2024-01-01", None],
                "GRP": ["g", "g", "g"],
            }
        )
        self.assertEqual(
            _tags(
                Operator.target_is_not_sorted_by(
                    "SEQ",
                    within="GRP",
                    value=[{"name": "DTC", "sort_order": "asc"}],
                    strict_incremental_ordering=True,
                ),
                table,
            ),
            ["pass", "pass", "fail"],
        )
        ordered = pa.table(
            {"V": ["3", "2", "1"], "GRP": ["a", "a", "b"]}
        )
        self.assertEqual(
            _tags(Operator.is_not_ordered_set("V", within="GRP"), ordered),
            ["fail", "fail", "pass"],
        )

    def test_order_argument_shapes(self):
        sorted_by = Operator.target_is_not_sorted_by
        with self.assertRaises(TypeError):
            sorted_by("SEQ", within="GRP", value="DTC")
        with self.assertRaises(TypeError):
            sorted_by("SEQ", within="GRP", value=["DTC"])
        with self.assertRaises(ValueError):
            sorted_by("SEQ", within="GRP", value=[{"sort_order": "asc"}])
        with self.assertRaises(ValueError):
            sorted_by("SEQ", within="GRP", value=[{"name": "DTC"}])
        with self.assertRaises(ValueError):
            sorted_by(
                "SEQ",
                within="GRP",
                value=[{"name": "DTC", "sort_order": "up"}],
            )
        with self.assertRaises(ValueError):
            sorted_by(
                "SEQ",
                within="GRP",
                value=[
                    {"name": "DTC", "sort_order": "asc", "direction": "x"}
                ],
            )
        with self.assertRaises(ValueError):
            sorted_by(
                "SEQ",
                within="GRP",
                value=[
                    {
                        "name": "DTC",
                        "sort_order": "asc",
                        "null_position": "middle",
                    }
                ],
            )
        with self.assertRaises(TypeError):
            sorted_by(
                "SEQ",
                within="GRP",
                value=[{"name": 1, "sort_order": "asc"}],
            )
        with self.assertRaises(TypeError):
            sorted_by(
                "SEQ",
                within="GRP",
                value=[{"name": None, "sort_order": "asc"}],
            )
        with self.assertRaises(TypeError):
            sorted_by(
                "SEQ",
                within="GRP",
                value=[{"name": "DTC", "sort_order": "asc"}],
                regex=3,
            )
        with self.assertRaises(TypeError):
            Operator.is_not_ordered_set("V", within=1)
        # Empty group or sort lists reach the native definition error.
        with self.assertRaises(ValueError):
            Operator.is_not_ordered_set("V", within=[])
        with self.assertRaises(ValueError):
            sorted_by("SEQ", within="GRP", value=[])


if __name__ == "__main__":
    unittest.main()

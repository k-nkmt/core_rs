import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))

import pyarrow as pa

from published_rowspace import FLOAT, INT, OTHER, TEXT, Column, RowSpace, infer_type
from published_row_eval import check_rowspace_states, evaluate_operations, orthogonal_record_outcomes, table_rowspace


def space(columns, num_rows, absent=frozenset()):
    return RowSpace(columns, num_rows, absent=absent)


class RowSpaceConstructionTests(unittest.TestCase):
    def test_from_table_preserves_static_types_of_all_null_columns(self):
        table = pa.table({
            "TXT": pa.array([None, None], type=pa.string()),
            "NUM": pa.array([None, None], type=pa.float64()),
            "INT": pa.array([None, None], type=pa.int64()),
        })
        rowspace = RowSpace.from_table(table)
        self.assertEqual(rowspace.num_rows, 2)
        self.assertEqual(rowspace.columns["TXT"].type, TEXT)
        self.assertEqual(rowspace.columns["NUM"].type, FLOAT)
        self.assertEqual(rowspace.columns["INT"].type, INT)

    def test_columns_must_align_to_row_count(self):
        with self.assertRaises(ValueError):
            RowSpace({"A": Column([1], INT)}, 2)

    def test_absent_names_must_not_be_columns(self):
        with self.assertRaises(ValueError):
            RowSpace({"A": Column([1], INT)}, 1, absent={"A"})

    def test_infer_type_classes(self):
        self.assertEqual(infer_type([None, "x"]), TEXT)
        self.assertEqual(infer_type([None, 1, 2]), INT)
        self.assertEqual(infer_type([1, 2.5]), FLOAT)
        self.assertEqual(infer_type([["a"], ["b"]]), "list")
        self.assertEqual(infer_type([None, None]), OTHER)
        self.assertEqual(infer_type(["x", 1]), OTHER)
        self.assertEqual(infer_type([True]), OTHER)


class ReferencedDomainVariableNamesTests(unittest.TestCase):
    def test_missing_rdomain_makes_membership_rows_indeterminate(self):
        target = pa.table({"IDVAR": ["LBSEQ"]})
        tables = {
            "co.xpt": target,
            "lb.xpt": pa.table({"LBSEQ": [1]}),
        }
        metadata = {
            "co.xpt": {"domain": "CO"},
            "lb.xpt": {"domain": "LB"},
        }
        operations = [{
            "operator": "referenced_domain_variable_names",
            "id": "$rdomain_variables",
            "name": "RDOMAIN",
            "domain": "CO",
        }]
        bindings = evaluate_operations(operations, "co.xpt", tables, metadata)
        self.assertIsNotNone(bindings)
        self.assertEqual(bindings["$rdomain_variables"]["values"], [None])
        rowspace = table_rowspace(target, bindings)
        self.assertIsNotNone(rowspace)
        check = {"all": [
            {"name": "RDOMAIN", "operator": "exists"},
            {"name": "IDVAR", "operator": "non_empty"},
            {"name": "IDVAR", "operator": "is_not_contained_by", "value": "$rdomain_variables"},
        ]}
        self.assertEqual(check_rowspace_states(check, "CO", rowspace), [None])

    def test_non_text_rdomain_abstains_even_when_all_null(self):
        operations = [{
            "operator": "referenced_domain_variable_names",
            "id": "$rdomain_variables",
            "name": "RDOMAIN",
            "domain": "CO",
        }]
        metadata = {"co.xpt": {"domain": "CO"}}
        for values, data_type in (
            ([None], pa.int64()),
            ([1], pa.int64()),
        ):
            with self.subTest(values=values):
                tables = {"co.xpt": pa.table({
                    "IDVAR": ["LBSEQ"],
                    "RDOMAIN": pa.array(values, type=data_type),
                })}
                self.assertIsNone(evaluate_operations(operations, "co.xpt", tables, metadata))

    def test_duplicate_rdomain_abstains(self):
        schema = pa.schema([
            pa.field("RDOMAIN", pa.string()),
            pa.field("RDOMAIN", pa.string()),
        ])
        tables = {"co.xpt": pa.Table.from_arrays([
            pa.array(["LB"], type=pa.string()),
            pa.array(["LB"], type=pa.string()),
        ], schema=schema)}
        operations = [{
            "operator": "referenced_domain_variable_names",
            "id": "$rdomain_variables",
            "name": "RDOMAIN",
            "domain": "CO",
        }]
        self.assertIsNone(evaluate_operations(operations, "co.xpt", tables, {"co.xpt": {"domain": "CO"}}))

    def test_child_matched_missing_rdomain_outcome_is_skip(self):
        sheets = {
            "Datasets": {
                1: {1: "Filename"},
                2: {1: "co.xpt"},
                3: {1: "lb.xpt"},
            },
            "co.xpt": {
                1: {1: "IDVAR"},
                2: {},
                3: {1: "Char"},
                4: {},
                5: {1: "LBSEQ"},
            },
            "lb.xpt": {
                1: {1: "LBSEQ"},
                2: {},
                3: {1: "Char"},
                4: {},
                5: {1: "LBSEQ"},
            },
        }
        metadata = {
            "co.xpt": {"domain": "CO"},
            "lb.xpt": {"domain": "LB"},
        }
        rule = {
            "Rule Type": "Record Data",
            "Sensitivity": "Record",
            "Match Datasets": [{"Child": True, "Keys": ["USUBJID"], "Name": "CO"}],
            "Operations": [{
                "operator": "referenced_domain_variable_names",
                "id": "$rdomain_variables",
                "name": "RDOMAIN",
                "domain": "CO",
            }],
            "Check": {"all": [
                {"name": "RDOMAIN", "operator": "exists"},
                {"name": "IDVAR", "operator": "non_empty"},
                {"name": "IDVAR", "operator": "is_not_contained_by", "value": "$rdomain_variables"},
            ]},
        }
        self.assertEqual(
            orthogonal_record_outcomes(rule, sheets, metadata, ["co.xpt"]),
            ({"co.xpt": "skip"}, {}),
        )


class EnumeratedTypeSemanticsTests(unittest.TestCase):
    """The engine gates enumerated series members by static column type.

    `not_in_enumerated_columns` accepts only text members — a numeric
    member is a static engine type error, so independent evaluation
    abstains even when every cell is null.  `inconsistent` accepts text
    and numeric members and decides population per member type.
    """

    def test_not_in_abstains_on_an_all_null_numeric_member(self):
        rowspace = space({
            "EX1": Column([None, "BLACK"], TEXT),
            "EX2": Column([None, None], FLOAT),
        }, 2)
        leaf = {"name": "EX", "operator": "not_in_enumerated_columns",
                "value": "BLACK", "value_is_literal": True}
        self.assertIsNone(check_rowspace_states(leaf, "EX", rowspace))

    def test_not_in_evaluates_all_null_text_members(self):
        rowspace = space({
            "EX1": Column([None, "WHITE"], TEXT),
            "EX2": Column([None, None], TEXT),
        }, 2)
        leaf = {"name": "EX", "operator": "not_in_enumerated_columns",
                "value": "BLACK", "value_is_literal": True}
        # No member ever carries the literal: every row violates.
        self.assertEqual(check_rowspace_states(leaf, "EX", rowspace), [True, True])

    def test_inconsistent_treats_numeric_members_populated_by_type(self):
        rowspace = space({
            "EX1": Column([None, "x"], TEXT),
            "EX2": Column([7, None], INT),
        }, 2)
        leaf = {"name": "EX", "operator": "inconsistent_enumerated_columns"}
        # Row 1: EX2 populated while EX1 is not — inconsistent.  Row 2: the
        # reverse order is consistent because population ascends the series.
        self.assertEqual(check_rowspace_states(leaf, "EX", rowspace), [True, False])

    def test_inconsistent_treats_float_nan_as_unpopulated(self):
        rowspace = space({
            "EX1": Column([None], TEXT),
            "EX2": Column([float("nan")], FLOAT),
        }, 1)
        leaf = {"name": "EX", "operator": "inconsistent_enumerated_columns"}
        self.assertEqual(check_rowspace_states(leaf, "EX", rowspace), [False])

    def test_members_order_base_first_then_numeric_suffixes(self):
        rowspace = space({
            "EX": Column([None], TEXT),
            "EX2": Column([None], TEXT),
            "EX10": Column(["v"], TEXT),
        }, 1)
        leaf = {"name": "EX", "operator": "inconsistent_enumerated_columns"}
        # EX10 populated while EX and EX2 are not: violation on the single row.
        self.assertEqual(check_rowspace_states(leaf, "EX", rowspace), [True])


class VirtualColumnTests(unittest.TestCase):
    def test_absent_name_empty_is_definite_but_exists_is_absent(self):
        rowspace = space({"A": Column(["x"], TEXT)}, 1, absent={"MISSING"})
        check = {"all": [
            {"any": [
                {"name": "MISSING", "operator": "not_exists"},
                {"name": "MISSING", "operator": "non_empty"},
            ]},
        ]}
        # MISSING is statically absent: not_exists violates, non_empty is
        # definitely false, so the any-group is violated on every row.
        self.assertEqual(check_rowspace_states(check, None, rowspace), [True])

    def test_unknown_unguarded_column_states_are_undecided(self):
        rowspace = space({"A": Column(["x"], TEXT)}, 1)
        leaf = {"name": "GONE", "operator": "non_empty"}
        self.assertEqual(check_rowspace_states(leaf, None, rowspace), [None])


if __name__ == "__main__":
    unittest.main()


class CountConstraintTests(unittest.TestCase):
    def check_states(self, leaf, columns, num_rows, table_eval=None):
        rowspace = space(columns, num_rows)
        return check_rowspace_states({"all": [leaf]}, "DM", rowspace, table_eval=table_eval)

    def test_is_not_unique_set_fails_every_occurrence_of_a_duplicated_tuple(self):
        leaf = {"name": "MIDSTYPE", "operator": "is_not_unique_set", "value": "USUBJID"}
        columns = {
            "MIDSTYPE": Column(["A", "A", "B", "A"], TEXT),
            "USUBJID": Column(["S1", "S1", "S1", "S1"], TEXT),
        }
        # (A,S1) appears three times — every occurrence fails; (B,S1) is unique.
        self.assertEqual(self.check_states(leaf, columns, 4), [True, True, False, True])

    def test_is_not_unique_set_counts_missing_and_folds_empty_text(self):
        leaf = {"name": "A", "operator": "is_not_unique_set", "value": "B"}
        columns = {
            "A": Column(["", None, "x"], TEXT),
            "B": Column(["k", "k", "k"], TEXT),
        }
        # Empty text folds to missing for the uniqueness operators, so the
        # "" and null rows share one tuple and both fail.
        self.assertEqual(self.check_states(leaf, columns, 3), [True, True, False])

    def test_present_on_multiple_rows_within_does_not_fold_empty_text(self):
        leaf = {"name": "DSDECOD", "operator": "present_on_multiple_rows_within", "within": "USUBJID"}
        columns = {
            "DSDECOD": Column(["", None, "X", "X"], TEXT),
            "USUBJID": Column(["S1", "S1", "S1", "S1"], TEXT),
        # "" and null are distinct cells here: every tuple is unique.
        }
        self.assertEqual(self.check_states(leaf, columns, 4), [False, False, True, True])

    def test_not_present_on_multiple_rows_within_inverts_at_threshold(self):
        leaf = {"name": "A", "operator": "not_present_on_multiple_rows_within", "within": "G"}
        columns = {"A": Column(["x", "x", "y"], TEXT), "G": Column(["g", "g", "g"], TEXT)}
        # Violation when the tuple is present on at most one row.
        self.assertEqual(self.check_states(leaf, columns, 3), [False, False, True])

    def test_counting_marks_rows_indeterminate_on_a_missing_key_column(self):
        leaf = {"name": "A", "operator": "is_not_unique_set", "value": "ZZ"}
        columns = {"A": Column(["x"], TEXT)}
        self.assertEqual(self.check_states(leaf, columns, 1), [None])

    def test_counting_abstains_on_an_unsupported_column_type(self):
        leaf = {"name": "A", "operator": "is_not_unique_set", "value": "B"}
        columns = {"A": Column(["x"], TEXT), "B": Column([b"bytes"], OTHER)}
        self.assertIsNone(self.check_states(leaf, columns, 1))


class StudyDayTests(unittest.TestCase):
    def test_no_day_zero_and_negative_differences(self):
        from published_row_eval import study_day_difference
        self.assertEqual(study_day_difference("2020-01-01", "2020-01-01"), 1)
        self.assertEqual(study_day_difference("2020-01-02", "2020-01-01"), 2)
        self.assertEqual(study_day_difference("2019-12-31", "2020-01-01"), -1)

    def test_partial_dates_truncate_both_sides_to_the_coarser_precision(self):
        from published_row_eval import study_day_difference
        self.assertEqual(study_day_difference("2020-02", "2020-02-20"), 1)
        self.assertEqual(study_day_difference("2020-02-01", "2020-02"), 1)
        self.assertEqual(study_day_difference("2020", "2020-12-31"), 1)
        self.assertEqual(study_day_difference("2020", "2021-01-01"), -366)

    def test_datetime_offsets_do_not_change_the_local_calendar_date(self):
        from published_row_eval import study_day_difference
        self.assertEqual(study_day_difference("2020-01-02T00:30+09:00", "2020-01-01"), 2)
        self.assertIsNone(study_day_difference("2020-01-02T24:00", "2020-01-01"))
        self.assertIsNone(study_day_difference("2020-01T12:00", "2020-01-01"))
        self.assertIsNone(study_day_difference("2020-02-30", "2020-01-01"))
        self.assertIsNone(study_day_difference(None, "2020-01-01"))

    def test_join_miss_projects_a_null_int64_day(self):
        from published_join_expectation import _pair_dy_columns
        left = RowSpace({"X": Column(["2020-01-02"], TEXT)}, 1)
        right = RowSpace({"RFSTDTC": Column(["2020-01-01"], TEXT)}, 1)
        columns = _pair_dy_columns(
            {"$day": {"kind": "dy", "target": "X"}}, left, right, [(0, None)])
        self.assertEqual(columns["$day"].type, INT)
        self.assertEqual(columns["$day"].values, [None])

    def test_complete_date_guard_accepts_the_adopted_iso_grammar(self):
        from published_row_eval import _is_complete_date
        for text in (
            "2024-02-29", "20240229", "2024-02-29T123045",
            "2024-02-29T12:30:45,5", "2024-02-29T12:30:45+0900",
            "2024-02-29T12:30:45+09:00:00", "2024-02-29T12:30:45+00:60",
            "2024-02-29\u65e512:30",
        ):
            self.assertTrue(_is_complete_date(text), text)
        for text in (
            "2024", "2024-02", "2024-060", "2024060",
            "2024-02-29T12:30:45z", "2024-02-29T12:30:45+24:00",
            "2024-02-29T12:30:45+23:59:60", "9999-W52-7",
            "2024-01-01T12:34:56.",
        ):
            self.assertFalse(_is_complete_date(text), text)

    def test_complete_date_guard_follows_iso_completeness_not_validity(self):
        leaf = {"name": "DTC", "operator": "is_complete_date"}
        columns = {"DTC": Column(["2020-01-01", "20200101", "2020-01", None], TEXT)}
        self.assertEqual(
            check_rowspace_states({"all": [leaf]}, "DM", space(columns, 4)),
            [True, True, False, False],
        )
        leaf["operator"] = "is_incomplete_date"
        self.assertEqual(
            check_rowspace_states({"all": [leaf]}, "DM", space(columns, 4)),
            [False, False, True, True],
        )


class RebasedTableEvalTests(unittest.TestCase):
    def test_right_side_leaf_counts_original_right_rows_not_join_copies(self):
        from published_join_expectation import rebased_table_eval
        left = RowSpace({
            "USUBJID": Column(["S1", "S2"], TEXT),
            "MIDSTYPE": Column(["DIAGNOSIS", "DIAGNOSIS"], TEXT),
        }, 2)
        right = RowSpace({
            "MIDSTYPE": Column(["DIAGNOSIS"], TEXT),
            "TMRPT": Column(["N"], TEXT),
        }, 1)
        pairs = [(0, 0), (1, 0)]  # both left rows match the single right row
        evaluate = rebased_table_eval(left, right, "TM", pairs)
        leaf = {"name": "TM.TMRPT", "operator": "is_not_unique_set", "value": "TM.MIDSTYPE"}
        states = evaluate(leaf, "SM")
        # The right table has one row — unique — so neither joined copy fails.
        self.assertEqual(states, [False, False])

    def test_left_side_leaf_projects_per_pair_through_the_left_coordinate(self):
        from published_join_expectation import rebased_table_eval
        left = RowSpace({
            "A": Column(["x", "x", "y"], TEXT),
            "G": Column(["g", "g", "g"], TEXT),
        }, 3)
        right = RowSpace({"K": Column(["g"], TEXT)}, 1)
        pairs = [(0, 0), (1, 0), (2, 0)]
        evaluate = rebased_table_eval(left, right, "TM", pairs)
        leaf = {"name": "A", "operator": "is_not_unique_set", "value": "G"}
        self.assertEqual(evaluate(leaf, "TA"), [True, True, False])

    def test_mixed_sources_abstain_like_the_engine_unsupported_diagnostic(self):
        from published_join_expectation import rebased_table_eval
        left = RowSpace({"A": Column(["x"], TEXT), "MIDSTYPE": Column(["m"], TEXT)}, 1)
        right = RowSpace({"MIDSTYPE": Column(["m"], TEXT)}, 1)
        evaluate = rebased_table_eval(left, right, "TM", [(0, 0)])
        leaf = {"name": "A", "operator": "is_not_unique_set", "value": "TM.MIDSTYPE"}
        self.assertIsNone(evaluate(leaf, "TA"))

    def test_left_join_miss_on_a_right_side_leaf_is_undecided(self):
        from published_join_expectation import rebased_table_eval
        left = RowSpace({"A": Column(["x"], TEXT)}, 1)
        right = RowSpace({"B": Column(["y", "y"], TEXT)}, 2)
        evaluate = rebased_table_eval(left, right, "TM", [(0, None)])
        leaf = {"name": "TM.B", "operator": "is_not_unique_set", "value": "TM.B"}
        self.assertEqual(evaluate(leaf, "TA"), [None])


class OrderedSetTests(unittest.TestCase):
    """`is_not_ordered_set`: scan in input order per group; when a row's
    target compares before its nonmissing predecessor the whole group
    fails, and failing rows are the group's nonmissing nonempty targets."""

    def check_states(self, leaf, columns, num_rows):
        return check_rowspace_states({"all": [leaf]}, "DM", space(columns, num_rows))

    def test_descending_adjacent_pair_fails_the_whole_group(self):
        leaf = {"name": "TAETORD", "operator": "is_not_ordered_set", "value": ["USUBJID"]}
        columns = {
            "USUBJID": Column(["S1", "S1", "S1", "S2"], TEXT),
            "TAETORD": Column([1, 2, 3, 2], INT),
        }
        # S1 rows are ascending: no failure.  S2 has one row: no pair.
        self.assertEqual(self.check_states(leaf, columns, 4), [False, False, False, False])
        columns["TAETORD"] = Column([1, 3, 2, 2], INT)
        # 3 -> 2 descends: every nonmissing S1 target fails; S2 is unaffected.
        self.assertEqual(self.check_states(leaf, columns, 4), [True, True, True, False])

    def test_numeric_target_compares_numerically_not_lexically(self):
        leaf = {"name": "SEQ", "operator": "is_not_ordered_set", "value": "USUBJID"}
        columns = {
            "USUBJID": Column(["S1", "S1"], TEXT),
            "SEQ": Column(["2", "10"], TEXT),
        }
        # Text "2" then "10": both unsigned decimals, so 2 < 10 numerically.
        self.assertEqual(self.check_states(leaf, columns, 2), [False, False])
        columns["SEQ"] = Column(["10", "2"], TEXT)
        self.assertEqual(self.check_states(leaf, columns, 2), [True, True])

    def test_missing_target_breaks_the_comparison_chain_and_never_fails(self):
        leaf = {"name": "V", "operator": "is_not_ordered_set", "value": "G"}
        columns = {
            "G": Column(["g", "g", "g"], TEXT),
            "V": Column([5, None, 4], INT),
        }
        # The null row rewrites the predecessor, so 5 -> 4 is never compared.
        self.assertEqual(self.check_states(leaf, columns, 3), [False, False, False])

    def test_empty_text_target_participates_but_does_not_fail(self):
        leaf = {"name": "V", "operator": "is_not_ordered_set", "value": "G"}
        columns = {
            "G": Column(["g", "g", "g"], TEXT),
            "V": Column(["b", "", "a"], TEXT),
        }
        # "b" -> "" -> "a": "b" > "" and "" < "a", so the first descent fails
        # the group — but the empty-text row itself is skipped in the output.
        self.assertEqual(self.check_states(leaf, columns, 3), [True, False, True])

    def test_present_nan_participates_as_text_and_fails(self):
        leaf = {"name": "V", "operator": "is_not_ordered_set", "value": "G"}
        nan = float("nan")
        columns = {
            "G": Column(["g", "g"], TEXT),
            "V": Column([1.0, nan], FLOAT),
        }
        # 1.0 renders "1"; "NaN" as text compares after digits, no descent.
        self.assertEqual(self.check_states(leaf, columns, 2), [False, False])
        columns["V"] = Column([nan, 1.0], FLOAT)
        # "NaN" > "1": the descent fails the group — and the NaN row, whose
        # target is the participating text "NaN", fails as well.
        self.assertEqual(self.check_states(leaf, columns, 2), [True, True])

    def test_ordering_distinguishes_indeterminate_missing_columns_from_unsupported_types(self):
        leaf = {"name": "V", "operator": "is_not_ordered_set", "value": "G"}
        self.assertEqual(self.check_states(leaf, {"V": Column([1], INT)}, 1), [None])
        columns = {"G": Column(["g"], TEXT), "V": Column([b"x"], OTHER)}
        self.assertIsNone(self.check_states(leaf, columns, 1))


class StrictSortedByTests(unittest.TestCase):
    """`target_is_not_sorted_by`: rank rows inside each `within` group by
    the declared sort keys and compare the 1-based rank against the
    decimal-integer target; null or unmatched targets keep a rank but pass."""

    def check_states(self, leaf, columns, num_rows):
        return check_rowspace_states({"all": [leaf]}, "SM", space(columns, num_rows))

    def leaf(self, **overrides):
        leaf = {
            "name": "MIDS", "operator": "target_is_not_sorted_by",
            "strict_incremental_ordering": True,
            "within": ["USUBJID"],
            "value": [{"name": "SMSTDTC", "sort_order": "asc", "null_position": "first"}],
        }
        leaf.update(overrides)
        return leaf

    def test_rank_must_match_the_target_integer(self):
        columns = {
            "USUBJID": Column(["S1", "S1", "S1"], TEXT),
            "MIDS": Column(["1", "2", "3"], TEXT),
            "SMSTDTC": Column(["2005-10-01", "2005-10-02", "2005-10-03"], TEXT),
        }
        self.assertEqual(self.check_states(self.leaf(), columns, 3), [False, False, False])
        columns["MIDS"] = Column(["1", "3", "2"], TEXT)
        self.assertEqual(self.check_states(self.leaf(), columns, 3), [False, True, True])

    def test_nulls_first_shifts_ranks_but_null_targets_pass(self):
        columns = {
            "USUBJID": Column(["S1", "S1"], TEXT),
            "MIDS": Column([None, "1"], TEXT),
            "SMSTDTC": Column(["2005-10-02", "2005-10-01"], TEXT),
        }
        # Sorted ascending: the 10-01 row ranks 1 — matches its target; the
        # null-target row still occupies rank 2 but passes.
        self.assertEqual(self.check_states(self.leaf(), columns, 2), [False, False])
        columns["MIDS"] = Column([None, "2"], TEXT)
        # The dated row is first in sort order, so target 2 mismatches rank 1.
        self.assertEqual(self.check_states(self.leaf(), columns, 2), [False, True])

    def test_regex_capture_extracts_the_sequence_number(self):
        leaf = self.leaf(regex=r".*?(\d+$)")
        columns = {
            "USUBJID": Column(["S1", "S1", "S1"], TEXT),
            "MIDS": Column(["DIAG1", "DIAG2", "DIAG3"], TEXT),
            "SMSTDTC": Column(["2005-10-01", "2005-10-02", "2005-10-03"], TEXT),
        }
        self.assertEqual(self.check_states(leaf, columns, 3), [False, False, False])
        columns["MIDS"] = Column(["DIAG1", "DIAG3", "DIAG2"], TEXT)
        self.assertEqual(self.check_states(leaf, columns, 3), [False, True, True])
        columns["MIDS"] = Column(["DIAG", "DIAG2", "DIAG3"], TEXT)
        # No capture match: the row keeps its rank but passes.
        self.assertEqual(self.check_states(leaf, columns, 3), [False, False, False])

    def test_invalid_targets_are_an_evaluation_error_so_abstain(self):
        columns = {
            "USUBJID": Column(["S1"], TEXT),
            "MIDS": Column(["abc"], TEXT),
            "SMSTDTC": Column(["2005-10-01"], TEXT),
        }
        # Without a regex the whole cell must parse as a decimal integer.
        self.assertIsNone(self.check_states(self.leaf(), columns, 1))

    def test_missing_strict_flag_is_unadopted_so_abstain(self):
        columns = {
            "USUBJID": Column(["S1"], TEXT),
            "MIDS": Column(["1"], TEXT),
            "SMSTDTC": Column(["2005-10-01"], TEXT),
        }
        leaf = self.leaf()
        del leaf["strict_incremental_ordering"]
        self.assertIsNone(self.check_states(leaf, columns, 1))

    def test_group_boundaries_reset_ranking(self):
        columns = {
            "USUBJID": Column(["S1", "S2", "S1", "S2"], TEXT),
            "MIDS": Column(["1", "1", "2", "2"], TEXT),
            "SMSTDTC": Column(["2005-10-01", "2005-11-01", "2005-10-02", "2005-11-02"], TEXT),
        }
        # Interleaved input rows sort into per-subject groups ranked 1, 2.
        self.assertEqual(self.check_states(self.leaf(), columns, 4), [False, False, False, False])

    def test_descending_sort_order_reverses_ranks(self):
        leaf = self.leaf(value=[{"name": "SMSTDTC", "sort_order": "desc", "null_position": "last"}])
        columns = {
            "USUBJID": Column(["S1", "S1"], TEXT),
            "MIDS": Column(["1", "2"], TEXT),
            "SMSTDTC": Column(["2005-10-02", "2005-10-01"], TEXT),
        }
        # Descending: the 10-02 row ranks 1 — matches; the 10-01 row ranks 2.
        self.assertEqual(self.check_states(leaf, columns, 2), [False, False])


class GroupedNumericDistinctTests(unittest.TestCase):
    """Grouped numeric distinct: per-key first-occurrence numeric member
    sets over the source table, projected through key tuples with the
    engine's numeric-membership contract — a key tuple carrying a null
    part never matches, and a missing tuple reads as the empty set."""

    def scan(self, operation, columns, num_rows):
        import pyarrow as pa
        from published_row_eval import _evaluate_operation
        arrays = {}
        fields = []
        type_map = {TEXT: pa.string(), INT: pa.int64(), FLOAT: pa.float64()}
        for name, column in columns.items():
            arrays[name] = pa.array(column.values, type=type_map[column.type])
        table = pa.table(arrays)
        metadata = {"ta.xpt": {"domain": "TA"}, "ae.xpt": {"domain": "AE"}}
        tables = {"ta.xpt": table, "ae.xpt": table}
        return _evaluate_operation(operation, {}, "ae.xpt", tables, metadata)

    def test_scan_collects_first_occurrence_members_per_typed_key(self):
        operation = {"id": "$s", "operator": "distinct", "name": "TAETORD",
                     "domain": "TA", "group": ["ARM"]}
        columns = {
            "ARM": Column(["PBO", "PBO", "DRUG", None], TEXT),
            "TAETORD": Column([1, 3, 2, 9], INT),
        }
        binding = self.scan(operation, columns, 4)
        self.assertEqual(binding["kind"], "grouped_numeric_distinct")
        self.assertEqual(binding["groups"][("PBO",)], [1, 3])
        self.assertEqual(binding["groups"][("DRUG",)], [2])
        # Every observed key tuple materializes a group, null keys included.
        self.assertEqual(binding["groups"][(None,)], [9])

    def test_scan_drops_null_and_nan_values_but_keeps_the_group(self):
        operation = {"id": "$s", "operator": "distinct", "name": "V",
                     "domain": "TA", "group": ["G"]}
        columns = {
            "G": Column(["x", "x", "y"], TEXT),
            "V": Column([None, float("nan"), 2.5], FLOAT),
        }
        binding = self.scan(operation, columns, 3)
        self.assertEqual(binding["groups"][("x",)], [])
        self.assertEqual(binding["groups"][("y",)], [2.5])

    def test_scan_collects_text_members_per_key(self):
        operation = {"id": "$s", "operator": "distinct", "name": "V",
                     "domain": "TA", "group": ["G"]}
        columns = {"G": Column(["x", "x"], TEXT), "V": Column(["text", "again"], TEXT)}
        binding = self.scan(operation, columns, 2)
        self.assertEqual(binding["kind"], "grouped")
        self.assertEqual(binding["groups"][("x",)], ["again", "text"])

    def test_null_key_parts_never_match_and_missing_tuples_read_empty(self):
        from published_row_eval import project_numeric_distinct
        binding = {"groups": {("A",): [1, 2], (None,): [7]}, "kind": "grouped_numeric_distinct"}
        values = project_numeric_distinct(binding, [("A",), (None,), ("ZZ",)])
        self.assertEqual(values, [[1, 2], [], []])


class Phase2OperatorSemanticsTests(unittest.TestCase):
    def test_group_missing_membership_input_evaluates_to_skip(self):
        sheets = {
            "Datasets": {1: {1: "Filename"}, 2: {1: "relrec.xpt"}},
            "relrec.xpt": {
                1: {1: "IDVAR"},
                2: {},
                3: {1: "Char"},
                4: {},
                5: {1: "R1"},
            }
        }
        rule = {
            "Rule Type": "Record Data",
            "Sensitivity": "Group",
            "Grouping_Variables": ["QNAM"],
            "Check": {"all": [{
                "name": "QNAM", "operator": "is_contained_by_case_insensitive",
                "value": ["COMPLT"], "value_is_literal": True,
            }]},
        }
        self.assertEqual(
            orthogonal_record_outcomes(rule, sheets, {"relrec.xpt": {"domain": "RELREC"}}, ["relrec.xpt"]),
            ({"relrec.xpt": "skip"}, {}),
        )

    def test_is_inconsistent_across_dataset_and_missing_key(self):
        rowspace = space({
            "FASTRESU": Column(["mg", "g", "mg"], TEXT),
            "FATESTCD": Column(["A", "A", "B"], TEXT),
            "FASPEC": Column(["S", "S", "S"], TEXT),
        }, 3)
        leaf = {"name": "--STRESU", "operator": "is_inconsistent_across_dataset",
                "value": ["--TESTCD", "--SPEC"]}
        self.assertEqual(check_rowspace_states({"all": [leaf]}, "FA", rowspace), [True, True, False])
        missing = space({
            "FASTRESU": Column(["mg", "g", "mg"], TEXT),
            "FATESTCD": Column(["A", "A", "B"], TEXT),
        }, 3)
        self.assertEqual(check_rowspace_states({"all": [leaf]}, "FA", missing), [True, True, False])
        missing = space({"FASTRESU": Column(["mg"], TEXT)}, 1)
        self.assertEqual(check_rowspace_states({"all": [leaf]}, "FA", missing), [None])

    def test_extract_metadata_and_string_part(self):
        target = pa.table({"RDOMAIN": ["LB", "XX"]})
        tables = {"supplbch.xpt": target}
        metadata = {"supplbch.xpt": {"domain": "SUPPLBCH"}}
        operations = [{"operator": "extract_metadata", "id": "$dataset_name", "name": "dataset_name"}]
        bindings = evaluate_operations(operations, "supplbch.xpt", tables, metadata)
        self.assertEqual(bindings["$dataset_name"], {"kind": "scalar", "value": "SUPPLBCH"})
        rowspace = table_rowspace(target, bindings)
        leaf = {"name": "RDOMAIN", "operator": "does_not_equal_string_part",
                "regex": ".{4}(..).*", "value": "$dataset_name"}
        self.assertEqual(check_rowspace_states({"all": [leaf]}, "SUPPLBCH", rowspace), [False, True])

    def test_prefix_and_suffix_operators(self):
        rowspace = space({"DOMAIN": Column(["APLB", "XXLB", None, "aplb"], TEXT)}, 4)
        prefix_leaf = {"name": "DOMAIN", "operator": "prefix_not_equal_to",
                       "prefix": 2, "value": "AP", "value_is_literal": True}
        self.assertEqual(check_rowspace_states({"all": [prefix_leaf]}, "APLB", rowspace),
                         [False, True, True, False])

    def test_suffix_membership_uses_operation_list(self):
        # Exercise the leaf through a directly materialized list column;
        # the CT package scan itself is covered by the fixture regression.
        rowspace = space({
            "DOMAIN": Column(["APLB", "APXX", None], TEXT),
            "$domains": Column([["LB", "FA"]] * 3, "list"),
        }, 3)
        leaf = {"name": "DOMAIN", "operator": "suffix_is_not_contained_by",
                "suffix": 2, "value": "$domains"}
        self.assertEqual(check_rowspace_states({"all": [leaf]}, "APLB", rowspace),
                         [False, True, True])

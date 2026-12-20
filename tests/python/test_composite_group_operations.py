"""Public ``Operations`` composite-group acceptance tests: the
``*_by`` aggregations key their result dicts by ordered, typed key
tuples — `str`/`int`/`None` parts — with every observed tuple
present and only never-produced tuples absent."""

import unittest
from itertools import product

import pyarrow as pa

from core_rs import (
    BooleanLogic,
    Operations,
    Operator,
    Rule,
    Scope,
)
from core_rs import operations as ops

from case_runner import table_with_attributes


def visit_table():
    first = pa.table(
        {
            "SUBJ": pa.array(["A", "A", "A", "", None], type=pa.string()),
            "VISIT": pa.array([1, 1, 2, 1, 1], type=pa.int64()),
            "F": pa.array(["x", "x", "x", "y", "x"], type=pa.string()),
            "VAL": pa.array(["z", "a", "z", None, "nonempty"], type=pa.string()),
            "DTC": pa.array(
                [
                    "2020-02-29T23:30-05:00",
                    "2021-02-03 invalid time ignored",
                    "2020-02",
                    "2020-01-01",
                    "2022-05-20",
                ],
                type=pa.string(),
            ),
        }
    )
    second = pa.table(
        {
            "SUBJ": pa.array(["A", "A", None], type=pa.string()),
            "VISIT": pa.array([1, 2, 1], type=pa.int64()),
            "F": pa.array(["x", "y", "x"], type=pa.string()),
            "VAL": pa.array(["z", "other", "cross"], type=pa.string()),
            "DTC": pa.array(["0000-01-01", "2020-06-15", "2019-06-15"], type=pa.string()),
        }
    )
    return pa.concat_tables([first, second])


FILTER = {"F": "x"}


class GroupedRecordCountByTest(unittest.TestCase):
    def test_typed_tuple_keys_across_batches(self):
        counts = Operations.grouped_record_count_by(
            visit_table(), group=["SUBJ", "VISIT"], filter=FILTER
        )
        self.assertEqual(
            set(counts), {("A", 1), ("A", 2), ("", 1), (None, 1)}
        )
        self.assertEqual(counts[("A", 1)], 3)
        self.assertEqual(counts[("A", 2)], 1)
        # ("",1) exists with 0: its only row fails the filter.
        self.assertEqual(counts[("", 1)], 0)
        self.assertEqual(counts[(None, 1)], 2)
        # Never-produced, transposed, and type-mismatched tuples have
        # no entry — an int64 1 is not the text "1".
        self.assertNotIn(("B", 1), counts)
        self.assertNotIn((1, "A"), counts)
        self.assertNotIn(("A", "1"), counts)


class GroupedDistinctByTest(unittest.TestCase):
    def test_sorted_sets_per_group(self):
        values = Operations.grouped_distinct_by(
            visit_table(), name="VAL", group=["SUBJ", "VISIT"], filter=FILTER
        )
        self.assertEqual(values[("A", 1)], ["a", "z"])
        self.assertEqual(values[("A", 2)], ["z"])
        self.assertEqual(values[("", 1)], [])
        self.assertEqual(values[(None, 1)], ["cross", "nonempty"])
        self.assertNotIn(("A", 9), values)


class GroupedDateExtremaTest(unittest.TestCase):
    def test_min_and_max_date_per_group(self):
        table = visit_table()
        mins = Operations.grouped_min_date_by(
            table, name="DTC", group=["SUBJ", "VISIT"], filter=FILTER
        )
        maxs = Operations.grouped_max_date_by(
            table, name="DTC", group=["SUBJ", "VISIT"], filter=FILTER
        )
        self.assertEqual(mins[("A", 1)], "2020-02-29")
        self.assertEqual(maxs[("A", 1)], "2021-02-03")
        # Only a partial date competes / the row is filtered out.
        self.assertEqual(mins[("A", 2)], "")
        self.assertEqual(mins[("", 1)], "")
        self.assertEqual(mins[(None, 1)], "2019-06-15")
        self.assertEqual(maxs[(None, 1)], "2022-05-20")


class GroupedMaxByTest(unittest.TestCase):
    def test_uint64_exact_and_filtered_group_null(self):
        table = pa.table(
            {
                "SUBJ": pa.array(["A", "A", "", None], type=pa.string()),
                "VISIT": pa.array([1, 1, 1, 1], type=pa.int64()),
                "F": pa.array(["x", "x", "y", "x"], type=pa.string()),
                "VAL": pa.array(
                    [(1 << 63) + 1, (1 << 63) + 2, (1 << 64) - 1, 5],
                    type=pa.uint64(),
                ),
            }
        )
        values = Operations.grouped_max_by(
            table, name="VAL", group=["SUBJ", "VISIT"], filter=FILTER
        )
        self.assertEqual(values[("A", 1)], (1 << 63) + 2)
        # The filtered-out group keeps its entry with a null cell.
        self.assertIsNone(values[("", 1)])
        self.assertEqual(values[(None, 1)], 5)
        self.assertNotIn(("Z", 1), values)


class GroupBindingTest(unittest.TestCase):
    def test_group_argument_types(self):
        table = visit_table()
        with self.assertRaises(TypeError):
            Operations.grouped_record_count_by(table, group="SUBJ")
        with self.assertRaises(TypeError):
            Operations.grouped_distinct_by(
                table, name="VAL", group=["SUBJ", 1]
            )
        with self.assertRaises(TypeError):
            Operations.grouped_min_date_by(
                table, name="DTC", group=["SUBJ"], filter="x"
            )

    def test_group_shape_and_column_errors(self):
        table = visit_table()
        with self.assertRaises(ValueError):
            Operations.grouped_record_count_by(table, group=[])
        with self.assertRaises(ValueError):
            Operations.grouped_record_count_by(
                table, group=["SUBJ", "SUBJ"]
            )
        with self.assertRaises(ValueError):
            Operations.grouped_min_date_by(
                table, name="DTC", group=["MISSING"]
            )
        with self.assertRaises(ValueError):
            Operations.grouped_max_by(
                table, name="DTC", group=["VISIT", "F", "MISSING"]
            )
        with self.assertRaises(ValueError):
            Operations.grouped_max_date_by(
                table, name="VISIT", group=["SUBJ"]
            )


def ds_table():
    de = "DISPOSITION EVENT"
    return table_with_attributes(
        pa.concat_tables(
            [
                pa.table(
                    {
                        "USUBJID": pa.array(
                            ["A", "A", None, None], type=pa.string()
                        ),
                        "EPOCH": pa.array(
                            ["BASE", "BASE", "BASE", "BASE"],
                            type=pa.string(),
                        ),
                        "DSCAT": pa.array([de] * 4, type=pa.string()),
                        "DSSCAT": pa.array(
                            [
                                "STUDY PARTICIPATION",
                                "STUDY PARTICIPATION",
                                "STUDY TREATMENT",
                                "STUDY TREATMENT",
                            ],
                            type=pa.string(),
                        ),
                    }
                ),
                pa.table(
                    {
                        "USUBJID": pa.array(["A", "A", "A"], type=pa.string()),
                        "EPOCH": pa.array(
                            ["FOLLOW", "FOLLOW", "BASE"], type=pa.string()
                        ),
                        "DSCAT": pa.array(
                            [de, "PROTOCOL MILESTONE", "PROTOCOL MILESTONE"],
                            type=pa.string(),
                        ),
                        "DSSCAT": pa.array(
                            [
                                "STUDY PARTICIPATION",
                                "STUDY PARTICIPATION",
                                "STUDY TREATMENT",
                            ],
                            type=pa.string(),
                        ),
                    }
                ),
            ]
        ),
        name="ds",
        domain="DS",
        dataset_class="TRIAL DESIGN",
        file_name="ds.xpt",
    )


class RuleBoundCompositeGroupTest(unittest.TestCase):
    """A code-built ``record_count`` with a two-column ``group``
    joining beside a same-table ``is_not_unique_set`` leaf — the
    CORE-900002/215 shape."""

    def test_composite_count_with_unique_set(self):
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.greater_than(
                        "$count", value=pa.scalar(1, type=pa.int64())
                    ),
                    Operator.equal_to(
                        "DSSCAT", value=pa.scalar("STUDY PARTICIPATION")
                    ),
                    Operator.is_not_unique_set(
                        "DSSCAT", ["USUBJID", "EPOCH"]
                    ),
                ]
            ),
            message="duplicate disposition subcategory",
            sensitivity="record",
            output_variables=["DSSCAT", "$count"],
            operations=[
                ops.record_count(
                    "$count",
                    group=["USUBJID", "EPOCH"],
                    name="DSCAT",
                    domain="DS",
                    filter={"DSCAT": "DISPOSITION EVENT"},
                )
            ],
            scope=Scope(domains_include=["DS"]),
        )
        result = rule.evaluate([ds_table()])
        self.assertEqual(result.status, "accepted")
        (ds_report,) = result.reports
        self.assertEqual(ds_report.outcome, "fail")
        self.assertEqual([f.row_number for f in ds_report.findings], [1, 2])
        self.assertEqual(ds_report.findings[0].values["$count"], 2)


def max_count_tables():
    ae = table_with_attributes(
        pa.table(
            {
                "USUBJID": pa.array(["B", "C"], type=pa.string()),
                "AETERM": pa.array(["FEVER", "NAUSEA"], type=pa.string()),
            }
        ),
        name="ae",
        domain="AE",
        dataset_class="EVENTS",
        file_name="ae.xpt",
    )
    ti = table_with_attributes(
        pa.table(
            {
                "USUBJID": pa.array(
                    ["A", "A", "B", "C"], type=pa.string()
                ),
                "IETESTCD": pa.array(
                    ["INCL01", "INCL01", "INCL01", "EXCL01"],
                    type=pa.string(),
                ),
            }
        ),
        name="ti",
        domain="TI",
        dataset_class="TRIAL DESIGN",
        file_name="ti.xpt",
    )
    return ae, ti


class RuleBoundCountMaxTest(unittest.TestCase):
    """A code-built ``max`` over a grouped ``record_count``
    — the reduced CORE-900003 shape: the scalar `2` (group `A`'s
    count) projects onto every row."""

    def test_max_over_grouped_count_in_either_declaration_order(self):
        ae, ti = max_count_tables()
        count = ops.record_count(
            "$count",
            group=["USUBJID"],
            name="IETESTCD",
            domain="TI",
            filter={"IETESTCD": "INCL01"},
        )
        results = []
        for use_refs, forward in product((False, True), repeat=2):
            with self.subTest(use_refs=use_refs, forward=forward):
                maximum = ops.max(
                    "$max_count",
                    name=count if use_refs else count.id,
                    filter={} if use_refs else None,
                )
                maximum_result = maximum if use_refs else maximum.id
                rule = Rule.record_data(
                    check=BooleanLogic.all(
                        [
                            Operator.non_empty("AETERM"),
                            Operator.greater_than(
                                maximum_result,
                                value=pa.scalar(1, type=pa.int64()),
                            ),
                        ]
                    ),
                    message="the value is not the expected maximum",
                    sensitivity="record",
                    output_variables=["USUBJID", maximum_result],
                    operations=[maximum, count] if forward else [count, maximum],
                    scope=Scope(domains_include=["AE"]),
                )
                result = rule.evaluate([ae, ti])
                self.assertEqual(result.status, "accepted")
                ae_report, ti_report = result.reports
                self.assertEqual(
                    (ae_report.status, ae_report.outcome), ("succeeded", "fail")
                )
                self.assertEqual(ti_report.outcome, "skip")
                self.assertEqual(ti_report.findings, ())
                self.assertEqual(
                    [(f.row_number, f.values) for f in ae_report.findings],
                    [
                        (1, {"USUBJID": "B", "$max_count": 2}),
                        (2, {"USUBJID": "C", "$max_count": 2}),
                    ],
                )
                results.append(result.to_dict())
        self.assertEqual(len(results), 4)
        self.assertEqual(results, [results[0]] * 4)

    def test_max_over_grouped_count_rejects_invalid_inputs(self):
        ae, ti = max_count_tables()
        count = ops.record_count("$count", group=["USUBJID"], domain="TI")
        cases = [
            (count, {"name": count, "domain": "TI"}, "domain"),
            (count, {"name": count, "group": ["USUBJID"]}, "group"),
            (count, {"name": count, "filter": {"IETESTCD": "INCL01"}}, "filter"),
            (count, {"name": "$missing"}, "name"),
            (ops.record_count("$scalar"), {"name": "$scalar"}, "name"),
            (count, {"name": "$max"}, "name"),
        ]
        for source, kwargs, field in cases:
            with self.subTest(kwargs=kwargs):
                rule = Rule.record_data(
                    check=BooleanLogic.all(
                        [Operator.greater_than("$max", value=pa.scalar(1))]
                    ),
                    message="invalid grouped count max",
                    sensitivity="record",
                    operations=[source, ops.max("$max", **kwargs)],
                    scope=Scope(domains_include=["AE"]),
                )
                result = rule.evaluate([ae, ti])
                self.assertEqual(result.status, "error")
                self.assertEqual(result.diagnostic.code, "invalid_definition")
                self.assertEqual(result.diagnostic.path, f"Operations[1].{field}")
                self.assertEqual(result.reports, ())


def grouped_date_tables():
    ss = table_with_attributes(
        pa.table(
            {
                "USUBJID": pa.array(["A", "A", None], type=pa.string()),
                "SSSTRESC": pa.array(
                    ["DEAD", "DEAD", "DEAD"], type=pa.string()
                ),
                "SSDTC": pa.array(
                    ["2020-01-03", "2020-01-04", "2021-01-01"],
                    type=pa.string(),
                ),
            }
        ),
        name="ss",
        domain="SS",
        dataset_class="FINDINGS",
        file_name="ss.xpt",
    )
    ds = table_with_attributes(
        pa.table(
            {
                "USUBJID": pa.array(["A", "A", None], type=pa.string()),
                "DSSTDTC": pa.array(
                    ["2020-01-01", "2020-01-04T02:00", "2021-01-02"],
                    type=pa.string(),
                ),
            }
        ),
        name="ds",
        domain="DS",
        dataset_class="EVENTS",
        file_name="ds.xpt",
    )
    return ss, ds


class RuleBoundGroupedDateTest(unittest.TestCase):
    """A code-built grouped ``max_date`` bound into a
    ``column="$id"`` date operand — the CORE-900001 shape."""

    def test_grouped_max_date_binds_operand(self):
        ss, ds = grouped_date_tables()
        results = []
        for use_refs in (False, True):
            with self.subTest(use_refs=use_refs):
                maximum = ops.max_date(
                    "$max",
                    name="DSSTDTC",
                    group=["USUBJID"],
                    domain="DS",
                )
                rule = Rule.record_data(
                    check=BooleanLogic.all(
                        [
                            Operator.equal_to(
                                "SSSTRESC", value=pa.scalar("DEAD")
                            ),
                            Operator.date_less_than(
                                "SSDTC",
                                column=maximum if use_refs else maximum.id,
                            ),
                        ]
                    ),
                    message="SSDTC is not before the subject's latest DSSTDTC",
                    sensitivity="record",
                    output_variables=["SSDTC", "$max"],
                    operations=[maximum],
                    scope=Scope(domains_include=["SS"]),
                )
                result = rule.evaluate([ss, ds])
                self.assertEqual(result.status, "accepted")
                ss_report, ds_report = result.reports
                self.assertEqual(ds_report.outcome, "skip")
                self.assertEqual(
                    [f.row_number for f in ss_report.findings], [1, 3]
                )
                self.assertEqual(
                    ss_report.findings[0].values["$max"], "2020-01-04"
                )
                self.assertEqual(
                    ss_report.findings[1].values["$max"], "2021-01-02"
                )
                results.append(result.to_dict())
        self.assertEqual(*results)

    def test_grouped_column_max_preserves_stored_text(self):
        ss, ds = grouped_date_tables()
        maximum = ops.max("$max", name="DSSTDTC", domain="DS", group="USUBJID")
        result = Rule.record_data(
            check=BooleanLogic.all([
                Operator.date_less_than("SSDTC", column=maximum),
            ]),
            message="date precedes the group maximum",
            sensitivity="record",
            output_variables=[maximum],
            operations=[maximum],
            scope=Scope(domains_include=["SS"]),
        ).evaluate([ss.slice(0, 2), ds.slice(0, 2)])
        self.assertEqual(result.status, "accepted")
        (finding,) = result.reports[0].findings
        self.assertEqual(finding.row_number, 1)
        self.assertEqual(finding.values["$max"], "2020-01-04T02:00")


if __name__ == "__main__":
    unittest.main()


def composite_distinct_tables():
    ss = table_with_attributes(
        pa.table(
            {
                "USUBJID": pa.array(["A", "A", None, "", "B"], type=pa.string()),
                "VISITNUM": pa.array([1, 2, 1, 1, 1], type=pa.int64()),
                "SSSTRESC": pa.array(
                    ["DEAD", "DEAD", "DEAD", "DEAD", "DEAD"],
                    type=pa.string(),
                ),
            }
        ),
        name="ss",
        domain="SS",
        dataset_class="FINDINGS",
        file_name="ss.xpt",
    )
    ds = table_with_attributes(
        pa.table(
            {
                "USUBJID": pa.array(
                    ["A", "A", None, "A", "B", "A"], type=pa.string()
                ),
                "VISITNUM": pa.array(
                    [1, 2, 1, 2, 1, 1], type=pa.int64()
                ),
                "DSDECOD": pa.array(
                    ["DEATH", "OTHER", "DEATH", "DEATH", "DEATH", "NON-DEATH"],
                    type=pa.string(),
                ),
                "KEEP": pa.array(
                    ["x", "x", "x", "y", "x", "x"], type=pa.string()
                ),
            }
        ),
        name="ds",
        domain="DS",
        dataset_class="FINDINGS",
        file_name="ds.xpt",
    )
    return ss, ds


class RuleBoundCompositeDistinctTest(unittest.TestCase):
    """A code-built grouped ``distinct`` bound into a
    ``does_not_contain_grouped_operation`` leaf — the composite
    tuple selects each row's group set: ``("A", 2)`` loses its
    ``DEATH`` member to the ``KEEP=x`` filter and ``("", 1)`` was
    never produced, so rows 2 and 4 fail; the ``(None, 1)`` group
    survives with ``DEATH``."""

    def test_composite_distinct_membership(self):
        ss, ds = composite_distinct_tables()
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.equal_to(
                        "SSSTRESC", value=pa.scalar("DEAD")
                    ),
                    Operator.does_not_contain_grouped_operation(
                        "$ds_dsdecod", value="DEATH"
                    ),
                ]
            ),
            message="SSSTRESC is not the expected DEATH",
            sensitivity="record",
            output_variables=["SSSTRESC"],
            operations=[
                ops.distinct(
                    "$ds_dsdecod",
                    name="DSDECOD",
                    group=["USUBJID", "VISITNUM"],
                    domain="DS",
                    filter={"KEEP": "x"},
                )
            ],
            scope=Scope(domains_include=["SS"]),
        )
        result = rule.evaluate([ss, ds])
        self.assertEqual(result.status, "accepted")
        ss_report, ds_report = result.reports
        self.assertEqual(ds_report.outcome, "skip")
        self.assertEqual(
            [f.row_number for f in ss_report.findings], [2, 4]
        )

    def test_single_key_grouped_distinct_reads_target_dsdecod(self):
        _, ds = composite_distinct_tables()
        distinct = ops.distinct("$d", name="DSDECOD", group=["USUBJID"])
        # Subject A has OTHER, while the null and B groups only have DEATH.
        result = Rule.record_data(
            check=BooleanLogic.all([
                Operator.does_not_contain_grouped_operation(distinct, value="OTHER"),
            ]),
            message="No OTHER code for this subject",
            sensitivity="record",
            output_variables=["USUBJID", "DSDECOD", distinct],
            operations=[distinct],
            scope=Scope(domains_include=["DS"]),
        ).evaluate([ds])
        self.assertEqual(result.status, "accepted")
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(
            [(f.row_number, f.values) for f in report.findings],
            [
                (3, {"USUBJID": None, "DSDECOD": "DEATH", "$d": ["DEATH"]}),
                (5, {"USUBJID": "B", "DSDECOD": "DEATH", "$d": ["DEATH"]}),
            ],
        )

    def test_single_key_grouped_distinct_reads_and_filters_separate_source(self):
        ss, ds = composite_distinct_tables()
        # Use A's two visits, the unmatched empty key, and B to isolate the
        # source/filter behavior from cross-dataset null-key semantics.
        ss = ss.take(pa.array([0, 1, 3, 4]))
        # Only A's second-visit DEATH row in DS has KEEP=y.
        for row_filter, a_values, b_values in (
            (None, ["DEATH", "NON-DEATH", "OTHER"], ["DEATH"]),
            ({"KEEP": "y"}, ["DEATH"], None),
        ):
            with self.subTest(row_filter=row_filter):
                distinct = ops.distinct(
                    "$d",
                    name="DSDECOD",
                    group=["USUBJID"],
                    domain="DS",
                    filter=row_filter,
                )
                result = Rule.record_data(
                    check=BooleanLogic.all(
                        [Operator.contains_grouped_operation(distinct, value="DEATH")]
                    ),
                    message="Subject has a DEATH disposition",
                    sensitivity="record",
                    output_variables=["USUBJID", distinct],
                    operations=[distinct],
                    scope=Scope(domains_include=["SS"]),
                ).evaluate([ss, ds])
                self.assertEqual(result.status, "accepted")
                ss_report, ds_report = result.reports
                self.assertEqual(
                    (ss_report.status, ss_report.outcome), ("succeeded", "fail")
                )
                self.assertEqual(ds_report.outcome, "skip")
                self.assertEqual(ds_report.findings, ())
                expected = [
                    (1, {"USUBJID": "A", "$d": a_values}),
                    (2, {"USUBJID": "A", "$d": a_values}),
                ]
                if b_values is not None:
                    expected.append((4, {"USUBJID": "B", "$d": b_values}))
                self.assertEqual(
                    [(f.row_number, f.values) for f in ss_report.findings], expected
                )

    def test_grouped_distinct_rejects_empty_group(self):
        _, ds = composite_distinct_tables()
        distinct = ops.distinct("$d", name="DSDECOD", group=[])
        result = Rule.record_data(
            check=BooleanLogic.all([
                Operator.does_not_contain_grouped_operation(distinct, value="DEATH"),
            ]),
            message="No DEATH code for this subject",
            sensitivity="record",
            operations=[distinct],
        ).evaluate([ds])
        self.assertEqual(result.status, "error")
        self.assertEqual(result.diagnostic.code, "invalid_definition")
        self.assertEqual(result.diagnostic.path, "Operations[0].group")
        self.assertEqual(result.reports, ())

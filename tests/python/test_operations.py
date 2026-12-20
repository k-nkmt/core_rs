"""Public ``evaluate_rule`` submission acceptance tests for the
adopted ``Operations`` subset: ``record_count`` results compared by a
scalar Dataset Check and a ``distinct`` result feeding a
set-membership leaf over a second dataset."""

import unittest

import pyarrow as pa

from core_rs import Operations, evaluate_rule

from case_runner import submission
from cases.fixtures import ACTARMCD_ARMCD_RULE, RANDQT_COUNT_RULE, DM, TA, TS
from cases.operations import MINUS_DATASET, MINUS_RECORD


# The pinned synthetic record-count and distinct fixtures.
def text_table(column, values):
    return pa.table({column: pa.array(values, type=pa.string())})


class RecordCountTest(unittest.TestCase):
    def test_trt_only_reports_int_scalars(self):
        tables = submission({"ts-id": text_table("TSPARMCD", ["TRT"])}, TS)
        result = evaluate_rule(RANDQT_COUNT_RULE, tables)
        self.assertEqual(result.sensitivity, "dataset")
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(report.finding_count, 1)
        (finding,) = report.findings
        self.assertEqual(finding.failing_row_numbers, ())
        self.assertEqual(
            dict(finding.values),
            {
                "$trt_count": {"value": 1, "source_input_index": 0},
                "$randqt_count": {"value": 0, "source_input_index": 0},
            },
        )
        # Counts arrive as Python ints, including the zero.
        for cell in finding.values.values():
            self.assertIsInstance(cell["value"], int)

    def test_passing_table(self):
        tables = submission(
            {"ts-id": text_table("TSPARMCD", ["TRT", "RANDQT"])}, TS
        )
        (report,) = evaluate_rule(RANDQT_COUNT_RULE, tables).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "pass"))
        self.assertEqual(report.finding_count, 0)
        self.assertEqual(report.findings, ())


    def test_record_count_prefix_filter_supports_scalar_and_grouped_rule_counts(self):
        table = pa.table(
            {
                "TSPARMCD": pa.array(
                    ["TRT1", "TRT2", "XTRT", "trt3", None, "TRT&"],
                    type=pa.string(),
                ),
                "STUDYID": pa.array(["A", "A", "A", "B", "B", "B"], type=pa.string()),
            }
        )
        tables = submission({"ts-id": table}, TS)

        def yaml_rule(sensitivity, grouped=False):
            yaml = RANDQT_COUNT_RULE.replace(
                "TSPARMCD: TRT\n", "TSPARMCD: TRT&\n", 1
            ).replace(
                "operator: equal_to\n      value: 1",
                "operator: greater_than\n      value: 0",
                1,
            ).replace(
                "    - $randqt_count\n",
                "    - $randqt_count\n    - STUDYID\n",
                1,
            )
            if grouped:
                yaml = yaml.replace(
                    "    operator: record_count\n  - filter:",
                    "    operator: record_count\n    group: [STUDYID]\n  - filter:",
                    1,
                )
            return yaml.replace("Sensitivity: Dataset", f"Sensitivity: {sensitivity}", 1)

        scalar_yaml = yaml_rule("Dataset")
        (report,) = evaluate_rule(scalar_yaml, tables).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(
            finding.values["$trt_count"],
            {"value": 3, "source_input_index": 0},
        )

        grouped_yaml = yaml_rule("Record", grouped=True)
        (report,) = evaluate_rule(grouped_yaml, tables).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(
            [finding.row_number for finding in report.findings], [1, 2, 3, 4, 5, 6]
        )
        self.assertEqual(
            [finding.values["$trt_count"] for finding in report.findings],
            [2, 2, 2, 1, 1, 1],
        )
        self.assertEqual(
            [finding.values["STUDYID"] for finding in report.findings],
            ["A", "A", "A", "B", "B", "B"],
        )

        self.assertEqual(
            Operations.record_count(table, name="TSPARMCD", filter={"TSPARMCD": "TRT&"}),
            1,
        )
        unsupported = evaluate_rule(scalar_yaml.replace("TRT&", "TRT%"), tables)
        self.assertEqual(unsupported.status, "unsupported")
        self.assertEqual(unsupported.diagnostic.code, "unsupported_definition")
        self.assertEqual(unsupported.diagnostic.path, "Operations[0].filter.TSPARMCD")


class DistinctSetTest(unittest.TestCase):
    def dm_table(self):
        return pa.table(
            {
                "ACTARMCD": pa.array(
                    ["A", "SCRNFAIL", "B", None, ""], type=pa.string()
                ),
                "ACTARM": pa.array(
                    ["Arm A", "Screen", "Arm B", None, "Empty"], type=pa.string()
                ),
            }
        )

    def test_distinct_set_record_finding(self):
        tables = submission(
            {
                "dm-id": self.dm_table(),
                "ta-id": text_table("ARMCD", ["A", "A", None]),
            },
            DM,
            TA,
        )
        dm, _ta = evaluate_rule(ACTARMCD_ARMCD_RULE, tables).reports
        self.assertEqual((dm.status, dm.outcome), ("succeeded", "fail"))
        self.assertEqual([finding.row_number for finding in dm.findings], [3, 4, 5])
        self.assertEqual(
            dict(dm.findings[0].values), {"ACTARMCD": "B", "ACTARM": "Arm B"}
        )

    def test_missing_source_is_indeterminate(self):
        tables = submission({"dm-id": self.dm_table()}, DM)
        (dm,) = evaluate_rule(ACTARMCD_ARMCD_RULE, tables).reports
        self.assertEqual((dm.status, dm.outcome), ("succeeded", "skip"))

    def test_shared_set_id_binds_multiple_leaves(self):
        # The same $armcd_list feeds three leaves: two case-sensitive
        # members share the distinct result and a case-insensitive
        # member shares the one folded copy, without a panic.
        yaml = ACTARMCD_ARMCD_RULE.replace(
            """    - name: ACTARMCD
      operator: is_not_contained_by
      value: $armcd_list""",
            """    - name: ACTARMCD
      operator: is_not_contained_by
      value: $armcd_list
    - name: ACTARM
      operator: is_not_contained_by
      value: $armcd_list
    - name: ACTARMCD
      operator: is_not_contained_by_case_insensitive
      value: $armcd_list""",
        )
        tables = submission(
            {
                "dm-id": self.dm_table(),
                "ta-id": text_table("ARMCD", ["A", "A", None]),
            },
            DM,
            TA,
        )
        dm, _ta = evaluate_rule(yaml, tables).reports
        self.assertEqual((dm.status, dm.outcome), ("succeeded", "fail"))
        self.assertEqual([f.row_number for f in dm.findings], [3, 4, 5])


class MinusListTest(unittest.TestCase):
    """A `minus` output surfaces as a real ``list[str]`` on findings —
    on Record finding ``values`` and on a Dataset scalar ``value``."""

    def test_record_values_key_is_a_fresh_list(self):
        tables = submission(
            {
                "ts-id": pa.table(
                    {
                        "TSPARMCD": pa.array(
                            ["CTAUG", "CTAUG"], type=pa.string()
                        ),
                        "TSVAL": pa.array(
                            ["QT Studies v1", "other"], type=pa.string()
                        ),
                    }
                )
            },
            TS,
        )
        (report,) = evaluate_rule(MINUS_RECORD, tables).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        values = finding.values["$missing"]
        self.assertIs(type(values), list)
        self.assertEqual(values, ["EGBLIND", "EGCTMON"])
        # Each access returns a fresh list — mutating it leaves the
        # report untouched, and `to_dict` carries a real list.
        values.append("MUTATED")
        self.assertEqual(finding.values["$missing"], ["EGBLIND", "EGCTMON"])
        as_dict = finding.to_dict()["values"]["$missing"]
        self.assertIs(type(as_dict), list)
        self.assertEqual(as_dict, ["EGBLIND", "EGCTMON"])

    def test_dataset_scalar_value_is_a_fresh_list(self):
        tables = submission(
            {
                "ts-id": pa.table(
                    {
                        "TSPARMCD": pa.array(["ADDON"], type=pa.string()),
                        "TSVAL": pa.array(["X"], type=pa.string()),
                    }
                )
            },
            TS,
        )
        (report,) = evaluate_rule(MINUS_DATASET, tables).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        entry = finding.values["$missing"]
        self.assertIs(type(entry["value"]), list)
        self.assertEqual(entry["value"], ["HLTSUBJI"])
        entry["value"].append("MUTATED")
        self.assertEqual(finding.values["$missing"]["value"], ["HLTSUBJI"])
        as_dict = finding.to_dict()["values"]["$missing"]["value"]
        self.assertIs(type(as_dict), list)
        self.assertEqual(as_dict, ["HLTSUBJI"])


if __name__ == "__main__":
    unittest.main()

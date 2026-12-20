"""Code-built rules exercising the list-operation rule integration:
``minus``/``intersect`` over literal and ``$id`` operands inside a
``Sensitivity: Dataset`` ``non_empty($id)`` presence Check (the
CORE-900001 shape), and the set-left ``does_not_contain`` leaf over a
``study_domains`` result (the CORE-900002 shape)."""

import unittest

import pyarrow as pa

from core_rs import BooleanLogic, Operator, Rule
from core_rs import operations as ops

from case_runner import table_with_attributes


def ts_table(parmcd, tsval):
    """A TS table carrying the scope attributes."""
    return table_with_attributes(
        pa.table(
            {
                "TSPARMCD": pa.array(parmcd, type=pa.string()),
                "TSVAL": pa.array(tsval, type=pa.string()),
            }
        ),
        name="ts",
        domain="TS",
        dataset_class="TRIAL DESIGN",
        file_name="ts.xpt",
    )


def wanted_rule(*, use_refs=False):
    """The CORE-900001 shape: the wanted list minus the collected
    params, and the empty-valued params intersected with wanted,
    guarded by two ``non_empty($id)`` presence leaves."""

    def ref(operation):
        return operation if use_refs else operation.id

    collected = ops.distinct("$collected", name="TSPARMCD")
    missing = ops.minus(
        "$missing",
        name=["B", "C", "A", "D"],
        subtract=ref(collected),
    )
    empty_vals = ops.distinct(
        "$empty_vals", name="TSPARMCD", filter={"TSVAL": ""}
    )
    empty = ops.intersect(
        "$empty",
        name=ref(empty_vals),
        subtract=["B", "C", "A", "D"],
    )
    return Rule.record_data(
        check=BooleanLogic.any(
            [
                Operator.non_empty(ref(missing)),
                Operator.non_empty(empty.id),
            ]
        ),
        message="wanted parameters",
        sensitivity="dataset",
        output_variables=[missing.id, ref(empty)],
        operations=[collected, missing, empty_vals, empty],
    )


class ListPresenceCheckTest(unittest.TestCase):
    def test_missing_and_empty_params_report_the_lists(self):
        # Collected A, B, C, X; empty-valued B and X; wanted B, C, A, D:
        # D is missing and B is empty, so the Check fails once as a
        # Dataset finding with no row origins.
        table = ts_table(["A", "B", "C", "X"], [None, "", "x", ""])
        string_result = wanted_rule().evaluate([table])
        result = wanted_rule(use_refs=True).evaluate([table])
        self.assertEqual(result.to_dict(), string_result.to_dict())
        self.assertEqual(result.status, "accepted")
        report = result.reports[0]
        self.assertEqual(report.outcome, "fail")
        (finding,) = report.findings
        self.assertEqual(finding.failing_row_numbers, ())
        self.assertEqual(finding.values["$missing"]["value"], ["D"])
        self.assertEqual(finding.values["$empty"]["value"], ["B"])

    def test_typed_empty_table_still_fails_once(self):
        # A zero-row table collects nothing: every wanted param is
        # missing and the list-scalar Check fails without row data.
        result = wanted_rule().evaluate([ts_table([], [])])
        self.assertEqual(result.status, "accepted")
        report = result.reports[0]
        self.assertEqual(report.outcome, "fail")
        (finding,) = report.findings
        self.assertEqual(finding.failing_row_numbers, ())
        self.assertEqual(
            finding.values["$missing"]["value"], ["B", "C", "A", "D"]
        )
        self.assertEqual(finding.values["$empty"]["value"], [])


class StudyDomainsCheckTest(unittest.TestCase):
    def rule(self):
        """The CORE-900002 shape: a ``does_not_contain`` set-left leaf
        over the submission's domain list."""
        return Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.equal_to("RACE", value=pa.scalar("MULTIPLE")),
                    Operator.does_not_contain_operation_list(
                        "$domains",
                        value="SUPPDM",
                        value_is_literal=True,
                    ),
                ]
            ),
            message="a MULTIPLE record requires a SUPPDM domain",
            sensitivity="record",
            output_variables=["RACE"],
            operations=[ops.study_domains("$domains")],
        )

    def test_missing_domain_fails_only_the_matching_row(self):
        dm = table_with_attributes(
            pa.table(
                {"RACE": pa.array(["MULTIPLE", "WHITE"], type=pa.string())}
            ),
            name="dm",
            domain="DM",
            dataset_class="SPECIAL PURPOSE",
            file_name="dm.xpt",
        )
        ae = table_with_attributes(
            pa.table({"AETERM": pa.array(["x"], type=pa.string())}),
            name="ae",
            domain="AE",
            dataset_class="EVENTS",
            file_name="ae.xpt",
        )
        result = self.rule().evaluate([dm, ae])
        self.assertEqual(result.status, "accepted")
        report = result.reports[0]
        # SUPPDM is not submitted: only the MULTIPLE row fails.
        (finding,) = report.findings
        self.assertEqual(finding.row_number, 1)
        self.assertEqual(finding.values["RACE"], "MULTIPLE")

    def test_submitted_domain_suppresses_the_finding(self):
        dm = table_with_attributes(
            pa.table(
                {"RACE": pa.array(["MULTIPLE", "WHITE"], type=pa.string())}
            ),
            name="dm",
            domain="DM",
            dataset_class="SPECIAL PURPOSE",
            file_name="dm.xpt",
        )
        suppdm = table_with_attributes(
            pa.table({"RDOMAIN": pa.array(["DM"], type=pa.string())}),
            name="suppdm",
            domain="SUPPDM",
            dataset_class="RELATIONSHIP",
            file_name="suppdm.xpt",
        )
        result = self.rule().evaluate([dm, suppdm])
        self.assertEqual(result.status, "accepted")
        report = result.reports[0]
        self.assertEqual(report.outcome, "pass")
        self.assertEqual(report.findings, ())


if __name__ == "__main__":
    unittest.main()

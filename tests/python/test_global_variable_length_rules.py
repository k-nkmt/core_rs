"""Public smoke tests for the ``Global Value Check with Variable
Metadata`` rule (CORE-900001, verbatim): each eligible dataset's
schema fields project into the variable-length summary, the three
``Operations`` aggregates fold across the whole submission, and
``Sensitivity: Group`` reports one group per failed variable — the
``Grouping_Variables`` key carried as projected text constants and
the contributor a `VariableFinding`, never a physical row."""

import unittest
from pathlib import Path

import pyarrow as pa

from core_rs import BooleanLogic, Operator, Rule, Scope, evaluate_rule
from core_rs import operations as ops

GLOBAL_LENGTH_RULE = (
    Path(__file__).resolve().parents[1]
    / "fixtures"
    / "global_variable_length"
    / "global_variable_length.yaml"
).read_text(encoding="utf-8")


def field(name, length=None):
    metadata = {} if length is None else {b"length": str(length).encode()}
    return pa.field(name, pa.string(), metadata=metadata)


def table(fields, columns, **attributes):
    metadata = {key.encode(): str(value).encode() for key, value in attributes.items()}
    return pa.Table.from_arrays(
        [pa.array(cells, type=pa.string()) for cells in columns],
        schema=pa.schema(fields, metadata=metadata),
    )


def sv_table():
    return table(
        [field("STUDYID", 3), field("SVZERO", 0), field("SVNOLEN")],
        [["S01", "S02"], ["", ""], ["", ""]],
        name="SV",
        domain="SV",
        dataset_kind="regular",
    )


def tv_table():
    return table(
        [field("STUDYID", 9), field("TVLOCAL", 1)],
        [["S1", "SÜXY"], ["", ""]],
        name="TV",
        domain="TV",
        dataset_kind="regular",
    )


class GlobalVariableLength(unittest.TestCase):
    def test_verbatim_grouped_schema_contributors(self):
        sv, tv = evaluate_rule(
            GLOBAL_LENGTH_RULE, [sv_table(), tv_table()]
        ).reports

        self.assertEqual((sv.status, sv.outcome), ("succeeded", "fail"))
        groups = sv.findings
        self.assertEqual(len(groups), 3)
        studyid, zero, nul = groups
        # The authored grouping order keys each group; the
        # positional entry id separates same-named sources.
        self.assertEqual(
            dict(studyid.key),
            {
                "variable_name": "STUDYID",
                "dataset_name": "SV",
                "filter_by_dataset": "0",
            },
        )
        # A schema-projection group carries no physical rows — only
        # the failed variable with the projected `$id` cells.
        self.assertEqual(studyid.contributors, ())
        (contributor,) = studyid.variable_contributors
        self.assertEqual(contributor.variable_name, "STUDYID")
        self.assertEqual(contributor.variable_order_number, 1)
        self.assertEqual(
            contributor.values["$max_variable_value_length"], 4
        )
        self.assertEqual(
            contributor.values["$global_min_variable_length"], 3
        )
        self.assertEqual(
            contributor.values["$global_max_variable_length"], 9
        )

        # `length: "0"` is a real declared zero, never a null.
        (contributor,) = zero.variable_contributors
        self.assertEqual(contributor.variable_name, "SVZERO")
        self.assertEqual(contributor.variable_order_number, 2)
        self.assertEqual(
            contributor.values["$global_min_variable_length"], 0
        )
        self.assertEqual(
            contributor.values["$global_max_variable_length"], 0
        )

        # No `length` metadata: the declared cells stay `None` while
        # the measured maximum is still a real `0`.
        (contributor,) = nul.variable_contributors
        self.assertEqual(contributor.variable_name, "SVNOLEN")
        self.assertEqual(contributor.variable_order_number, 3)
        self.assertIsNone(
            contributor.values["$global_min_variable_length"]
        )
        self.assertIsNone(
            contributor.values["$global_max_variable_length"]
        )
        self.assertEqual(
            contributor.values["$max_variable_value_length"], 0
        )

        self.assertEqual((tv.status, tv.outcome), ("succeeded", "fail"))
        (group,) = tv.findings
        self.assertEqual(dict(group.key)["dataset_name"], "TV")
        self.assertEqual(dict(group.key)["filter_by_dataset"], "1")
        (contributor,) = group.variable_contributors
        self.assertEqual(contributor.variable_name, "STUDYID")

        # `to_dict` keeps the group payload shape.
        payload = sv.to_dict()["findings"][0]
        self.assertEqual(payload["contributors"], [])
        self.assertEqual(
            payload["variable_contributors"][0]["values"][
                "$global_max_variable_length"
            ],
            9,
        )

    def test_programmatic_rule_matches_yaml(self):
        max_value = ops.max_variable_value_length("$max_variable_value_length")
        global_max = ops.global_max_variable_length("$global_max_variable_length")
        global_min = ops.global_min_variable_length("$global_min_variable_length")
        domain_label = ops.domain_label("$domain_label")
        check = BooleanLogic.any(
            [
                Operator.not_equal_to(global_max, column=global_min),
                BooleanLogic.all(
                    [
                        Operator.equal_to(
                            "variable_data_type", value=pa.scalar("Char")
                        ),
                        Operator.greater_than(max_value, value=pa.scalar(0)),
                        Operator.not_equal_to("variable_length", column=max_value),
                    ]
                ),
                BooleanLogic.all(
                    [
                        Operator.equal_to(
                            "variable_data_type", value=pa.scalar("Char")
                        ),
                        BooleanLogic.any(
                            [
                                Operator.equal_to(max_value, value=pa.scalar(0)),
                                Operator.empty(max_value),
                            ]
                        ),
                        Operator.not_equal_to("variable_length", value=pa.scalar(1)),
                    ]
                ),
            ]
        )
        rule = Rule.global_value_with_variable_metadata(
            check=check,
            message="Variable length differs across datasets or exceeds the maximum submitted value length.",
            rule_id="SYNTH-GVL-001",
            scope=Scope(domains_exclude=["SUPP--"]),
            output_variables=[
                "variable_name",
                max_value,
                global_min,
                global_max,
            ],
            operations=[max_value, global_max, global_min, domain_label],
            grouping_variables=["variable_name", "dataset_name", "filter_by_dataset"],
        )
        tables = [sv_table(), tv_table()]
        self.assertEqual(
            rule.evaluate(tables).to_dict(),
            evaluate_rule(GLOBAL_LENGTH_RULE, tables).to_dict(),
        )

    def test_excluded_entries_keep_skip(self):
        suppae = pa.table(
            {"DUMMY": pa.array([], type=pa.string())},
        ).replace_schema_metadata(
            {
                b"name": b"SUPPAE",
                b"domain": b"SUPPAE",
                b"dataset_kind": b"supplemental",
                b"parent_domain": b"AE",
            }
        )
        sv, _, suppae_report = evaluate_rule(
            GLOBAL_LENGTH_RULE, [sv_table(), tv_table(), suppae]
        ).reports
        self.assertEqual(sv.outcome, "fail")
        self.assertEqual(suppae_report.outcome, "skip")
        self.assertEqual(suppae_report.diagnostic.code, "out_of_scope")

    def test_single_table_submission_joins_the_global_inventory(self):
        (report,) = evaluate_rule(GLOBAL_LENGTH_RULE, [sv_table()]).reports
        self.assertEqual(report.status, "succeeded")
        self.assertEqual(report.outcome, "fail")
        self.assertEqual(len(report.findings), 2)


if __name__ == "__main__":
    unittest.main()

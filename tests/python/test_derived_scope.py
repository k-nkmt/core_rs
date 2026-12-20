"""Derived ``Scope.Domains`` selectors and ``include_split_datasets``:
the declared ``dataset_kind``/``parent_domain`` schema attributes
drive SUPP--/AP--/split applicability and `Use Case` resolution.
``Operations.study_domains`` instead reads each submitted domain directly."""

import unittest

import pyarrow as pa

from core_rs import (
    BooleanLogic,
    Operations,
    Operator,
    ReferenceData,
    Rule,
    Scope,
    ScopeContext,
    evaluate_rule,
)

from case_runner import table_with_attributes


def _yaml(domains, use_case=None):
    """A Record Data rule checking ``FLAG equal_to 1``; `domains` is
    the ``Scope.Domains`` mapping body."""
    use_case_line = f"\n  Use Case: {use_case}" if use_case else ""
    return f"""\
Core: {{Id: DERIVED01, Status: Draft, Version: "1"}}
Description: a test rule
Authorities:
  - Organization: Example
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {{Include: [ALL]}}
  Domains:
{domains}{use_case_line}
Outcome:
  Message: matched
Check:
  all:
    - name: FLAG
      operator: equal_to
      value: 1
"""


def _table(**attributes):
    return table_with_attributes(
        pa.table({"FLAG": pa.array([0, 1])}), **attributes
    )


def _outcomes(result):
    return [(report.status, report.outcome) for report in result.reports]


class DerivedDomainSelectors(unittest.TestCase):
    def test_supp_selector_matches_kind_not_name(self):
        """``SUPP--`` selects the declared `supplemental` kind — a
        regular dataset named SUPPAE is out of scope, a supplemental
        dataset with any name applies, an undeclared kind simply
        never matches and is out of scope too."""
        tables = [
            _table(name="SUPPAE", domain="SUPPAE", dataset_kind="regular"),
            _table(name="WHATEVER", dataset_kind="supplemental"),
            _table(),
        ]
        result = evaluate_rule(_yaml("    Include: [SUPP--]"), tables)
        self.assertEqual(result.status, "accepted")
        self.assertEqual(
            _outcomes(result),
            [
                ("succeeded", "skip"),
                ("succeeded", "fail"),
                ("succeeded", "skip"),
            ],
        )
        self.assertEqual(
            result.reports[2].diagnostic.code, "out_of_scope"
        )
        self.assertEqual(result.reports[2].diagnostic.path, "Scope.Domains")
        self.assertEqual(result.reports[1].finding_count, 1)

    def test_split_flag_selects_and_excludes(self):
        """`include_split_datasets: true` with no include selects split
        datasets only; `false` under `ALL` excludes them."""
        tables = [
            _table(domain="AE", dataset_kind="regular"),
            _table(dataset_kind="split"),
            _table(dataset_kind="associated_persons_split"),
        ]
        result = evaluate_rule(
            _yaml("    include_split_datasets: true"), tables
        )
        self.assertEqual(
            _outcomes(result),
            [("succeeded", "skip"), ("succeeded", "fail"), ("succeeded", "fail")],
        )
        result = evaluate_rule(
            _yaml("    Include: [ALL]\n    include_split_datasets: false"),
            tables,
        )
        self.assertEqual(
            _outcomes(result),
            [("succeeded", "fail"), ("succeeded", "skip"), ("succeeded", "skip")],
        )

    def test_built_scope_flag(self):
        """The `Scope` keyword carries the same flag."""
        tables = [
            _table(domain="AE", dataset_kind="regular"),
            _table(dataset_kind="split"),
        ]
        for flag, expected in (
            (True, [("succeeded", "skip"), ("succeeded", "fail")]),
            (False, [("succeeded", "fail"), ("succeeded", "skip")]),
        ):
            rule = Rule.record_data(
                check=BooleanLogic.all(
                    [Operator.equal_to("FLAG", value=pa.scalar(1))]
                ),
                message="matched",
                sensitivity="record",
                scope=Scope(
                    classes_include=["ALL"],
                    include_split_datasets=flag,
                ),
            )
            self.assertEqual(_outcomes(rule.evaluate(tables)), expected)

    def test_use_case_resolves_parent_domain(self):
        """A supplemental dataset's `Use Case` verdict reads its
        `parent_domain`, not its own SUPP-prefixed domain."""
        references = ReferenceData(
            scope_context=ScopeContext.tig("sdtm")
        )
        tables = [
            _table(
                domain="SUPPAE",
                dataset_kind="supplemental",
                parent_domain="AE",
            ),
            _table(
                domain="SUPPMB",
                dataset_kind="supplemental",
                parent_domain="MB",
            ),
            _table(dataset_kind="supplemental"),
        ]
        result = evaluate_rule(
            _yaml("    Include: [ALL]", use_case="INDH"),
            tables,
            references=references,
        )
        self.assertEqual(
            _outcomes(result),
            [
                ("succeeded", "fail"),
                ("succeeded", "skip"),
                ("succeeded", "skip"),
            ],
        )
        # No declared parent: the entry belongs to no use-case domain
        # list — out of scope, never incomplete.
        self.assertEqual(
            result.reports[2].diagnostic.code, "out_of_scope"
        )
        self.assertEqual(result.reports[2].diagnostic.path, "Scope.Use Case")

    def test_dataset_kind_rejects_unknown_values(self):
        """An unrecognized `dataset_kind` is a `ValueError` before any
        evaluation — never silently treated as regular."""
        tables = [_table(domain="AE", dataset_kind="bogus")]
        with self.assertRaises(ValueError):
            evaluate_rule(_yaml("    Include: [ALL]"), tables)
        with self.assertRaises(ValueError):
            Operations.study_domains(tables)

    def test_scope_flag_must_be_bool(self):
        with self.assertRaises(TypeError):
            Scope(include_split_datasets="true")


class StudyDomainsSubmission(unittest.TestCase):
    def test_declared_domain_first_appearance(self):
        ae = _table(domain="AE")
        supp = _table(domain="SUPPLB", dataset_kind="supplemental", parent_domain="LB")
        split = _table(domain="AE", dataset_kind="split")
        self.assertEqual(Operations.study_domains([ae, supp, split]), ["AE", "SUPPLB"])

    def test_derived_parent_does_not_substitute_for_missing_domain(self):
        split = _table(dataset_kind="split", parent_domain="DM")
        with self.assertRaises(ValueError):
            Operations.study_domains([split])


if __name__ == "__main__":
    unittest.main()

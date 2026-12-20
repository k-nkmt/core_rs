"""`Scope.Use Case` applicability under a declared `ScopeContext`."""

import unittest

import pyarrow as pa

from core_rs import (
    BooleanLogic,
    Operator,
    ReferenceData,
    Rule,
    Scope,
    ScopeContext,
    evaluate_rule,
)

from case_runner import table_with_attributes


def _yaml(use_case):
    """A Record Data rule checking ``FLAG equal_to 1`` with `use_case`
    as the raw ``Scope.Use Case`` value."""
    return f"""\
Core: {{Id: USECASE01, Status: Draft, Version: "1"}}
Description: a test rule
Authorities:
  - Organization: Example
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{Include: [ALL]}}
  Use Case: {use_case}
Outcome:
  Message: matched
Check:
  all:
    - name: FLAG
      operator: equal_to
      value: 1
"""


def _built(use_cases):
    """The `Rule.record_data` counterpart of `_yaml`."""
    return Rule.record_data(
        check=BooleanLogic.all([Operator.equal_to("FLAG", value=pa.scalar(1))]),
        message="matched",
        sensitivity="record",
        scope=Scope(
            classes_include=["ALL"],
            domains_include=["ALL"],
            use_cases=use_cases,
        ),
    )


def _tables():
    """IE (in the SDTM `INDH` list) and ES (in `PROD`) tables."""
    flag = pa.table({"FLAG": pa.array([0, 1])})
    return [
        table_with_attributes(flag, domain="IE", dataset_class="FINDINGS"),
        table_with_attributes(flag, domain="ES", dataset_class="FINDINGS"),
    ]


def _outcomes(result):
    return [(report.status, report.outcome) for report in result.reports]


class ScopeUseCase(unittest.TestCase):
    def test_built_and_yaml_equivalent_under_tig(self):
        """`INDH` under a TIG `sdtm` context applies to IE and skips
        ES — identically for the built `Scope` and the YAML key."""
        references = ReferenceData(scope_context=ScopeContext.tig("sdtm"))
        expected = [("succeeded", "fail"), ("succeeded", "skip")]
        for result in (
            evaluate_rule(_yaml("INDH"), _tables(), references=references),
            _built(["INDH"]).evaluate(_tables(), references=references),
        ):
            self.assertEqual(result.status, "accepted")
            self.assertEqual(_outcomes(result), expected)
            skip = result.reports[1]
            self.assertEqual(skip.diagnostic.code, "out_of_scope")
            self.assertEqual(skip.diagnostic.path, "Scope.Use Case")
            self.assertEqual(result.reports[0].finding_count, 1)

    def test_default_context_unaffected(self):
        """Without a `ScopeContext` — and with an empty
        `ReferenceData` — `Use Case` never constrains."""
        expected = [("succeeded", "fail"), ("succeeded", "fail")]
        for references in (None, ReferenceData(), ReferenceData(scope_context=ScopeContext())):
            for result in (
                evaluate_rule(_yaml("INDH"), _tables(), references=references),
                _built(["INDH"]).evaluate(_tables(), references=references),
            ):
                self.assertEqual(_outcomes(result), expected)

    def test_use_case_union(self):
        references = ReferenceData(scope_context=ScopeContext.tig("sdtm"))
        result = evaluate_rule(_yaml("INDH, PROD"), _tables(), references=references)
        self.assertEqual(
            _outcomes(result), [("succeeded", "fail"), ("succeeded", "fail")]
        )

    def test_missing_tig_substandard_is_incomplete(self):
        """A declared TIG context with no substandard cannot decide
        applicability — `incomplete` for both entry points."""
        references = ReferenceData(scope_context=ScopeContext.tig())
        for result in (
            evaluate_rule(_yaml("INDH"), _tables(), references=references),
            _built(["INDH"]).evaluate(_tables(), references=references),
        ):
            self.assertEqual(result.status, "accepted")
            self.assertEqual(
                _outcomes(result),
                [("incomplete", None), ("incomplete", None)],
            )
            self.assertEqual(
                result.reports[0].diagnostic.code, "missing_scope_attribute"
            )
            self.assertEqual(result.reports[0].diagnostic.path, "Scope.Use Case")

    def test_definition_errors(self):
        """Unknown and blank tokens are definition errors, before any
        table read — on both entry points."""
        for yaml in (_yaml("UNKNOWN"), _yaml('"INDH, "')):
            result = evaluate_rule(yaml, _tables())
            self.assertEqual(result.status, "error")
            self.assertEqual(result.diagnostic.path, "Scope.Use Case")
            self.assertEqual(result.reports, ())
        for use_cases in (["UNKNOWN"], []):
            result = _built(use_cases).evaluate(_tables())
            self.assertEqual(result.status, "error")
            self.assertEqual(result.diagnostic.path, "Scope.Use Case")
            self.assertEqual(result.reports, ())

    def test_scope_context_substandard_validation(self):
        """Substandard names are case-insensitive; unknown values raise."""
        for name in ("sdtm", "SDTM", "Send", "ADAM", "cdash"):
            context = ScopeContext.tig(name)
            self.assertIsInstance(context, ScopeContext)
        with self.assertRaises(ValueError):
            ScopeContext.tig("bogus")


if __name__ == "__main__":
    unittest.main()

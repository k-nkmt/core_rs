"""Public ``evaluate_rule`` submission acceptance tests for the
adopted ``Child: true`` ``Match Datasets`` shape (CORE-900001): a
populated ``IDVARVAL`` compares against the cell ``IDVAR`` names in
the first declared ``RDOMAIN`` parent for the same study and
subject — a value with no equal parent cell is the finding, and a
missing referenced column never fails."""

import unittest

import pyarrow as pa

from core_rs import BasicMatch, BooleanLogic, Operator, Rule, Scope, evaluate_rule

from case_runner import submission


# The pinned CORE-900001 rule, reduced to its checked shape.
CHILD_LINK_RULE = """\
Check:
  all:
    - name: IDVAR
      operator: non_empty
    - name: IDVARVAL
      operator: non_empty
    - name: IDVARVAL
      operator: not_equal_to
      type_insensitive: true
      value: IDVAR
      value_is_reference: true
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Match Datasets:
  - Name: SUPP--
    Child: true
    Keys:
      - USUBJID
  - Name: CO
    Child: true
    Keys:
      - USUBJID
  - Name: RELREC
    Child: true
    Keys:
      - USUBJID
Outcome:
  Message: IDVARVAL does not equal a value of the variable referenced
    by IDVAR where domain is equal to RDOMAIN.
  Output Variables:
    - RDOMAIN
    - IDVAR
    - IDVARVAL
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - SPECIAL PURPOSE
      - RELATIONSHIP
  Domains:
    Include:
      - CO
      - SUPP--
      - RELREC
  Use Case: NONCLIN, INDH, PROD
Sensitivity: Record
"""

SUPPLB = {
    "dataset_id": "supplb-id",
    "name": "SUPPLB",
    "domain": "SUPPLB",
    "dataset_class": "SPECIAL PURPOSE",
    "dataset_kind": "supplemental",
    "parent_domain": "LB",
}
LB = {
    "dataset_id": "lb-id",
    "name": "LB",
    "domain": "LB",
    "dataset_class": "FINDINGS",
}


def supplb_table(idvar, idvarvals):
    return pa.table(
        {
            "STUDYID": pa.array(["S1"] * len(idvarvals), type=pa.string()),
            "USUBJID": pa.array(["01"] * len(idvarvals), type=pa.string()),
            "RDOMAIN": pa.array(["LB"] * len(idvarvals), type=pa.string()),
            "IDVAR": pa.array([idvar] * len(idvarvals), type=pa.string()),
            "IDVARVAL": pa.array(idvarvals, type=pa.string()),
        }
    )


def lb_table():
    return pa.table(
        {
            "STUDYID": pa.array(["S1", "S1"], type=pa.string()),
            "USUBJID": pa.array(["01", "01"], type=pa.string()),
            "LBSEQ": pa.array([1, 2], type=pa.int64()),
        }
    )


class ChildMatchTest(unittest.TestCase):
    def test_absent_parent_value_reports_the_child_row(self):
        """The `LBSEQ` parent column holds `1`/`2`: the `320`
        reference reports its own child row with the reference
        outputs, while the matching `1` passes."""
        tables = submission(
            {
                "supplb-id": supplb_table("LBSEQ", ["320", "1"]),
                "lb-id": lb_table(),
            },
            SUPPLB,
            LB,
        )
        supplb, _lb = evaluate_rule(CHILD_LINK_RULE, tables).reports
        self.assertEqual((supplb.status, supplb.outcome), ("succeeded", "fail"))
        self.assertEqual([f.row_number for f in supplb.findings], [1])
        finding = supplb.findings[0]
        self.assertEqual(finding.values["RDOMAIN"], "LB")
        self.assertEqual(finding.values["IDVAR"], "LBSEQ")
        self.assertEqual(finding.values["IDVARVAL"], "320")

    def test_programmatic_child_match_rejects_duplicate_names(self):
        rule = Rule.record_data(
            check=BooleanLogic.all([Operator.non_empty("IDVARVAL")]),
            message="child reference missing",
            sensitivity="record",
            basic_match=BasicMatch.child(
                ["SUPP--", "SUPP--"], [("USUBJID", "USUBJID")]
            ),
        )
        report = rule.evaluate(
            submission({"supplb-id": supplb_table("LBSEQ", ["1"])}, SUPPLB)
        )
        self.assertEqual(report.status, "unsupported")
        self.assertEqual(report.diagnostic.code, "unsupported_definition")
        self.assertEqual(report.diagnostic.path, "Match Datasets[0].Name")
        self.assertEqual(report.reports, ())

    def test_programmatic_child_match_rejects_unimplemented_keys(self):
        rule = Rule.record_data(
            check=BooleanLogic.all([Operator.non_empty("IDVARVAL")]),
            message="child reference missing",
            sensitivity="record",
            scope=Scope(
                classes_include=["SPECIAL PURPOSE", "RELATIONSHIP"],
                domains_include=["CO", "SUPP--", "RELREC"],
            ),
            basic_match=BasicMatch.child(
                ["SUPP--", "CO", "RELREC"], [("NOSUCH", "NOSUCH")]
            ),
            output_variables=["RDOMAIN", "IDVAR", "IDVARVAL"],
        )
        report = rule.evaluate(
            submission(
                {
                    "supplb-id": supplb_table("LBSEQ", ["1"]),
                    "lb-id": lb_table(),
                },
                SUPPLB,
                LB,
            )
        )
        self.assertEqual(report.status, "unsupported")
        self.assertEqual(report.diagnostic.code, "unsupported_definition")
        self.assertEqual(report.diagnostic.path, "Match Datasets[0].Keys")
        self.assertEqual(report.reports, ())

    def test_programmatic_child_match_matches_yaml(self):
        yaml = """\
Check:
  all:
    - name: IDVARVAL
      operator: non_empty
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Match Datasets:
  - Name: SUPP--
    Child: true
    Keys:
      - USUBJID
  - Name: CO
    Child: true
    Keys:
      - USUBJID
  - Name: RELREC
    Child: true
    Keys:
      - USUBJID
Outcome:
  Message: child reference missing
  Output Variables: [RDOMAIN, IDVAR, IDVARVAL]
Rule Type: Record Data
Scope:
  Classes: {Include: [SPECIAL PURPOSE, RELATIONSHIP]}
  Domains: {Include: [CO, SUPP--, RELREC]}
Sensitivity: Record
"""
        rule = Rule.record_data(
            check=BooleanLogic.all([Operator.non_empty("IDVARVAL")]),
            message="child reference missing",
            sensitivity="record",
            rule_id="CORE-900001",
            scope=Scope(
                classes_include=["SPECIAL PURPOSE", "RELATIONSHIP"],
                domains_include=["CO", "SUPP--", "RELREC"],
            ),
            basic_match=BasicMatch.child(
                ["SUPP--", "CO", "RELREC"], [("USUBJID", "USUBJID")]
            ),
            output_variables=["RDOMAIN", "IDVAR", "IDVARVAL"],
        )
        tables = submission(
            {
                "supplb-id": supplb_table("LBSEQ", ["320", "1"]),
                "lb-id": lb_table(),
            },
            SUPPLB,
            LB,
        )
        self.assertEqual(
            rule.evaluate(tables).to_dict(), evaluate_rule(yaml, tables).to_dict()
        )

    def test_unknown_referenced_column_never_fails(self):
        """An `IDVAR` naming no parent column yields no comparison —
        the row passes rather than reporting a mismatch."""
        tables = submission(
            {
                "supplb-id": supplb_table("NOSUCHCOL", ["5"]),
                "lb-id": lb_table(),
            },
            SUPPLB,
            LB,
        )
        supplb_report, _lb = evaluate_rule(CHILD_LINK_RULE, tables).reports
        self.assertEqual(
            (supplb_report.status, supplb_report.outcome), ("succeeded", "pass")
        )
        self.assertEqual(supplb_report.findings, ())


if __name__ == "__main__":
    unittest.main()

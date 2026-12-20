"""Public ``evaluate_rule`` submission acceptance tests for the
adopted basic ``Match Datasets`` shape: a ``Record Data`` rule with
``Sensitivity: Record`` joining the target to one named dataset
(synthetic death-flag match fixture), and the Left join ``None`` for an unmatched row's
right-side output."""

import unittest

import pyarrow as pa

from core_rs import _evaluate_rule_with_match_origins, evaluate_rule

from case_runner import submission, table_with_attributes
from cases.fixtures import SSSTRESC_DTHFL_RULE, DM, SS


# The pinned synthetic SS/DM death-flag match fixture.
# A Left join failing every row, to expose the unmatched row's
# right-side output as ``None``.
LEFT_JOIN_RULE = """\
Check:
  all:
    - name: USUBJID
      operator: exists
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Match Datasets:
  - Keys:
      - USUBJID
    Join Type: LEFT
    Name: SS
Outcome:
  Message: msg
  Output Variables:
    - SSTESTCD
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - DM
Sensitivity: Record
"""

# A plain Record Data rule without a match.
PLAIN_RULE = """\
Check:
  all:
    - name: AGE
      operator: equal_to
      value: 20
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Outcome:
  Message: msg
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - DM
Sensitivity: Record
"""


def dm_table():
    return pa.table(
        {
            "USUBJID": pa.array(["A", "B", "C", "D"], type=pa.string()),
            "DTHFL": pa.array([None, "N", "Y", "N"], type=pa.string()),
        }
    )


def ss_table():
    return pa.table(
        {
            "USUBJID": pa.array(["A", "B", "C", "D"], type=pa.string()),
            "SSTESTCD": pa.array(
                ["DEATH", "DEATH", "DEATH", "DEATH"], type=pa.string()
            ),
            "SSSTRESC": pa.array(
                ["DEAD", "DEAD", "DEAD", "ALIVE"], type=pa.string()
            ),
        }
    )


class BasicMatchTest(unittest.TestCase):
    def test_inner_match(self):
        tables = submission(
            {"dm-id": dm_table(), "ss-id": ss_table()}, DM, SS
        )
        dm, ss = evaluate_rule(SSSTRESC_DTHFL_RULE, tables).reports
        self.assertEqual((dm.status, dm.outcome), ("succeeded", "fail"))
        self.assertEqual(ss.outcome, "skip")
        findings = dm.findings
        self.assertEqual(len(findings), 2)
        # Findings carry the target's one-based row numbers and the
        # joined output values; matched-row positions stay internal.
        for index, finding in enumerate(findings):
            self.assertEqual(finding.row_number, index + 1)
            self.assertEqual(finding.values["SSTESTCD"], "DEATH")
            self.assertEqual(finding.values["SSSTRESC"], "DEAD")
        self.assertEqual(
            [f.values["DTHFL"] for f in findings], [None, "N"]
        )

    def test_matched_origins_are_available_without_changing_public_report(self):
        tables = submission(
            {"dm-id": dm_table(), "ss-id": ss_table().take(pa.array([2, 0, 3, 1]))},
            DM,
            SS,
        )
        result, origins = _evaluate_rule_with_match_origins(SSSTRESC_DTHFL_RULE, tables)
        self.assertEqual(
            [tuple(origin) for origin in origins],
            [(0, 0, 1, 2), (0, 1, 1, 4)],
        )
        self.assertEqual(result.to_dict(), evaluate_rule(SSSTRESC_DTHFL_RULE, tables).to_dict())

    def test_left_join_unmatched_row_reports_none(self):
        tables = submission(
            {
                "dm-id": dm_table(),
                "ss-id": pa.table(
                    {"USUBJID": pa.array(["A", "B"], type=pa.string()),
                     "SSTESTCD": pa.array(["DEATH", "DEATH"], type=pa.string())}
                ),
            },
            DM,
            SS,
        )
        dm, ss = evaluate_rule(LEFT_JOIN_RULE, tables).reports
        self.assertEqual((dm.status, dm.outcome), ("succeeded", "fail"))
        self.assertEqual(
            [f.row_number for f in dm.findings], [1, 2, 3, 4]
        )
        # Unmatched rows report the right-declared output as null.
        self.assertEqual(
            [f.values["SSTESTCD"] for f in dm.findings],
            ["DEATH", "DEATH", None, None],
        )

    def test_nonempty_disjoint_keys_report_no_matched_rows(self):
        # An inner join over populated tables with no common key pair
        # yields no joined rows — a `skip` distinct from empty input.
        tables = submission(
            {
                "dm-id": pa.table(
                    {"USUBJID": pa.array(["A", "B"], type=pa.string()),
                     "DTHFL": pa.array([None, "N"], type=pa.string())}
                ),
                "ss-id": pa.table(
                    {"USUBJID": pa.array(["X", "Y"], type=pa.string()),
                     "SSTESTCD": pa.array(["DEATH", "DEATH"], type=pa.string()),
                     "SSSTRESC": pa.array(["DEAD", "DEAD"], type=pa.string())}
                ),
            },
            DM,
            SS,
        )
        dm, ss = evaluate_rule(SSSTRESC_DTHFL_RULE, tables).reports
        self.assertEqual((dm.status, dm.outcome), ("succeeded", "skip"))
        self.assertEqual(dm.diagnostic.code, "no_matched_rows")
        self.assertEqual(dm.findings, ())

    def test_non_match_finding_values_only(self):
        result = evaluate_rule(
            PLAIN_RULE,
            [table_with_attributes(
                pa.table({"AGE": pa.array([20, 21], type=pa.int64())}),
                domain="DM",
            )],
        )
        (report,) = result.reports
        self.assertEqual(report.outcome, "fail")
        for finding in report.findings:
            self.assertEqual(set(finding.values), set())
            self.assertGreater(finding.row_number, 0)


if __name__ == "__main__":
    unittest.main()

"""Public ``evaluate_rule`` submission acceptance tests for the
adopted ``RELREC``/``Wildcard`` ``Match Datasets`` pairing
(CORE-900001): relation rows pair on
``(STUDYID, USUBJID, RELID)`` from ``RDOMAIN = <target>`` to
``RDOMAIN = <wildcard>``, and matched findings report the actual
wildcard-domain row."""

import unittest

import pyarrow as pa

from core_rs import evaluate_rule

from case_runner import submission


# The pinned CORE-900001 rule, reduced to its checked shape.
RELREC_CATEGORY_RULE = """\
Check:
  all:
    - name: PPCAT
      operator: non_empty
    - name: PPCAT
      operator: not_equal_to
      value: RELREC.PCTEST
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: test
Executability: Partially Executable - Possible Underreporting
Authorities:
  - Organization: FDA
Match Datasets:
  - Name: RELREC
    Wildcard: PC
Outcome:
  Message: PPCAT does not match a Test Name (PCTEST) in the PC dataset.
  Output Variables:
    - PPCAT
    - RELREC.PCTEST
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - FINDINGS
  Domains:
    Include:
      - PP
Sensitivity: Record
"""

PP = {"dataset_id": "pp-id", "domain": "PP", "dataset_class": "FINDINGS"}
PC = {
    "dataset_id": "pc-id",
    "name": "PC",
    "domain": "PC",
    "dataset_class": "FINDINGS",
}
RELREC = {"dataset_id": "relrec-id", "name": "RELREC", "domain": "RELREC"}


def pp_table():
    return pa.table(
        {
            "STUDYID": pa.array(["S1", "S1"], type=pa.string()),
            "USUBJID": pa.array(["01", "02"], type=pa.string()),
            "PPSEQ": pa.array([1, 2], type=pa.int64()),
            "PPCAT": pa.array(["DRUGX", "DRUGX"], type=pa.string()),
        }
    )


def pc_table():
    return pa.table(
        {
            "STUDYID": pa.array(["S1", "S1"], type=pa.string()),
            "USUBJID": pa.array(["01", "02"], type=pa.string()),
            "PCSEQ": pa.array([9, 10], type=pa.int64()),
            "PCTEST": pa.array(["StudyDrug", "DRUGX"], type=pa.string()),
        }
    )


def relrec_table():
    return pa.table(
        {
            "STUDYID": pa.array(["S1"] * 4, type=pa.string()),
            "USUBJID": pa.array(["01", "01", "02", "02"], type=pa.string()),
            "RELID": pa.array(["1", "1", "1", "1"], type=pa.string()),
            "RDOMAIN": pa.array(["PP", "PC", "PP", "PC"], type=pa.string()),
            "IDVAR": pa.array(
                ["PPSEQ", "PCSEQ", "PPSEQ", "PCSEQ"], type=pa.string()
            ),
            "IDVARVAL": pa.array(
                ["1", "9", "2", "10"], type=pa.string()
            ),
        }
    )


class RelrecMatchTest(unittest.TestCase):
    def test_linked_pc_pairs_report_actual_origins(self):
        """Only subject `01` mismatches the linked `PCTEST`: one
        finding at the PP row reading the paired PC row's values —
        RELREC rows never appear as origins or values."""
        tables = submission(
            {
                "pp-id": pp_table(),
                "pc-id": pc_table(),
                "relrec-id": relrec_table(),
            },
            PP,
            PC,
            RELREC,
        )
        pp, _pc, _relrec = evaluate_rule(RELREC_CATEGORY_RULE, tables).reports
        self.assertEqual((pp.status, pp.outcome), ("succeeded", "fail"))
        self.assertEqual([f.row_number for f in pp.findings], [1])
        finding = pp.findings[0]
        self.assertEqual(finding.values["PPCAT"], "DRUGX")
        self.assertEqual(finding.values["RELREC.PCTEST"], "StudyDrug")

    def test_no_applicable_edges_skips(self):
        """A provided RELREC with no matching edges evaluates and
        skips with `no_matched_rows`."""
        tables = submission(
            {
                "pp-id": pp_table(),
                "pc-id": pc_table(),
                "relrec-id": relrec_table().filter(
                    pa.array([False] * 4)
                ),
            },
            PP,
            PC,
            RELREC,
        )
        pp, _pc, _relrec = evaluate_rule(RELREC_CATEGORY_RULE, tables).reports
        self.assertEqual((pp.status, pp.outcome), ("succeeded", "skip"))
        self.assertEqual(pp.diagnostic.code, "no_matched_rows")


if __name__ == "__main__":
    unittest.main()

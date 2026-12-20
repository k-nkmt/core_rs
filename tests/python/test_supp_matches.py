"""Public ``evaluate_rule`` submission acceptance tests for the
adopted ``SUPP<domain>`` ``Match Datasets`` pivot (CORE-900001):
``RDOMAIN``-matching qualifier rows link on study, subject, and a
dynamic ``IDVAR``/``IDVARVAL`` pair; consumed ``QNAM`` values project
onto the parent rows, and a ``not_exists``-guarded absence reports
``Not in dataset``."""

import unittest

import pyarrow as pa

from core_rs import evaluate_rule

from case_runner import submission


# The pinned CORE-900001 rule, reduced to its checked shape.
SUPP_QNAM_LINK_RULE = """\
Check:
  all:
    - name: AETERM
      operator: non_empty
    - any:
      - name: AETRTEM
        operator: not_exists
      - name: AETRTEM
        operator: empty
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
    Name: SUPPAE
Outcome:
  Message: Missing treatment-emergent flag (AETRTEM) for the Adverse Event.
  Output Variables:
    - AETERM
    - AESTDTC
    - AETRTEM
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - EVENTS
  Domains:
    Include:
      - AE
Sensitivity: Record
"""

AE = {"dataset_id": "ae-id", "domain": "AE", "dataset_class": "EVENTS"}
SUPPAE = {
    "dataset_id": "suppae-id",
    "name": "SUPPAE",
    "dataset_kind": "supplemental",
    "parent_domain": "AE",
}


def ae_table():
    """Two populated-AETERM rows; a populated flag is the violation."""
    return pa.table(
        {
            "STUDYID": pa.array(["S1", "S1"], type=pa.string()),
            "USUBJID": pa.array(["01", "02"], type=pa.string()),
            "DOMAIN": pa.array(["AE", "AE"], type=pa.string()),
            "AETERM": pa.array(["HEADACHE", "NAUSEA"], type=pa.string()),
            "AESEQ": pa.array([1, 2], type=pa.int64()),
            "AESTDTC": pa.array(
                ["2020-01-01", "2020-01-02"], type=pa.string()
            ),
        }
    )


def supp_table(rows):
    """Rows are ``(STUDYID, USUBJID, RDOMAIN, QNAM, QVAL, IDVAR,
    IDVARVAL)`` tuples."""
    columns = list(zip(*rows)) if rows else [[]] * 7
    names = [
        "STUDYID",
        "USUBJID",
        "RDOMAIN",
        "QNAM",
        "QVAL",
        "IDVAR",
        "IDVARVAL",
    ]
    return pa.table(
        {
            name: pa.array(list(column), type=pa.string())
            for name, column in zip(names, columns)
        }
    )


class SuppMatchTest(unittest.TestCase):
    def test_linked_flag_passes_and_null_flag_finds(self):
        """Subject `01` links `AETRTEM = "Y"` through
        `IDVARVAL "01.0"` against the `Int64` `AESEQ`; subject `02`
        reads a null flag — the violation — at its own coordinates."""
        tables = submission(
            {
                "ae-id": ae_table(),
                "suppae-id": supp_table(
                    [
                        ("S1", "01", "AE", "AETRTEM", "Y", "AESEQ", "01.0"),
                        ("S1", "99", "AE", "AETRTEM", "Y", None, None),
                    ]
                ),
            },
            AE,
            SUPPAE,
        )
        ae, _suppae = evaluate_rule(SUPP_QNAM_LINK_RULE, tables).reports
        self.assertEqual((ae.status, ae.outcome), ("succeeded", "fail"))
        self.assertEqual([f.row_number for f in ae.findings], [2])
        finding = ae.findings[0]
        self.assertEqual(finding.values["AETERM"], "NAUSEA")
        # A declared qualifier with no linked value is a typed null.
        self.assertIsNone(finding.values["AETRTEM"])

    def test_undeclared_qualifier_reports_not_in_dataset(self):
        """No `AETRTEM` qualifier row: the guard conditions hold for
        every populated row and the output carries the sentinel."""
        tables = submission(
            {
                "ae-id": ae_table(),
                "suppae-id": supp_table(
                    [("S1", "01", "AE", "SPONSORVAR", "V", None, None)]
                ),
            },
            AE,
            SUPPAE,
        )
        ae, _suppae = evaluate_rule(SUPP_QNAM_LINK_RULE, tables).reports
        self.assertEqual((ae.status, ae.outcome), ("succeeded", "fail"))
        self.assertEqual([f.row_number for f in ae.findings], [1, 2])
        self.assertEqual(
            [f.values["AETRTEM"] for f in ae.findings],
            ["Not in dataset", "Not in dataset"],
        )

    def test_non_supplemental_right_entry_is_unresolved(self):
        """A `SUPPAE` inventory name without the supplemental kind
        and matching parent domain never loads the table."""
        regular = {"dataset_id": "suppae-id", "name": "SUPPAE"}
        tables = submission(
            {"ae-id": ae_table(), "suppae-id": supp_table([])},
            AE,
            regular,
        )
        ae, _suppae = evaluate_rule(SUPP_QNAM_LINK_RULE, tables).reports
        self.assertEqual(ae.status, "incomplete")
        self.assertEqual(ae.diagnostic.code, "unresolved_reference")


if __name__ == "__main__":
    unittest.main()

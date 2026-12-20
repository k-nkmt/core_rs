"""Public smoke test for the CORE-900001 joined trial-arm order
rule — the ``distinct`` ``$id`` declared in ``Output Variables``
projects the arm's typed TA ``TAETORD`` set as a Python list."""

import unittest

import pyarrow as pa

from core_rs import evaluate_rule

from case_runner import submission

RULE_YAML = """\
Core: {Id: CORE-900001, Version: "1", Status: Draft}
Description: trial-arm order smoke
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Check:
  any:
    - all:
        - name: TAETORD
          operator: exists
        - name: TAETORD
          operator: is_not_contained_by
          value: $ta_taetord_for_arm
    - all:
        - name: TAETORD
          operator: exists
        - name: TAETORD
          operator: is_not_ordered_set
          value: [USUBJID]
Match Datasets:
  - Join Type: Left
    Keys: [USUBJID]
    Name: DM
Operations:
  - domain: TA
    group: [ARM]
    id: $ta_taetord_for_arm
    name: TAETORD
    operator: distinct
Outcome:
  Message: bad order
  Output Variables: [USUBJID, TAETORD, ARM, $ta_taetord_for_arm]
Rule Type: Record Data
Scope:
  Classes: {Include: [ALL]}
  Domains: {Exclude: [TA, DM]}
Sensitivity: Record
"""

AE = {"dataset_id": "ae-id", "domain": "AE", "dataset_class": "EVENTS"}
DM = {"dataset_id": "dm-id", "name": "DM", "domain": "DM",
      "dataset_class": "SPECIAL PURPOSE"}
TA = {"dataset_id": "ta-id", "domain": "TA", "dataset_class": "TRIAL DESIGN"}


def ae_table():
    return pa.table(
        {
            "USUBJID": pa.array(["A", "A"], type=pa.string()),
            "TAETORD": pa.array([1, 9], type=pa.int64()),
        }
    )


def dm_table():
    return pa.table(
        {
            "USUBJID": pa.array(["A"], type=pa.string()),
            "ARM": pa.array(["PBO"], type=pa.string()),
        }
    )


def ta_table():
    return pa.table(
        {
            "ARM": pa.array(["PBO", "PBO"], type=pa.string()),
            "TAETORD": pa.array([1, 3], type=pa.int64()),
        }
    )


class TrialArmOrder(unittest.TestCase):
    def test_dollar_id_output_list(self):
        reports = evaluate_rule(
            RULE_YAML,
            submission(
                {"ae-id": ae_table(), "dm-id": dm_table(),
                 "ta-id": ta_table()},
                AE,
                DM,
                TA,
            ),
        ).reports
        ae = reports[0]
        self.assertEqual((ae.status, ae.outcome), ("succeeded", "fail"))
        findings = ae.findings
        # Row 2 (TAETORD 9 not in PBO's {1,3}) fails; row 1 passes.
        self.assertEqual(len(findings), 1)
        self.assertEqual(findings[0].row_number, 2)
        self.assertEqual(findings[0].values["$ta_taetord_for_arm"], [1, 3])


if __name__ == "__main__":
    unittest.main()

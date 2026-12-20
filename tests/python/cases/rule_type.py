"""Specification cases."""

from . import fixtures
from .fixtures import MS_MB_PRESENCE_RULE
from .helpers import expected_findings, rule
from .model import Case

MS_TARGET = fixtures.MS_TARGET


CASES = {
    "rule_type.record_data": Case(
        rule=rule(
            "  all:\n"
            "    - {name: --SCAT, operator: non_empty}\n"
            "    - {name: --SCAT, operator: equal_to, value: --CAT}\n",
            domains="{Include: [EX]}",
            outputs="[EXSCAT, EXCAT]",
        ),
        target={"dataset_id": "ex", "domain": "EX"},
        tables={
            "ex": [
                {
                    "EXSCAT": ["A", None, "B"],
                    "EXCAT": ["A", "x", "C"],
                }
            ]
        },
        expected=expected_findings("ex", [0], values={"EXSCAT": "A", "EXCAT": "A"}),
    ),
    "rule_type.domain_presence_check": Case(
        rule=MS_MB_PRESENCE_RULE,
        target=MS_TARGET,
        inventory=[MS_TARGET],
        tables={},
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [],
            "dataset_finding": {
                "dataset_id": "ms.xpt",
                "message": "MB dataset is missing although the MS dataset is present.",
                "failing_rows": [],
                "values": {
                    "MS": {
                        "value": "ms.xpt",
                        "contributions": [],
                        "source_dataset_id": "ms.xpt",
                    },
                    "MB": {
                        "value": None,
                        "contributions": [],
                        "source_dataset_id": None,
                    },
                },
            },
        },
    ),
    "rule_type.domain_presence_check.pp_pc": Case(
        rule="""\
Core:
  Id: SPEC-EXAMPLE
  Status: Draft
  Version: '1'
Description: Flag a submitted PP dataset when the PC dataset is missing.
Authorities:
  - Organization: CDISC
Executability: Fully Executable
Rule Type: Domain Presence Check
Sensitivity: Dataset
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - PP
Outcome:
  Message: PC is missing
  Output Variables:
    - PP
    - PC
Check:
  all:
    - name: PP
      operator: exists
    - name: PC
      operator: not_exists
""",
        target={"dataset_id": "pp.xpt", "domain": "PP", "file_name": "pp.xpt"},
        inventory=[
            {"dataset_id": "pp.xpt", "domain": "PP", "file_name": "pp.xpt"}
        ],
        tables={},
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [],
            "dataset_finding": {
                "dataset_id": "pp.xpt",
                "message": "PC is missing",
                "failing_rows": [],
                "values": {
                    "PP": {
                        "value": "pp.xpt",
                        "contributions": [],
                        "source_dataset_id": "pp.xpt",
                    },
                    "PC": {
                        "value": None,
                        "contributions": [],
                        "source_dataset_id": None,
                    },
                },
            },
        },
    ),
}

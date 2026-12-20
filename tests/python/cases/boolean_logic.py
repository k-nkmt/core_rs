"""Specification cases."""

from .helpers import expected_findings, rule
from .model import Case

_AB_RULE_A = "{name: IDVAR, operator: equal_to, value: VISIT, value_is_literal: true}"

_AB_RULE_B = "{name: IDVAR, operator: equal_to, value: VISIT}"

_AB_TABLE = {
    "example": [
        {
            "IDVAR": ["VISIT", "VISITNUM", None],
            "VISIT": ["SCREENING", "VISITNUM", None],
        }
    ]
}


CASES = {
    "boolean_logic.boolean_set_operators.all": Case(
        rule=rule(f"  all:\n    - {_AB_RULE_A}\n    - {_AB_RULE_B}\n"),
        target={"dataset_id": "example"},
        tables=_AB_TABLE,
        expected={
            "status": "succeeded",
            "outcome": "pass",
            "record_findings": [],
        },
    ),
    "boolean_logic.boolean_set_operators.any": Case(
        rule=rule(
            f"  all:\n    - any:\n        - {_AB_RULE_A}\n        - {_AB_RULE_B}\n"
        ),
        target={"dataset_id": "example"},
        tables=_AB_TABLE,
        expected=expected_findings("example", [0, 1]),
    ),
    "boolean_logic.boolean_set_operators.not": Case(
        rule=rule(f"  all:\n    - not: {_AB_RULE_A}\n"),
        target={"dataset_id": "example"},
        tables=_AB_TABLE,
        expected=expected_findings("example", [1, 2]),
    ),
    "boolean_logic.boolean_set_operators.all_any_a_b_not_a": Case(
        rule=rule(
            f"  all:\n    - any:\n        - {_AB_RULE_A}\n"
            f"        - {_AB_RULE_B}\n    - not: {_AB_RULE_A}\n"
        ),
        target={"dataset_id": "example"},
        tables=_AB_TABLE,
        expected=expected_findings("example", [1]),
    ),
    "boolean_logic.truth_tables.cg0008_both_columns_absent": Case(
        rule=rule(
            "  all:\n"
            "    - {name: --TPTREF, operator: empty}\n"
            "    - {name: --ELTM, operator: non_empty}\n",
            domains="{Include: [PC]}",
        ),
        target={"dataset_id": "pc", "domain": "PC"},
        tables={"pc": [{"STUDYID": ["x"]}]},
        expected={
            "status": "succeeded",
            "outcome": "skip",
            "record_findings": [],
        },
    ),
    "boolean_logic.truth_tables.cg0008_pceltm_absent": Case(
        rule=rule(
            "  all:\n"
            "    - {name: --TPTREF, operator: empty}\n"
            "    - {name: --ELTM, operator: non_empty}\n",
            domains="{Include: [PC]}",
        ),
        target={"dataset_id": "pc", "domain": "PC"},
        tables={"pc": [{"PCTPTREF": ["", "x"]}]},
        expected={
            "status": "succeeded",
            "outcome": "skip",
            "record_findings": [],
        },
    ),
    "boolean_logic.truth_tables.cg0008_pctptref_absent": Case(
        rule=rule(
            "  all:\n"
            "    - {name: --TPTREF, operator: empty}\n"
            "    - {name: --ELTM, operator: non_empty}\n",
            domains="{Include: [PC]}",
        ),
        target={"dataset_id": "pc", "domain": "PC"},
        tables={"pc": [{"PCELTM": ["", "x"]}]},
        expected={
            "status": "succeeded",
            "outcome": "skip",
            "record_findings": [],
        },
    ),
    "boolean_logic.truth_tables.cg0008_both_columns_present": Case(
        rule=rule(
            "  all:\n"
            "    - {name: --TPTREF, operator: empty}\n"
            "    - {name: --ELTM, operator: non_empty}\n",
            domains="{Include: [PC]}",
        ),
        target={"dataset_id": "pc", "domain": "PC"},
        tables={
            "pc": [
                {
                    "PCTPTREF": ["", "x", "x", ""],
                    "PCELTM": ["", "", "x", "x"],
                }
            ]
        },
        expected=expected_findings("pc", [3]),
    ),
    "boolean_logic.truth_tables.cg0092_both_columns_absent": Case(
        rule=rule(
            "  all:\n"
            "    - {name: --ELTM, operator: exists}\n"
            "    - {name: --TPTREF, operator: not_exists}\n",
            domains="{Include: [PC]}",
        ),
        target={"dataset_id": "pc", "domain": "PC"},
        tables={"pc": [{"STUDYID": ["x"]}]},
        expected={
            "status": "succeeded",
            "outcome": "pass",
            "record_findings": [],
        },
    ),
    "boolean_logic.truth_tables.cg0092_pceltm_absent": Case(
        rule=rule(
            "  all:\n"
            "    - {name: --ELTM, operator: exists}\n"
            "    - {name: --TPTREF, operator: not_exists}\n",
            domains="{Include: [PC]}",
        ),
        target={"dataset_id": "pc", "domain": "PC"},
        tables={"pc": [{"PCTPTREF": ["", "x"]}]},
        expected={
            "status": "succeeded",
            "outcome": "pass",
            "record_findings": [],
        },
    ),
    "boolean_logic.truth_tables.cg0092_pctptref_absent": Case(
        rule=rule(
            "  all:\n"
            "    - {name: --ELTM, operator: exists}\n"
            "    - {name: --TPTREF, operator: not_exists}\n",
            domains="{Include: [PC]}",
        ),
        target={"dataset_id": "pc", "domain": "PC"},
        tables={"pc": [{"PCELTM": ["", "x"]}]},
        expected=expected_findings("pc", [0, 1]),
    ),
    "boolean_logic.truth_tables.cg0092_both_columns_present": Case(
        rule=rule(
            "  all:\n"
            "    - {name: --ELTM, operator: exists}\n"
            "    - {name: --TPTREF, operator: not_exists}\n",
            domains="{Include: [PC]}",
        ),
        target={"dataset_id": "pc", "domain": "PC"},
        tables={
            "pc": [
                {
                    "PCTPTREF": ["", "x"],
                    "PCELTM": ["", "x"],
                }
            ]
        },
        expected={
            "status": "succeeded",
            "outcome": "pass",
            "record_findings": [],
        },
    ),
    "boolean_logic.truth_tables.equal_to_empty_null_populated": Case(
        rule=rule(
            "  all:\n    - {name: --A, operator: equal_to, value: --B}\n",
            domains="{Include: [PC]}",
        ),
        target={"dataset_id": "pc", "domain": "PC"},
        tables={"pc": [{"PCA": [None, "", "x"], "PCB": ["", "x", None]}]},
        expected={
            "status": "succeeded",
            "outcome": "pass",
            "record_findings": [],
        },
    ),
    "boolean_logic.truth_tables.not_equal_to_empty_null_populated": Case(
        rule=rule(
            "  all:\n    - {name: --A, operator: not_equal_to, value: --B}\n",
            domains="{Include: [PC]}",
        ),
        target={"dataset_id": "pc", "domain": "PC"},
        tables={"pc": [{"PCA": [None, "", "x"], "PCB": ["", "x", None]}]},
        expected=expected_findings("pc", [1, 2]),
    ),
}

"""Specification cases."""

from .helpers import expected_findings, rule
from .model import Case


CASES = {
    "scope.domains.class_and_domain_both_in_scope": Case(
        rule=rule(
            "  all:\n    - {name: FLAG, operator: equal_to, value: 1}\n",
            classes="[FINDINGS]",
            domains="{Include: [ALL], Exclude: [QS]}",
        ),
        target={
            "dataset_id": "lb",
            "domain": "LB",
            "dataset_class": "FINDINGS",
        },
        tables={"lb": [{"FLAG": [1]}]},
        expected=expected_findings("lb", [0]),
    ),
    "scope.domains.missing_class_attribute": Case(
        rule=rule(
            "  all:\n    - {name: FLAG, operator: equal_to, value: 1}\n",
            classes="[FINDINGS]",
            domains="{Include: [ALL], Exclude: [QS]}",
        ),
        target={"dataset_id": "lb", "domain": "LB"},
        tables={"lb": [{"FLAG": [1]}]},
        expected={
            "status": "succeeded",
            "outcome": "skip",
            "diagnostic": {"path": "Scope.Classes"},
            "record_findings": [],
        },
    ),
    "scope.domains.excluded_domain": Case(
        rule=rule(
            "  all:\n    - {name: FLAG, operator: equal_to, value: 1}\n",
            classes="[FINDINGS]",
            domains="{Include: [ALL], Exclude: [QS]}",
        ),
        target={"dataset_id": "qs", "domain": "QS"},
        tables={"qs": [{"FLAG": [1]}]},
        expected={
            "status": "succeeded",
            "outcome": "skip",
            "diagnostic": {"path": "Scope.Domains"},
            "record_findings": [],
        },
    ),
}

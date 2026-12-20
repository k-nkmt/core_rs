"""Specification cases keyed by stable case ID."""

from .adjacent_rows import CASES as _adjacent_rows
from .boolean_logic import CASES as _boolean_logic
from .date import CASES as _date
from .enumerated_columns import CASES as _enumerated_columns
from .scope import CASES as _scope
from .match import CASES as _match
from .parameters import CASES as _parameters
from .relational import CASES as _relational
from .regex import CASES as _regex
from .string_checks import CASES as _string_checks
from .presence import CASES as _presence
from .membership import CASES as _membership
from .rule_type import CASES as _rule_type
from .sensitivity import CASES as _sensitivity
from .operations import CASES as _operations
from .uniqueness_and_groups import CASES as _uniqueness_and_groups


CASES = {
    **_adjacent_rows,
    **_boolean_logic,
    **_date,
    **_enumerated_columns,
    **_scope,
    **_match,
    **_parameters,
    **_relational,
    **_regex,
    **_string_checks,
    **_presence,
    **_membership,
    **_rule_type,
    **_sensitivity,
    **_operations,
    **_uniqueness_and_groups,
}

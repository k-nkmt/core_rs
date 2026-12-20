"""Code-built `Rule` cases rendered in the spec docs.

Each entry names the YAML `Case` it mirrors — the same tables,
inventory, and expected projection — plus the `Rule` construction
arguments that reproduce it: the check expression in the direct-check
model (`Presence`/`Boolean` only under `domain_presence_check`),
sensitivity, ordered output variables, the `Scope` keyword
arguments, a `BasicMatch` triple `(name, key pairs, join)`, and
`operations` `(method, id, kwargs)` triples for `core_rs.operations`.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Literal

from . import CASES
from .direct import Boolean, Comparison, OperatorCall, Presence
from .model import Case


@dataclass(frozen=True)
class ProgrammaticCase:
    """A `Rule.*` construction evaluated like a YAML `Case`."""

    case: Case
    check: Comparison | Presence | Boolean
    sensitivity: str = "record"
    outputs: tuple[str, ...] = ()
    scope: "dict | None" = None
    message: str = "matched"
    rule_id: "str | None" = None
    rule_type: "Literal['record_data', 'domain_presence_check']" = "record_data"
    basic_match: "tuple[str, list[tuple[str, str]], str] | None" = None
    operations: tuple[tuple[str, str, dict], ...] = ()


_FLAG_EQUAL_ONE = Boolean("all", (Comparison("equal_to", "FLAG", value=1),))
_FINDINGS_NOT_QS = {
    "classes_include": ["FINDINGS"],
    "domains_include": ["ALL"],
    "domains_exclude": ["QS"],
}


PROGRAMMATIC_CASES = {
    "scope.domains.class_and_domain_both_in_scope": ProgrammaticCase(
        case=CASES["scope.domains.class_and_domain_both_in_scope"],
        check=_FLAG_EQUAL_ONE,
        scope=_FINDINGS_NOT_QS,
    ),
    "scope.domains.missing_class_attribute": ProgrammaticCase(
        case=CASES["scope.domains.missing_class_attribute"],
        check=_FLAG_EQUAL_ONE,
        scope=_FINDINGS_NOT_QS,
    ),
    "scope.domains.excluded_domain": ProgrammaticCase(
        case=CASES["scope.domains.excluded_domain"],
        check=_FLAG_EQUAL_ONE,
        scope=_FINDINGS_NOT_QS,
    ),
    "sensitivity.record": ProgrammaticCase(
        case=CASES["sensitivity.record"],
        check=_FLAG_EQUAL_ONE,
    ),
    "sensitivity.dataset": ProgrammaticCase(
        case=CASES["sensitivity.dataset"],
        check=_FLAG_EQUAL_ONE,
        sensitivity="dataset",
        outputs=("TEXT",),
    ),
    "rule_type.record_data": ProgrammaticCase(
        case=CASES["rule_type.record_data"],
        check=Boolean(
            "all",
            (
                Presence("non_empty", "--SCAT"),
                Comparison("equal_to", "--SCAT", column="--CAT"),
            ),
        ),
        outputs=("EXSCAT", "EXCAT"),
        scope={"domains_include": ["EX"]},
    ),
    "rule_type.domain_presence_check.code_built": ProgrammaticCase(
        case=CASES["rule_type.domain_presence_check"],
        check=Boolean(
            "all",
            (
                Presence("exists", "MS"),
                Presence("not_exists", "MB"),
            ),
        ),
        outputs=("MS", "MB"),
        scope={
            "classes_include": ["FINDINGS"],
            "domains_include": ["MS"],
        },
        message="MB dataset is missing although the MS dataset is present.",
        rule_id="SYNTH-SPEC-001",
        rule_type="domain_presence_check",
    ),
    "rule_type.domain_presence_check.pp_pc": ProgrammaticCase(
        case=CASES["rule_type.domain_presence_check.pp_pc"],
        check=Boolean(
            "all",
            (
                Presence("exists", "PP"),
                Presence("not_exists", "PC"),
            ),
        ),
        outputs=("PP", "PC"),
        scope={"domains_include": ["PP"]},
        message="PC is missing",
        rule_type="domain_presence_check",
    ),
    "match.non_pivoted_relationship_unique_check_variable_names.code_built": ProgrammaticCase(
        case=CASES["match.non_pivoted_relationship_unique_check_variable_names"],
        check=Boolean(
            "all",
            (
                Comparison("equal_to", "SSSTRESC", value="DEAD"),
                Comparison("not_equal_to", "DTHFL", value="Y"),
            ),
        ),
        outputs=("DTHFL", "SSTESTCD", "SSSTRESC"),
        scope={
            "classes_include": ["SPECIAL PURPOSE"],
            "domains_include": ["DM"],
        },
        message="DTHFL in the DM dataset is not 'Y' although SSSTRESC in the SS dataset is 'DEAD'.",
        rule_id="SYNTH-SPEC-002",
        basic_match=("SS", [("USUBJID", "USUBJID")], "inner"),
    ),
    "match.non_pivoted_relationship_date_comparison": ProgrammaticCase(
        case=CASES["match.non_pivoted_relationship_date_comparison"],
        check=Boolean(
            "all",
            (
                OperatorCall(
                    "date_greater_than_or_equal_to",
                    "MHENDTC",
                    kwargs={"column": "RFSTDTC"},
                ),
            ),
        ),
        outputs=("MHENDTC", "RFSTDTC"),
        scope={"domains_include": ["MH"]},
        basic_match=("DM", [("USUBJID", "USUBJID")], "inner"),
    ),
    "match.non_pivoted_relationship_shared_check_variable_names": ProgrammaticCase(
        case=CASES["match.non_pivoted_relationship_shared_check_variable_names"],
        check=Boolean(
            "all",
            (Comparison("not_equal_to", "VISITDY", column="TV.VISITDY"),),
        ),
        outputs=("VISITDY", "TV.VISITDY"),
        basic_match=("TV", [("VISITNUM", "VISITNUM")], "inner"),
    ),
    "match.non_pivoted_relationship_non_matching_key_variable_names": ProgrammaticCase(
        case=CASES["match.non_pivoted_relationship_non_matching_key_variable_names"],
        check=Boolean("all", (Presence("exists", "SPEC"),)),
        scope={"domains_include": ["RELSPEC"]},
        basic_match=("BS", [("USUBJID", "USUBJID"), ("REFID", "BSREFID")], "inner"),
    ),
    "match.non_pivoted_relationship_rel_spec_comparison": ProgrammaticCase(
        case=CASES["match.non_pivoted_relationship_rel_spec_comparison"],
        check=Boolean(
            "all",
            (Comparison("not_equal_to", "SPEC", column="BSSPEC"),),
        ),
        outputs=("SPEC", "BSSPEC"),
        scope={"domains_include": ["RELSPEC"]},
        basic_match=("BS", [("USUBJID", "USUBJID"), ("REFID", "BSREFID")], "inner"),
    ),
    "match.non_pivoted_relationship_left_join": ProgrammaticCase(
        case=CASES["match.non_pivoted_relationship_left_join"],
        check=Boolean("all", (Presence("exists", "K"),)),
        outputs=("K", "RS.V"),
        basic_match=("RS", [("K", "K")], "left"),
    ),
    "operations.code_built.record_count": ProgrammaticCase(
        case=CASES["operations.record_count"],
        check=Boolean(
            "all",
            (
                Comparison("equal_to", "$trt_count", value=1),
                Comparison("less_than", "$randqt_count", value=1),
            ),
        ),
        sensitivity="dataset",
        outputs=("$trt_count", "$randqt_count"),
        scope={
            "classes_include": ["TRIAL DESIGN"],
            "domains_include": ["TS"],
        },
        message="A RANDQT record is missing although exactly one investigational treatment is present.",
        rule_id="SYNTH-SPEC-003",
        operations=(
            (
                "record_count",
                "$trt_count",
                {"name": "TSPARMCD", "filter": {"TSPARMCD": "TRT"}},
            ),
            (
                "record_count",
                "$randqt_count",
                {"name": "TSPARMCD", "filter": {"TSPARMCD": "RANDQT"}},
            ),
        ),
    ),
    "operations.code_built.distinct": ProgrammaticCase(
        case=CASES["operations.distinct"],
        check=Boolean(
            "all",
            (
                OperatorCall(
                    "is_not_contained_by",
                    "ACTARMCD",
                    args=(("SCRNFAIL", "NOTASSGN", "NOTTRT", "UNPLAN"),),
                ),
                OperatorCall(
                    "is_not_contained_by",
                    "ACTARMCD",
                    kwargs={"set_id": "$armcd_list"},
                ),
            ),
        ),
        outputs=("ACTARMCD", "ACTARM"),
        scope={
            "classes_include": ["SPECIAL PURPOSE"],
            "domains_include": ["DM"],
        },
        message="ACTARMCD is neither an ARMCD value in the TA dataset nor one of the permitted unplanned values.",
        rule_id="SYNTH-SPEC-004",
        operations=(
            ("distinct", "$armcd_list", {"name": "ARMCD", "domain": "TA"}),
        ),
    ),
    "operations.code_built.grouped_same_table": ProgrammaticCase(
        case=CASES["operations.grouped_record_count.same_table"],
        check=Boolean("all", (Comparison("greater_than", "$dup", value=1),)),
        outputs=("$dup", "TSGRPID"),
        scope={"domains_include": ["TS"]},
        operations=(
            ("record_count", "$dup", {"group": "TSGRPID"}),
        ),
    ),
    "operations.code_built.grouped_distinct": ProgrammaticCase(
        case=CASES["operations.grouped_distinct.cross_table"],
        check=Boolean(
            "all",
            (
                Comparison("equal_to", "SSSTRESC", value="DEAD"),
                OperatorCall(
                    "does_not_contain_grouped_operation",
                    "$ds_dsdecod",
                    kwargs={"value": "DEATH"},
                ),
            ),
        ),
        outputs=("SSSTRESC",),
        operations=(
            (
                "distinct",
                "$ds_dsdecod",
                {"name": "DSDECOD", "group": "USUBJID", "domain": "DS"},
            ),
        ),
    ),
    "operations.code_built.published": ProgrammaticCase(
        case=CASES["operations.grouped_record_count.published"],
        check=Boolean(
            "all",
            (
                Comparison("equal_to", "DTHFL", value="Y"),
                Comparison("equal_to", "$ds_death_count", value=0),
            ),
        ),
        outputs=("USUBJID", "DTHFL", "$ds_death_count"),
        scope={
            "classes_include": ["SPECIAL PURPOSE"],
            "domains_include": ["DM"],
        },
        message="DTHFL is 'Y' in DM but no DS record with DSDECOD = 'DEATH' exists for the subject.",
        rule_id="SYNTH-GRC-002",
        operations=(
            (
                "record_count",
                "$ds_death_count",
                {
                    "group": "USUBJID",
                    "name": "DSDECOD",
                    "filter": {"DSDECOD": "DEATH"},
                    "domain": "DS",
                },
            ),
        ),
    ),
    "operations.code_built.minus_record": ProgrammaticCase(
        case=CASES["operations.minus_record"],
        check=Boolean(
            "all",
            (
                Comparison("equal_to", "TSPARMCD", value="CTAUG"),
                OperatorCall("starts_with", "TSVAL", ("QT Studies",)),
                OperatorCall(
                    "not_contains_all",
                    "TSPARMCD",
                    kwargs={"values": ("EGBLIND", "EGCTMON")},
                ),
            ),
        ),
        outputs=("TSPARMCD", "$missing", "TSVAL"),
        scope={
            "classes_include": ["TRIAL DESIGN"],
            "domains_include": ["TS"],
        },
        operations=(
            ("distinct", "$distinct", {"name": "TSPARMCD"}),
            (
                "minus",
                "$missing",
                {"name": ["EGBLIND", "EGCTMON"], "subtract": "$distinct"},
            ),
        ),
    ),
    "operations.code_built.minus_dataset": ProgrammaticCase(
        case=CASES["operations.minus_dataset"],
        check=Boolean(
            "all",
            (
                OperatorCall(
                    "not_contains_all",
                    "TSPARMCD",
                    kwargs={"values": ("ADDON", "HLTSUBJI")},
                ),
                Comparison("equal_to", "TSVAL", value="X"),
            ),
        ),
        sensitivity="dataset",
        outputs=("$missing",),
        scope={
            "classes_include": ["TRIAL DESIGN"],
            "domains_include": ["TS"],
        },
        operations=(
            ("distinct", "$distinct", {"name": "TSPARMCD"}),
            (
                "minus",
                "$missing",
                {"name": ["ADDON", "HLTSUBJI"], "subtract": "$distinct"},
            ),
        ),
    ),
}

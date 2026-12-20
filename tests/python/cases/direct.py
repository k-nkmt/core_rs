"""Direct comparison, presence, and Boolean cases with specification-derived row tags."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Literal

import pyarrow as pa

from . import CASES


@dataclass(frozen=True)
class Comparison:
    operator: str
    name: str
    column: str | None = None
    value: str | int | None = None


@dataclass(frozen=True)
class Presence:
    operator: str
    name: str


@dataclass(frozen=True)
class OperatorCall:
    """A leaf factory with extra literal arguments — the regex
    `pattern` plus `width`, the membership `values` sequence, or the
    string operators' affixes, thresholds, and `column`/`value`
    keyword operands."""
    operator: str
    name: str
    args: tuple = ()
    kwargs: dict = field(default_factory=dict)


@dataclass(frozen=True)
class Boolean:
    operator: Literal["all", "any", "not_"]
    children: tuple[Comparison | Presence | OperatorCall | Boolean, ...]


@dataclass(frozen=True)
class DirectCase:
    batches: list[dict]
    check: Comparison | Presence | OperatorCall | Boolean
    expected: tuple[str, ...]
    domain: str | None = None


def _case(
    case_id: str,
    check: Comparison | Presence | OperatorCall | Boolean,
    expected: tuple[str, ...],
    *,
    domain: str | None = None,
) -> DirectCase:
    (batches,) = CASES[case_id].tables.values()
    return DirectCase(batches, check, expected, domain=domain)


_LITERAL_VISIT = Comparison("equal_to", "IDVAR", value="VISIT")
_VISIT_COLUMN = Comparison("equal_to", "IDVAR", column="VISIT")
_BOOLEANS = "boolean_logic.boolean_set_operators"
_LITERAL_PARAMETER = "parameters.value_is_literal"
_TRUTH_TABLES = "boolean_logic.truth_tables"

_CHECKS = {
    f"{_BOOLEANS}.not": (Boolean("not_", (_LITERAL_VISIT,)), ("pass", "fail", "fail")),
    f"{_BOOLEANS}.all_any_a_b_not_a": (
        Boolean(
            "all",
            (
                Boolean("any", (_LITERAL_VISIT, _VISIT_COLUMN)),
                Boolean("not_", (_LITERAL_VISIT,)),
            ),
        ),
        ("pass", "fail", "pass"),
    ),
    f"{_LITERAL_PARAMETER}.value_is_literal_true": (
        _LITERAL_VISIT,
        ("fail", "pass", "pass"),
    ),
    f"{_LITERAL_PARAMETER}.value_is_literal_omitted": (
        _VISIT_COLUMN,
        ("pass", "fail", "pass"),
    ),
    f"{_TRUTH_TABLES}.equal_to_empty_null_populated": (
        Comparison("equal_to", "--A", column="--B"),
        ("pass", "pass", "pass"),
    ),
    f"{_TRUTH_TABLES}.not_equal_to_empty_null_populated": (
        Comparison("not_equal_to", "--A", column="--B"),
        ("pass", "fail", "fail"),
    ),
}

_CG0008 = Boolean(
    "all", (Presence("empty", "--TPTREF"), Presence("non_empty", "--ELTM"))
)
_CG0092 = Boolean(
    "all", (Presence("exists", "--ELTM"), Presence("not_exists", "--TPTREF"))
)

_PRESENCE_CHECKS = {
    f"{_TRUTH_TABLES}.cg0008_both_columns_absent": (_CG0008, ("skip",)),
    f"{_TRUTH_TABLES}.cg0008_pceltm_absent": (_CG0008, ("skip", "skip")),
    f"{_TRUTH_TABLES}.cg0008_pctptref_absent": (_CG0008, ("skip", "skip")),
    f"{_TRUTH_TABLES}.cg0008_both_columns_present": (
        _CG0008,
        ("pass", "pass", "pass", "fail"),
    ),
    f"{_TRUTH_TABLES}.cg0092_both_columns_absent": (_CG0092, ("pass",)),
    f"{_TRUTH_TABLES}.cg0092_pceltm_absent": (_CG0092, ("pass", "pass")),
    f"{_TRUTH_TABLES}.cg0092_pctptref_absent": (_CG0092, ("fail", "fail")),
    f"{_TRUTH_TABLES}.cg0092_both_columns_present": (_CG0092, ("pass", "pass")),
}

_OPERATOR_CALL_CHECKS = {
    "string_checks.starts_with": (
        OperatorCall("starts_with", "DOMAIN", ("AP",)),
        ("fail", "pass", "pass", "pass", "pass"),
    ),
    "string_checks.has_not_equal_length": (
        OperatorCall("has_not_equal_length", "DOMAIN", kwargs={"value": 4}),
        ("pass", "fail", "pass", "pass"),
    ),
    "string_checks.has_not_equal_length_column": (
        OperatorCall(
            "has_not_equal_length",
            "SEENDTC",
            kwargs={"column": "SESTDTC"},
        ),
        ("pass", "fail", "pass", "fail", "pass", "pass"),
    ),
    "enumerated_columns.core_002097": (
        OperatorCall(
            "not_in_enumerated_columns",
            "RACE",
            ("BLACK OR AFRICAN AMERICAN",),
        ),
        ("pass", "fail", "pass", "fail"),
    ),
    "consistency.has_same_values": (
        Boolean(
            "all",
            (
                Presence("non_empty", "MHCAT"),
                OperatorCall("has_same_values", "MHCAT"),
            ),
        ),
        ("fail", "fail"),
    ),
    "uniqueness.not_present_on_multiple_rows_within": (
        OperatorCall(
            "not_present_on_multiple_rows_within", "RELID", ("USUBJID",)
        ),
        ("fail", "pass", "pass"),
    ),
    "adjacent_rows.next_corresponding_record": (
        OperatorCall(
            "does_not_have_next_corresponding_record",
            "SEENDTC",
            ("SESTDTC", "USUBJID", "SESTDTC"),
        ),
        (
            "pass",
            "pass",
            "fail",
            "pass",
            "fail",
            "pass",
            "fail",
            "fail",
            "pass",
        ),
    ),
    "adjacent_rows.empty_within_except_last_row": (
        OperatorCall(
            "empty_within_except_last_row",
            "SEENDTC",
            ("USUBJID", "SESTDTC"),
        ),
        (
            "pass",
            "pass",
            "pass",
            "pass",
            "fail",
            "pass",
            "pass",
            "fail",
            "pass",
        ),
    ),
}

DIRECT_CASES = {
    case_id: _case(
        case_id,
        check,
        expected,
        domain="PC" if case_id.startswith(f"{_TRUTH_TABLES}.") else None,
    )
    for case_id, (check, expected) in (
        _CHECKS | _PRESENCE_CHECKS | _OPERATOR_CALL_CHECKS
    ).items()
}

DIRECT_CASES[f"{_BOOLEANS}.all"] = DirectCase(
    batches=[
        {"EXDOSE": [None, "10"], "ECSTAT": pa.array([None, None], type=pa.string())}
    ],
    check=Boolean(
        "all", (Presence("empty", "EXDOSE"), Presence("empty", "ECSTAT"))
    ),
    expected=("fail", "pass"),
)

_DSTERM_TABLE = {
    "DSTERM": [
        "informed consent obtained",
        "WITHDRAWAL",
        None,
        "Informed consent obtained ",
    ]
}
_TSVAL_TABLE = {"TSVAL": [-1, 0, 1, 2, None]}
_AEOCCUR_NOT_EQUAL = {"AEOCCUR": ["Y", "N", None, ""]}
_AEOCCUR_EMPTY = {"AEOCCUR": ["Y", None, ""]}
_AEOCCUR_PRESENT = {"AEOCCUR": ["Y", None]}
_USUBJID_TABLE = {"USUBJID": ["S1", "S2"]}
_DOMAIN_PREFIX_TABLE = {"DOMAIN": ["APDM", "apdm", "AE", "A", None]}
_PREFIX_EQUAL_TABLE = {"DOMAIN": ["APDM", "apdm", "A", "DM", "", None]}
_STRING_PART_TABLE = {
    "RDOMAIN": ["AE", "DM", "AE", "AE", None, "", "AE", "AE", "ae"],
    "dataset_name": [
        "XXSUPPAE",
        "SUPPAE",
        "X",
        "",
        "SUPPAE",
        "SUPPAE",
        None,
        "SUPPAESUPPDM",
        "SUPPAE",
    ],
}
_QNAM_TABLE = {"QNAM": ["AB12", "CD1X", "1", None]}
_DATASET_NAME_TABLE = {"dataset_name": ["APDM", "fa01", "DM", "A", None]}
_VARIABLE_NAME_TABLE = {"variable_name": ["XXTERM", "AETERM", None]}
_DATASET_AFFIX_TABLE = {"dataset_name": ["dmA", "ZZ1", "D", "", None]}
_DOMAIN_SUFFIX_TABLE = {"DOMAIN": ["APDM", "apdm", "APZZ", "DM", "", None]}
_DATASET_SUFFIX_TABLE = {"dataset_name": ["FaDm", "FAZZ"]}
_SETCD_TABLE = {"SETCD": ["TRT1234", "TRT12345", "TRT123456", "", None]}
_ACTARM_TABLE = {
    "ACTARM": [
        "Screen Failure",
        "screen failure",
        "Treatment A",
        "Screen Failure ",
        "",
        None,
    ]
}
_ARM_VALUES = (
    "Screen Failure",
    "Not Assigned",
    "Not Treated",
    "Unplanned Treatment",
)

DIRECT_CASES.update(
    {
        "operators.equal_to": DirectCase(
            batches=[{"EXDOSE": [0, 1, None]}],
            check=Comparison("equal_to", "EXDOSE", value=0),
            expected=("fail", "pass", "pass"),
        ),
        "operators.not_equal_to": DirectCase(
            batches=[_AEOCCUR_NOT_EQUAL],
            check=Comparison("not_equal_to", "--OCCUR", value="Y"),
            expected=("pass", "fail", "fail", "fail"),
            domain="AE",
        ),
        "operators.equal_to_case_insensitive": DirectCase(
            batches=[_DSTERM_TABLE],
            check=OperatorCall(
                "equal_to_case_insensitive",
                "DSTERM",
                kwargs={"value": "Informed consent obtained"},
            ),
            expected=("fail", "pass", "pass", "pass"),
        ),
        "operators.not_equal_to_case_insensitive": DirectCase(
            batches=[_DSTERM_TABLE],
            check=OperatorCall(
                "not_equal_to_case_insensitive",
                "DSTERM",
                kwargs={"value": "Informed consent obtained"},
            ),
            expected=("pass", "fail", "fail", "fail"),
        ),
        "operators.prefix_not_equal_to": DirectCase(
            batches=[_PREFIX_EQUAL_TABLE],
            check=OperatorCall(
                "prefix_not_equal_to", "DOMAIN", (2,), {"value": "AP"}
            ),
            expected=("pass", "pass", "fail", "fail", "fail", "fail"),
        ),
        "operators.suffix_equal_to": DirectCase(
            batches=[_PREFIX_EQUAL_TABLE],
            check=OperatorCall(
                "suffix_equal_to", "DOMAIN", (2,), {"value": "DM"}
            ),
            expected=("fail", "fail", "pass", "fail", "pass", "pass"),
        ),
        "operators.does_not_equal_string_part": DirectCase(
            batches=[_STRING_PART_TABLE],
            check=OperatorCall(
                "does_not_equal_string_part",
                "RDOMAIN",
                ("SUPP(..)",),
                {"column": "dataset_name"},
            ),
            expected=(
                "pass",
                "fail",
                "pass",
                "pass",
                "pass",
                "pass",
                "pass",
                "pass",
                "fail",
            ),
        ),
        "string_checks.longer_than_or_equal_to": DirectCase(
            batches=[_SETCD_TABLE],
            check=OperatorCall(
                "longer_than_or_equal_to", "SETCD", kwargs={"threshold": 8}
            ),
            expected=("pass", "fail", "fail", "pass", "pass"),
        ),
        "string_checks.has_equal_length": DirectCase(
            batches=[_SETCD_TABLE],
            check=OperatorCall("has_equal_length", "SETCD", kwargs={"value": 8}),
            expected=("pass", "fail", "pass", "pass", "pass"),
        ),
        "operators.prefix_equal_to": DirectCase(
            batches=[_PREFIX_EQUAL_TABLE],
            check=OperatorCall("prefix_equal_to", "DOMAIN", (2,), {"value": "AP"}),
            expected=("fail", "fail", "pass", "pass", "pass", "pass"),
        ),
        "operators.suffix_not_equal_to": DirectCase(
            batches=[_PREFIX_EQUAL_TABLE],
            check=OperatorCall(
                "suffix_not_equal_to", "DOMAIN", (2,), {"value": "DM"}
            ),
            expected=("pass", "pass", "fail", "pass", "fail", "fail"),
        ),
        "operators.equals_string_part": DirectCase(
            batches=[_STRING_PART_TABLE],
            check=OperatorCall(
                "equals_string_part",
                "RDOMAIN",
                ("SUPP(..)",),
                {"column": "dataset_name"},
            ),
            expected=(
                "fail",
                "pass",
                "pass",
                "pass",
                "pass",
                "pass",
                "pass",
                "fail",
                "pass",
            ),
        ),
        "string_checks.contains_case_insensitive": DirectCase(
            batches=[_DSTERM_TABLE],
            check=OperatorCall(
                "contains_case_insensitive",
                "DSTERM",
                kwargs={"value": "INFORMED%"},
            ),
            expected=("fail", "pass", "pass", "fail"),
        ),
        "string_checks.does_not_contain_case_insensitive": DirectCase(
            batches=[_DSTERM_TABLE],
            check=OperatorCall(
                "does_not_contain_case_insensitive",
                "DSTERM",
                kwargs={"value": "INFORMED%"},
            ),
            expected=("pass", "fail", "fail", "pass"),
        ),
        "operators.greater_than": DirectCase(
            batches=[_TSVAL_TABLE],
            check=Comparison("greater_than", "TSVAL", value=0),
            expected=("pass", "pass", "fail", "fail", "pass"),
        ),
        "operators.greater_than_or_equal_to": DirectCase(
            batches=[_TSVAL_TABLE],
            check=Comparison("greater_than_or_equal_to", "TSVAL", value=1),
            expected=("pass", "pass", "fail", "fail", "pass"),
        ),
        "operators.less_than": DirectCase(
            batches=[_TSVAL_TABLE],
            check=Comparison("less_than", "TSVAL", value=1),
            expected=("fail", "fail", "pass", "pass", "pass"),
        ),
        "operators.less_than_or_equal_to": DirectCase(
            batches=[_TSVAL_TABLE],
            check=Comparison("less_than_or_equal_to", "TSVAL", value=1),
            expected=("fail", "fail", "fail", "pass", "pass"),
        ),
        "operators.empty": DirectCase(
            batches=[_AEOCCUR_EMPTY],
            check=Presence("empty", "--OCCUR"),
            expected=("pass", "fail", "fail"),
            domain="AE",
        ),
        "operators.non_empty": DirectCase(
            batches=[_AEOCCUR_EMPTY],
            check=Presence("non_empty", "--OCCUR"),
            expected=("fail", "pass", "pass"),
            domain="AE",
        ),
        "presence.exists.present_column": DirectCase(
            batches=[_AEOCCUR_PRESENT],
            check=Presence("exists", "--OCCUR"),
            expected=("fail", "fail"),
            domain="AE",
        ),
        "presence.exists.absent_column": DirectCase(
            batches=[_USUBJID_TABLE],
            check=Presence("exists", "--OCCUR"),
            expected=("pass", "pass"),
            domain="AE",
        ),
        "presence.not_exists.absent_column": DirectCase(
            batches=[_USUBJID_TABLE],
            check=Presence("not_exists", "AEOCCUR"),
            expected=("fail", "fail"),
        ),
        "presence.not_exists.present_column": DirectCase(
            batches=[_AEOCCUR_PRESENT],
            check=Presence("not_exists", "AEOCCUR"),
            expected=("pass", "pass"),
        ),
        f"{_BOOLEANS}.any": DirectCase(
            batches=[
                {
                    "EXDOSE": [None, 1, None, None],
                    "EXDOSTOT": [None, None, 2, None],
                    "EXDOSTXT": [None, None, None, "UNKNOWN"],
                }
            ],
            check=Boolean(
                "any",
                (
                    Presence("non_empty", "--DOSE"),
                    Presence("non_empty", "--DOSTOT"),
                    Presence("non_empty", "--DOSTXT"),
                ),
            ),
            expected=("pass", "fail", "fail", "fail"),
            domain="EX",
        ),
        "regex.matches_regex": DirectCase(
            batches=[{"EXDOSTXT": ["10", "0.5", "ABC", "10 mg", None]}],
            check=OperatorCall(
                "matches_regex", "--DOSTXT", (r"^\d*\.?\d*$",)
            ),
            expected=("fail", "fail", "pass", "pass", "pass"),
            domain="EX",
        ),
        "regex.not_matches_regex": DirectCase(
            batches=[
                {
                    "LBTESTCD": [
                        "ALT",
                        "LB_1",
                        "1ALT",
                        "ABCDEFGHI",
                        "alt",
                        None,
                    ]
                }
            ],
            check=OperatorCall(
                "not_matches_regex",
                "--TESTCD",
                ("^[A-Z_][A-Z0-9_]{0,7}$",),
            ),
            expected=("pass", "pass", "fail", "fail", "fail", "pass"),
            domain="LB",
        ),
        "regex.matches_regex_case_insensitive": DirectCase(
            batches=[{"LBTESTCD": ["ALT", "alt", "ALT1", None]}],
            check=OperatorCall(
                "matches_regex_case_insensitive", "--TESTCD", ("^[A-Z]+$",)
            ),
            expected=("fail", "fail", "pass", "pass"),
            domain="LB",
        ),
        "regex.prefix_matches_regex": DirectCase(
            batches=[_DOMAIN_PREFIX_TABLE],
            check=OperatorCall(
                "prefix_matches_regex", "DOMAIN", ("(AP|ap)", 2)
            ),
            expected=("fail", "fail", "pass", "pass", "pass"),
        ),
        "regex.not_prefix_matches_regex": DirectCase(
            batches=[_DOMAIN_PREFIX_TABLE],
            check=OperatorCall(
                "not_prefix_matches_regex", "DOMAIN", ("(AP|ap)", 2)
            ),
            expected=("pass", "pass", "fail", "pass", "pass"),
        ),
        "regex.suffix_matches_regex": DirectCase(
            batches=[_QNAM_TABLE],
            check=OperatorCall(
                "suffix_matches_regex", "QNAM", (r"\d\d", 2)
            ),
            expected=("fail", "pass", "pass", "pass"),
        ),
        "regex.not_suffix_matches_regex": DirectCase(
            batches=[_QNAM_TABLE],
            check=OperatorCall(
                "not_suffix_matches_regex", "QNAM", (r"\d\d", 2)
            ),
            expected=("pass", "fail", "pass", "pass"),
        ),
        "regex.not_prefix_matches_regex_case_insensitive": DirectCase(
            batches=[_DATASET_NAME_TABLE],
            check=OperatorCall(
                "not_prefix_matches_regex_case_insensitive",
                "dataset_name",
                ("(AP|FA)", 2),
            ),
            expected=("pass", "pass", "fail", "pass", "pass"),
        ),
        "regex.not_matches_regex_case_insensitive": DirectCase(
            batches=[{"LBTESTCD": ["ALT", "alt", "ALT1", None]}],
            check=OperatorCall(
                "not_matches_regex_case_insensitive", "--TESTCD", ("^[A-Z]+$",)
            ),
            expected=("pass", "pass", "fail", "pass"),
            domain="LB",
        ),
        "regex.prefix_matches_regex_case_insensitive": DirectCase(
            batches=[_DATASET_NAME_TABLE],
            check=OperatorCall(
                "prefix_matches_regex_case_insensitive",
                "dataset_name",
                ("(AP|FA)", 2),
            ),
            expected=("fail", "fail", "pass", "pass", "pass"),
        ),
        "regex.suffix_matches_regex_case_insensitive": DirectCase(
            batches=[{"QSPARM": ["XYab", "cdax", "AB", None]}],
            check=OperatorCall(
                "suffix_matches_regex_case_insensitive", "QSPARM", ("ab", 2)
            ),
            expected=("fail", "pass", "fail", "pass"),
        ),
        "regex.not_suffix_matches_regex_case_insensitive": DirectCase(
            batches=[{"QSPARM": ["XYab", "cdax", "AB", None]}],
            check=OperatorCall(
                "not_suffix_matches_regex_case_insensitive", "QSPARM", ("ab", 2)
            ),
            expected=("pass", "fail", "pass", "pass"),
        ),
        "string_checks.ends_with": DirectCase(
            batches=[
                {
                    "DOMAIN": [
                        "APFOOBAR",
                        "AE",
                        "apfoobar",
                        "FOOBAR ",
                        "",
                        None,
                    ]
                }
            ],
            check=OperatorCall("ends_with", "DOMAIN", ("FOOBAR",)),
            expected=("fail", "pass", "pass", "pass", "pass", "pass"),
        ),
        "string_checks.longer_than": DirectCase(
            batches=[_SETCD_TABLE],
            check=OperatorCall("longer_than", "SETCD", (8,)),
            expected=("pass", "pass", "fail", "pass", "pass"),
        ),
        "string_checks.shorter_than": DirectCase(
            batches=[_SETCD_TABLE],
            check=OperatorCall("shorter_than", "SETCD", (9,)),
            expected=("fail", "fail", "pass", "fail", "pass"),
        ),
        "string_checks.shorter_than_or_equal_to": DirectCase(
            batches=[{"TSVAL": ["X" * 200, "X" * 201, "X" * 202]}],
            check=OperatorCall("shorter_than_or_equal_to", "TSVAL", (201,)),
            expected=("fail", "fail", "pass"),
        ),
        "string_checks.contains": DirectCase(
            batches=[
                {
                    "DSTERM": [
                        "SUBJECT WITHDREW INFORMED CONSENT",
                        "informed consent obtained",
                        "INFORMED CONSENT",
                        "",
                        None,
                    ]
                }
            ],
            check=OperatorCall(
                "contains", "DSTERM", kwargs={"value": "INFORMED CONSENT"}
            ),
            expected=("fail", "pass", "fail", "pass", "pass"),
        ),
        "string_checks.does_not_contain": DirectCase(
            batches=[
                {
                    "DSTERM": [
                        "SUBJECT WITHDREW INFORMED CONSENT",
                        "informed consent obtained",
                        "INFORMED CONSENT",
                        "",
                        None,
                    ]
                }
            ],
            check=OperatorCall(
                "does_not_contain",
                "DSTERM",
                kwargs={"value": "INFORMED CONSENT"},
            ),
            expected=("pass", "fail", "pass", "fail", "fail"),
        ),
        "string_checks.is_not_substring_of": DirectCase(
            batches=[
                {
                    "FATESTCD": [
                        "SYS",
                        "SY_",
                        "SYSBP!",
                        "",
                        None,
                    ]
                }
            ],
            check=OperatorCall(
                "is_not_substring_of",
                "FATESTCD",
                kwargs={"values": ("SYSBP", "")},
            ),
            expected=("pass", "pass", "fail", "fail", "fail"),
        ),
        "membership.is_contained_by.is_contained_by": DirectCase(
            batches=[_ACTARM_TABLE],
            check=OperatorCall("is_contained_by", "ACTARM", (_ARM_VALUES,)),
            expected=("fail", "pass", "pass", "pass", "pass", "pass"),
        ),
        "membership.is_not_contained_by": DirectCase(
            batches=[_ACTARM_TABLE],
            check=OperatorCall("is_not_contained_by", "ACTARM", (_ARM_VALUES,)),
            expected=("pass", "fail", "fail", "fail", "fail", "fail"),
        ),
        "membership.is_contained_by_case_insensitive": DirectCase(
            batches=[_ACTARM_TABLE],
            check=OperatorCall(
                "is_contained_by_case_insensitive", "ACTARM", (_ARM_VALUES,)
            ),
            expected=("fail", "fail", "pass", "pass", "pass", "pass"),
        ),
        "membership.is_not_contained_by_case_insensitive": DirectCase(
            batches=[_ACTARM_TABLE],
            check=OperatorCall(
                "is_not_contained_by_case_insensitive", "ACTARM", (_ARM_VALUES,)
            ),
            expected=("pass", "pass", "fail", "fail", "fail", "fail"),
        ),
        "membership.prefix_is_not_contained_by": DirectCase(
            batches=[_VARIABLE_NAME_TABLE],
            check=OperatorCall(
                "prefix_is_not_contained_by",
                "variable_name",
                (2,),
                {"values": ("XX",)},
            ),
            expected=("pass", "fail", "fail"),
        ),
        "membership.prefix_is_not_contained_by_case_insensitive": DirectCase(
            batches=[_DATASET_AFFIX_TABLE],
            check=OperatorCall(
                "prefix_is_not_contained_by_case_insensitive",
                "dataset_name",
                (2,),
                {"values": ("DM",)},
            ),
            expected=("pass", "fail", "fail", "fail", "fail"),
        ),
        "membership.suffix_is_not_contained_by": DirectCase(
            batches=[_DOMAIN_SUFFIX_TABLE],
            check=OperatorCall(
                "suffix_is_not_contained_by",
                "DOMAIN",
                (2,),
                {"values": ("DM",)},
            ),
            expected=("pass", "fail", "fail", "pass", "fail", "fail"),
        ),
        "membership.suffix_is_not_contained_by_case_insensitive": DirectCase(
            batches=[_DATASET_SUFFIX_TABLE],
            check=OperatorCall(
                "suffix_is_not_contained_by_case_insensitive",
                "dataset_name",
                (2,),
                {"values": ("DM",)},
            ),
            expected=("pass", "fail"),
        ),
        "membership.prefix_is_contained_by": DirectCase(
            batches=[_VARIABLE_NAME_TABLE],
            check=OperatorCall(
                "prefix_is_contained_by",
                "variable_name",
                (2,),
                {"values": ("XX",)},
            ),
            expected=("fail", "pass", "pass"),
        ),
        "membership.prefix_is_contained_by_case_insensitive": DirectCase(
            batches=[_DATASET_AFFIX_TABLE],
            check=OperatorCall(
                "prefix_is_contained_by_case_insensitive",
                "dataset_name",
                (2,),
                {"values": ("DM",)},
            ),
            expected=("fail", "pass", "pass", "pass", "pass"),
        ),
        "membership.suffix_is_contained_by": DirectCase(
            batches=[_DOMAIN_SUFFIX_TABLE],
            check=OperatorCall(
                "suffix_is_contained_by",
                "DOMAIN",
                (2,),
                {"values": ("DM",)},
            ),
            expected=("fail", "pass", "pass", "fail", "pass", "pass"),
        ),
        "membership.suffix_is_contained_by_case_insensitive": DirectCase(
            batches=[_DATASET_SUFFIX_TABLE],
            check=OperatorCall(
                "suffix_is_contained_by_case_insensitive",
                "dataset_name",
                (2,),
                {"values": ("DM",)},
            ),
            expected=("fail", "pass"),
        ),
        "membership.not_contains_all": DirectCase(
            batches=[
                {"TSPARMCD": ["CTAUG", None, ""]},
                {"TSPARMCD": ["EGBLIND"]},
            ],
            check=OperatorCall(
                "not_contains_all", "TSPARMCD", kwargs={"values": ("EGBLIND",)}
            ),
            expected=("pass", "pass", "pass", "pass"),
        ),
        "membership.contains_all": DirectCase(
            batches=[
                {"TSPARMCD": ["CTAUG", None, ""]},
                {"TSPARMCD": ["EGBLIND"]},
            ],
            check=OperatorCall(
                "contains_all", "TSPARMCD", kwargs={"values": ("EGBLIND",)}
            ),
            expected=("fail", "fail", "fail", "fail"),
        ),
        "membership.shares_no_elements_with": DirectCase(
            batches=[{"AETERM": ["AESTDTC", "AEENDTC", None]}],
            check=OperatorCall(
                "shares_no_elements_with",
                "AETERM",
                kwargs={"values": ("AEENDTC", "VISIT")},
            ),
            expected=("pass", "pass", "pass"),
        ),
        "membership.shares_at_least_one_element_with": DirectCase(
            batches=[{"AETERM": ["AESTDTC", "AEENDTC", None]}],
            check=OperatorCall(
                "shares_at_least_one_element_with",
                "AETERM",
                kwargs={"values": ("AEENDTC", "VISIT")},
            ),
            expected=("fail", "fail", "fail"),
        ),
        "membership.shares_exactly_one_element_with": DirectCase(
            batches=[{"AETERM": ["AESTDTC", "AEENDTC", None]}],
            check=OperatorCall(
                "shares_exactly_one_element_with",
                "AETERM",
                kwargs={"values": ("AEENDTC", "VISIT")},
            ),
            expected=("fail", "fail", "fail"),
        ),
        "membership.is_not_ordered_subset_of": DirectCase(
            batches=[
                {
                    "TSPARMCD": ["STUDYID", None, "AETERM"],
                    "TSVAL": ["STUDYID", "USUBJID", "AETERM"],
                }
            ],
            check=OperatorCall(
                "is_not_ordered_subset_of",
                "TSPARMCD",
                kwargs={"column": "TSVAL"},
            ),
            expected=("pass", "pass", "pass"),
        ),
        "membership.is_ordered_subset_of": DirectCase(
            batches=[
                {
                    "TSPARMCD": ["STUDYID", None, "AETERM"],
                    "TSVAL": ["STUDYID", "USUBJID", "AETERM"],
                }
            ],
            check=OperatorCall(
                "is_ordered_subset_of",
                "TSPARMCD",
                kwargs={"column": "TSVAL"},
            ),
            expected=("fail", "fail", "fail"),
        ),
        "uniqueness.is_not_unique_set": DirectCase(
            batches=[
                {
                    "LBSEQ": [1, 2, 1],
                    "DOMAIN": ["LB"] * 3,
                    "USUBJID": ["S1", "S1", "S2"],
                    "LBTESTCD": ["ALT", "ALT", "ALT"],
                },
                {
                    "LBSEQ": [1, 1],
                    "DOMAIN": ["LB"] * 2,
                    "USUBJID": ["S1", "S1"],
                    "LBTESTCD": ["ALT", "AST"],
                },
            ],
            check=OperatorCall(
                "is_not_unique_set",
                "--SEQ",
                (["DOMAIN", "USUBJID", "--TESTCD"],),
            ),
            expected=("fail", "pass", "pass", "fail", "pass"),
            domain="LB",
        ),
        "uniqueness.is_unique_set": DirectCase(
            batches=[
                {
                    "LBSEQ": [1, 2, 1],
                    "DOMAIN": ["LB"] * 3,
                    "USUBJID": ["S1", "S1", "S2"],
                    "LBTESTCD": ["ALT", "ALT", "ALT"],
                },
                {
                    "LBSEQ": [1, 1],
                    "DOMAIN": ["LB"] * 2,
                    "USUBJID": ["S1", "S1"],
                    "LBTESTCD": ["ALT", "AST"],
                },
            ],
            check=OperatorCall(
                "is_unique_set",
                "--SEQ",
                (["DOMAIN", "USUBJID", "--TESTCD"],),
            ),
            expected=("pass", "fail", "fail", "pass", "fail"),
            domain="LB",
        ),
        "uniqueness.is_not_unique_relationship": DirectCase(
            batches=[
                {
                    "AETERM": [
                        "Head pain",
                        "Head pain",
                        "Head pain",
                        "Migraine",
                        "Nausea",
                        "Nausea",
                    ],
                    "AEDECOD": [
                        "HEADACHE",
                        "HEADACHE",
                        "MIGRAINE",
                        "MIGRAINE",
                        "NAUSEA",
                        "NAUSEA",
                    ],
                }
            ],
            check=OperatorCall(
                "is_not_unique_relationship", "AETERM", (["AEDECOD"],)
            ),
            expected=("fail", "fail", "fail", "fail", "pass", "pass"),
        ),
        "uniqueness.is_unique_relationship": DirectCase(
            batches=[
                {
                    "AETERM": [
                        "Head pain",
                        "Head pain",
                        "Head pain",
                        "Migraine",
                        "Nausea",
                        "Nausea",
                    ],
                    "AEDECOD": [
                        "HEADACHE",
                        "HEADACHE",
                        "MIGRAINE",
                        "MIGRAINE",
                        "NAUSEA",
                        "NAUSEA",
                    ],
                }
            ],
            check=OperatorCall(
                "is_unique_relationship", "AETERM", (["AEDECOD"],)
            ),
            expected=("pass", "pass", "pass", "pass", "fail", "fail"),
        ),
        "uniqueness.present_on_multiple_rows_within": DirectCase(
            batches=[
                {
                    "RELID": ["AECM1"] * 9,
                    "USUBJID": ["S1"] * 5 + ["S2"] * 4,
                }
            ],
            check=OperatorCall(
                "present_on_multiple_rows_within", "RELID", ("USUBJID", 4)
            ),
            expected=(
                "fail",
                "fail",
                "fail",
                "fail",
                "fail",
                "pass",
                "pass",
                "pass",
                "pass",
            ),
        ),
        "consistency.has_different_values": DirectCase(
            batches=[{"MHCAT": ["CARDIAC", "NON-CARDIAC", None]}],
            check=OperatorCall("has_different_values", "MHCAT"),
            expected=("fail", "fail", "fail"),
        ),
        "consistency.is_inconsistent_across_dataset": DirectCase(
            batches=[
                {
                    "AETERM": ["Head pain", "Head pain", "Nausea", "Nausea"],
                    "AEDECOD": ["HEADACHE", "MIGRAINE", "NAUSEA", "NAUSEA"],
                }
            ],
            check=OperatorCall(
                "is_inconsistent_across_dataset", "--DECOD", (["--TERM"],)
            ),
            expected=("fail", "fail", "pass", "pass"),
            domain="AE",
        ),
    }
)

_DATE_TABLE = {
    "AESTDTC": ["2023-02-25", "2023-02", "2023", "2023-02-26", None],
    "RFSTDTC": ["2023-02-25", "2023-02-10", "2023-05", "2023-02-25", "2023"],
}
_BRTHDTC_TABLE = {"BRTHDTC": ["2020", "2021", "2022-02-25", "2022-02", None]}
_AEENDTC_TABLE = {
    "AEENDTC": ["2024-01-01", "2024-01-02", "2024-01-03", None],
    "AESTDTC": ["2024-01-02"] * 4,
}

DIRECT_CASES.update(
    {
        "date.date_equal_to": DirectCase(
            batches=[_DATE_TABLE],
            check=OperatorCall(
                "date_equal_to", "AESTDTC", kwargs={"column": "RFSTDTC"}
            ),
            expected=("fail", "fail", "fail", "pass", "pass"),
        ),
        "date.date_not_equal_to": DirectCase(
            batches=[_DATE_TABLE],
            check=OperatorCall(
                "date_not_equal_to", "AESTDTC", kwargs={"column": "RFSTDTC"}
            ),
            expected=("pass", "pass", "pass", "fail", "fail"),
        ),
        "date.date_greater_than": DirectCase(
            batches=[_BRTHDTC_TABLE],
            check=OperatorCall(
                "date_greater_than",
                "BRTHDTC",
                kwargs={"value": "2021", "date_component": "year"},
            ),
            expected=("pass", "pass", "fail", "fail", "pass"),
        ),
        "date.date_greater_than_or_equal_to": DirectCase(
            batches=[_BRTHDTC_TABLE],
            check=OperatorCall(
                "date_greater_than_or_equal_to",
                "BRTHDTC",
                kwargs={"value": "2021", "date_component": "year"},
            ),
            expected=("pass", "fail", "fail", "fail", "pass"),
        ),
        "date.date_less_than": DirectCase(
            batches=[_AEENDTC_TABLE],
            check=OperatorCall(
                "date_less_than", "AEENDTC", kwargs={"column": "AESTDTC"}
            ),
            expected=("fail", "pass", "pass", "pass"),
        ),
        "date.date_less_than_or_equal_to": DirectCase(
            batches=[_AEENDTC_TABLE],
            check=OperatorCall(
                "date_less_than_or_equal_to",
                "AEENDTC",
                kwargs={"column": "AESTDTC"},
            ),
            expected=("fail", "fail", "pass", "pass"),
        ),
        "date.invalid_date": DirectCase(
            batches=[
                {
                    "BRTHDTC": [
                        "2023-02-25",
                        "2023-02-30",
                        "2003-12/2004-01",
                        "",
                        None,
                    ]
                }
            ],
            check=OperatorCall("invalid_date", "BRTHDTC"),
            expected=("pass", "fail", "pass", "fail", "fail"),
        ),
        "date.is_complete_date": DirectCase(
            batches=[
                {"RFSTDTC": ["2018-02-20T09:40", "2024-02", "20240220", None]}
            ],
            check=OperatorCall("is_complete_date", "RFSTDTC"),
            expected=("fail", "pass", "fail", "pass"),
        ),
        "date.is_incomplete_date": DirectCase(
            batches=[{"RFSTDTC": ["2018-02-20T09:40", "2024-02", None]}],
            check=OperatorCall("is_incomplete_date", "RFSTDTC"),
            expected=("pass", "fail", "fail"),
        ),
        "date.invalid_duration": DirectCase(
            batches=[{"TSVAL": ["-P18Y", "P40Y", "PT1H", "", None]}],
            check=OperatorCall(
                "invalid_duration", "TSVAL", kwargs={"negative": False}
            ),
            expected=("fail", "pass", "pass", "fail", "pass"),
        ),
        "date.invalid_date_interval": DirectCase(
            batches=[
                {
                    "QSEVLINT": [
                        "2013-12-15/2013-12-20",
                        "P2W/2013-12-15",
                        "-P2",
                        None,
                    ]
                }
            ],
            check=OperatorCall("invalid_date_interval", "--EVLINT"),
            expected=("pass", "pass", "fail", "fail"),
            domain="QS",
        ),
        "enumerated_columns.direct_tsval": DirectCase(
            batches=CASES["enumerated_columns.enumerated_column_consistency"].tables["ts"],
            check=OperatorCall("inconsistent_enumerated_columns", "TSVAL"),
            expected=("pass", "fail", "pass"),
        ),
        # The CORE-900003 shape without the DM/TA Match Datasets join
        # and the `$ta_taetord_for_arm` operation: TAETORD stays
        # non-descending within each USUBJID in input order; group A
        # descends at its third row and fails all its non-empty rows.
        "ordering.is_not_ordered_set": DirectCase(
            batches=[
                {
                    "TAETORD": ["1", "2", "3", "1"],
                    "USUBJID": ["A", "B", "A", "A"],
                }
            ],
            check=OperatorCall(
                "is_not_ordered_set", "TAETORD", kwargs={"within": "USUBJID"}
            ),
            expected=("fail", "pass", "fail", "fail"),
            domain="TA",
        ),
        # The CORE-900001 shape over AE schema metadata: --SEQ must
        # equal its 1-based rank within USUBJID sorted by --STDTC.
        "ordering.strict_sequence": DirectCase(
            batches=[
                {
                    "USUBJID": ["01-701", "01-701", "01-701"],
                    "AESEQ": pa.array([2, 1, 4], type=pa.int64()),
                    "AESTDTC": ["2024-01-02", "2024-01-01", None],
                }
            ],
            check=OperatorCall(
                "target_is_not_sorted_by",
                "--SEQ",
                kwargs={
                    "strict_incremental_ordering": True,
                    "within": "USUBJID",
                    "value": (
                        {
                            "name": "--STDTC",
                            "sort_order": "asc",
                            "null_position": "last",
                        },
                    ),
                },
            ),
            expected=("pass", "pass", "fail"),
            domain="AE",
        ),
        # Positive next-record correspondence: each non-final row's
        # SEENDTC equals the next row's SESTDTC inside USUBJID, so both
        # rows fail; the group-final row always passes.
        "adjacent_rows.has_next_corresponding_record": DirectCase(
            batches=[
                {
                    "USUBJID": ["A", "A", "A"],
                    "SESTDTC": ["2024-01-01", "2024-01-05", "2024-01-09"],
                    "SEENDTC": ["2024-01-05", "2024-01-09", ""],
                }
            ],
            check=OperatorCall(
                "has_next_corresponding_record",
                "SEENDTC",
                ("SESTDTC", "USUBJID", "SESTDTC"),
            ),
            expected=("fail", "fail", "pass"),
            domain="SE",
        ),
        # Positive non-empty-except-last: both non-final rows are
        # present and non-empty and fail; the final row passes.
        "adjacent_rows.non_empty_within_except_last_row": DirectCase(
            batches=[
                {
                    "USUBJID": ["A", "A", "A"],
                    "SESTDTC": ["2024-01-01", "2024-01-05", "2024-01-09"],
                    "SEENDTC": ["2024-01-05", "2024-01-09", ""],
                }
            ],
            check=OperatorCall(
                "non_empty_within_except_last_row",
                "SEENDTC",
                ("USUBJID", "SESTDTC"),
            ),
            expected=("fail", "fail", "pass"),
            domain="SE",
        ),
        # Positive ordered-set polarity: group A ascends without a
        # violation and fails every row; group B descends and passes.
        "ordering.is_ordered_set": DirectCase(
            batches=[
                {
                    "TAETORD": ["1", "2", "3", "3", "1"],
                    "USUBJID": ["A", "A", "A", "B", "B"],
                }
            ],
            check=OperatorCall(
                "is_ordered_set", "TAETORD", kwargs={"within": "USUBJID"}
            ),
            expected=("fail", "fail", "fail", "pass", "pass"),
            domain="TA",
        ),
        # Whole-table ascending order: no violating adjacent pair, so
        # the positive `is_ordered_by` fails every non-empty row.
        "ordering.is_ordered_by": DirectCase(
            batches=[{"TAETORD": ["1", "2", "3"]}],
            check=OperatorCall("is_ordered_by", "TAETORD"),
            expected=("fail", "fail", "fail"),
            domain="TA",
        ),
        # Negative whole-table polarity: the descending adjacent pair
        # `3 -> 2` violates ascending order, so `is_not_ordered_by`
        # fails every non-empty row — the ordered table above would
        # pass everywhere instead.
        "ordering.is_not_ordered_by": DirectCase(
            batches=[{"TAETORD": ["1", "3", "2"]}],
            check=OperatorCall("is_not_ordered_by", "TAETORD"),
            expected=("fail", "fail", "fail"),
            domain="TA",
        ),
        # Positive strict sorted-by: rows whose AESEQ equals their
        # 1-based AESTDTC rank inside USUBJID fail; the mismatching
        # row passes.
        "ordering.target_is_sorted_by": DirectCase(
            batches=[
                {
                    "USUBJID": ["01-701", "01-701", "01-701"],
                    "AESEQ": pa.array([2, 1, 4], type=pa.int64()),
                    "AESTDTC": ["2024-01-02", "2024-01-01", None],
                }
            ],
            check=OperatorCall(
                "target_is_sorted_by",
                "AESEQ",
                kwargs={
                    "strict_incremental_ordering": True,
                    "within": "USUBJID",
                    "value": (
                        {
                            "name": "AESTDTC",
                            "sort_order": "asc",
                            "null_position": "last",
                        },
                    ),
                },
            ),
            expected=("fail", "fail", "pass"),
            domain="AE",
        ),
        # Non-strict sortedness: the targets 1, 3, 2 against distinct
        # ascending comparators attribute the swapped pair to both
        # rows while the consistent first row passes.
        "ordering.target_is_not_sorted_by_non_strict": DirectCase(
            batches=[
                {
                    "USUBJID": ["01-701", "01-701", "01-701"],
                    "AESEQ": pa.array([1, 3, 2], type=pa.int64()),
                    "AESTDTC": ["2024-01-01", "2024-01-02", "2024-01-03"],
                }
            ],
            check=OperatorCall(
                "target_is_not_sorted_by",
                "AESEQ",
                kwargs={
                    "within": "USUBJID",
                    "value": (
                        {
                            "name": "AESTDTC",
                            "sort_order": "asc",
                            "null_position": "last",
                        },
                    ),
                },
            ),
            expected=("pass", "fail", "fail"),
            domain="AE",
        ),
        # Non-strict positive polarity: the overlapping-precision
        # comparator dates force the first two rows out of order so
        # they pass, while the consistent June row fails.
        "ordering.target_is_sorted_by_non_strict": DirectCase(
            batches=[
                {
                    "USUBJID": ["01-701", "01-701", "01-701"],
                    "AESEQ": pa.array([1, 2, 3], type=pa.int64()),
                    "AESTDTC": ["2024-05", "2024-05-08", "2024-06-01"],
                }
            ],
            check=OperatorCall(
                "target_is_sorted_by",
                "AESEQ",
                kwargs={
                    "within": "USUBJID",
                    "value": (
                        {
                            "name": "AESTDTC",
                            "sort_order": "asc",
                            "null_position": "last",
                        },
                    ),
                },
            ),
            expected=("pass", "pass", "fail"),
            domain="AE",
        ),
        # The CORE-900002 shape without the TM Match Datasets join:
        # the numeric suffix captured from MIDS must equal its
        # SMSTDTC rank inside USUBJID + MIDSTYPE.
        "ordering.regex_sequence": DirectCase(
            batches=[
                {
                    "USUBJID": ["01-701", "01-701", "01-701"],
                    "MIDSTYPE": ["CM", "CM", "CM"],
                    "MIDS": ["MIDS03", "MIDS01", "MIDS04"],
                    "SMSTDTC": ["2024-01-02", None, "2024-01-01"],
                }
            ],
            check=OperatorCall(
                "target_is_not_sorted_by",
                "MIDS",
                kwargs={
                    "strict_incremental_ordering": True,
                    "within": ("USUBJID", "MIDSTYPE"),
                    "value": (
                        {
                            "name": "SMSTDTC",
                            "sort_order": "asc",
                            "null_position": "first",
                        },
                    ),
                    "regex": ".*?(\\d+$)",
                },
            ),
            expected=("pass", "pass", "fail"),
            domain="SM",
        ),
    }
)

DIRECT_CASES["operators.not_equal_to.numeric_conversion"] = DirectCase(
    batches=[
        {
            "LBSTRESC": ["1.20e2", "13", "bad", "", None],
            "LBSTRESN": [120.0, 12.0, 0.0, 0.0, None],
        }
    ],
    check=OperatorCall(
        "not_equal_to",
        "--STRESC",
        kwargs={"column": "--STRESN", "type_insensitive": "numeric"},
    ),
    expected=("pass", "fail", "fail", "fail", "pass"),
    domain="LB",
)

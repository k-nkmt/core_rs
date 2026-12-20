from .helpers import expected_findings, rule
from .model import Case


def _case(name, operator, value, cells, rows):
    return Case(
        rule=rule(
            f"  all:\n    - {{name: {name}, operator: {operator}, value: {value}}}\n"
        ),
        target={"dataset_id": "example"},
        tables={"example": [{name: cells}]},
        expected=expected_findings("example", rows),
    )


CASES = {
    "string_checks.starts_with": _case(
        "DOMAIN", "starts_with", "AP", ["APDM", "AE", "apdm", "", None], [0]
    ),
    "string_checks.ends_with": _case(
        "IDVAR",
        "ends_with",
        "SEQ",
        ["AESEQ", "VISIT", "AEseq", "AESEQ ", "", None],
        [0],
    ),
    "string_checks.longer_than": _case(
        "ARMCD",
        "longer_than",
        20,
        ["PLACEBO", "ZAN_LOW_LOW_LOW_LOW_", "ZANOMALINE_DOSE_54_mg", "", None],
        [2],
    ),
    "string_checks.shorter_than": _case(
        "NAME", "shorter_than", 3, ["AE", "AE1", "APDM", "SUPPDM", "", None], [0, 4]
    ),
    "string_checks.shorter_than_or_equal_to": _case(
        "NAME",
        "shorter_than_or_equal_to",
        4,
        ["AE", "AE1", "APDM", "SUPPDM", "", None],
        [0, 1, 2, 4],
    ),
    "string_checks.has_not_equal_length": _case(
        "DOMAIN", "has_not_equal_length", 4, ["APDM", "DM", "", None], [1]
    ),
    "string_checks.is_title_case": Case(
        rule=rule("  all:\n    - {name: TERM, operator: is_title_case}\n"),
        target={"dataset_id": "example"},
        tables={
            "example": [
                {
                    "TERM": [
                        "Date of Birth",
                        "Date Of Birth",
                        "ECG Result",
                        "Visit A Day",
                        "State-of-the-Art",
                        "",
                        None,
                    ]
                }
            ]
        },
        expected=expected_findings("example", [0, 2, 4]),
    ),
    "string_checks.is_not_title_case": Case(
        rule=rule("  all:\n    - {name: TERM, operator: is_not_title_case}\n"),
        target={"dataset_id": "example"},
        tables={
            "example": [
                {
                    "TERM": [
                        "Date of Birth",
                        "Date Of Birth",
                        "adverse event",
                        "Study: The Overview",
                        "123",
                        None,
                    ]
                }
            ]
        },
        expected=expected_findings("example", [1, 2]),
    ),
    "string_checks.equals_string_part_type_insensitive_numeric": Case(
        rule=rule(
            "  all:\n    - {name: V, operator: equals_string_part, value: V1.0, regex: \"V([0-9.]+)\", type_insensitive: numeric}\n"
        ),
        target={"dataset_id": "example"},
        tables={"example": [{"V": ["01", "1.0", "2", "", None]}]},
        expected=expected_findings("example", [0, 1]),
    ),
    "string_checks.split_parts_have_equal_length": Case(
        rule=rule(
            "  all:\n    - {name: BODSYS, operator: split_parts_have_equal_length}\n"
        ),
        target={"dataset_id": "example"},
        tables={
            "example": [
                {
                    "BODSYS": [
                        "ab/cd",
                        "abc/d",
                        "ab/cd/ef",
                        "plain",
                        "",
                        None,
                    ]
                }
            ]
        },
        expected=expected_findings("example", [0, 2]),
    ),
    "string_checks.split_parts_have_unequal_length": Case(
        rule=rule(
            "  all:\n    - {name: BODSYS, operator: split_parts_have_unequal_length, separator: \"--\"}\n"
        ),
        target={"dataset_id": "example"},
        tables={
            "example": [
                {
                    "BODSYS": [
                        "aa--b",
                        "aa--bb",
                        "plain",
                        "",
                        None,
                    ]
                }
            ]
        },
        expected=expected_findings("example", [0]),
    ),
    "string_checks.has_not_equal_length_column": Case(
        rule=rule(
            "  all:\n    - {name: SEENDTC, operator: has_not_equal_length, value: SESTDTC}\n"
        ),
        target={"dataset_id": "example"},
        tables={
            "example": [
                {
                    "SEENDTC": [
                        "2012-11-30",
                        "2012-11",
                        "2012-11-30",
                        "2012-11-30",
                        "",
                        None,
                    ],
                    "SESTDTC": [
                        "2012-11-23",
                        "2012-11-23",
                        None,
                        "",
                        "2012-11-23",
                        "x",
                    ],
                }
            ]
        },
        expected=expected_findings("example", [1, 3]),
    ),
}

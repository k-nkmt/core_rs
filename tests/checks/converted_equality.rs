//! Converted equality — the `type_insensitive` shapes on
//! `equal_to`/`not_equal_to`: `Text` compares the operands' text
//! byte-exactly, `Numeric` compares through the safe numeric cast
//! where two unconvertible cells are equal to each other and to
//! nothing valid.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, EqualityConversion, ExecutionStatus, Operand, Plan,
    Rule, Scope, Sensitivity,
};

/// A complete rule in the adopted subset; `check` is a raw YAML
/// fragment inserted at a fixed indentation.
fn rule(check: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE42\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: value mismatch\n\
         Check:\n{check}"
    )
}

fn global_rows(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row)
        .collect()
}

/// The numeric matrix over the Int64 right column — shared between
/// the standalone-chunk and named-table forms below.
fn numeric_left() -> Vec<Option<&'static str>> {
    vec![
        Some("1.20e2"),
        Some("-0"),
        Some("bad"),
        Some("bad"),
        Some(""),
        None,
        Some("9007199254740993"),
        Some("9007199254740992"),
        Some("1,2"),
    ]
}

fn numeric_right() -> Vec<Option<i64>> {
    vec![
        Some(120),
        Some(0),
        Some(17),
        None,
        Some(0),
        None,
        Some(9007199254740993),
        Some(9007199254740993),
        Some(1),
    ]
}

/// Each numeric row's `equal_to` tag: scientific notation, `-0`,
/// unconvertible-vs-valid, empty-vs-any, both-absent, full `Int64`
/// precision, and a comma-shaped non-number.
const NUMERIC_EQ: [&str; 9] = [
    "fail", "fail", "pass", "pass", "pass", "pass", "fail", "pass", "pass",
];

/// `not_equal_to` is not the bitwise negation: a both-absent row
/// passes like `equal_to`, while an exactly-one-absent row fails.
const NUMERIC_NE: [&str; 9] = [
    "pass", "pass", "fail", "fail", "fail", "pass", "pass", "fail", "fail",
];

/// Standalone chunks with deliberately different chunk boundaries —
/// left `[4,5]` against right `[3,6]` — decode the same nine rows.
#[test]
fn numeric_chunks_uneven_boundaries() {
    let left = Column::Chunks(vec![utf8(&numeric_left()[..4]), utf8(&numeric_left()[4..])]);
    let right = Operand::Column(Column::Chunks(vec![
        int64(&numeric_right()[..3]),
        int64(&numeric_right()[3..]),
    ]));
    let equal = Plan::equal_to_with_conversion(left, right.clone(), EqualityConversion::Numeric);
    assert_eq!(
        tags(&equal.collect(None, &Budget::default()).unwrap()),
        NUMERIC_EQ
    );
    let left = Column::Chunks(vec![utf8(&numeric_left()[..4]), utf8(&numeric_left()[4..])]);
    let not_equal = Plan::not_equal_to_with_conversion(left, right, EqualityConversion::Numeric);
    assert_eq!(
        tags(&not_equal.collect(None, &Budget::default()).unwrap()),
        NUMERIC_NE
    );
}

/// Named columns across two batches decode through the same span
/// scan — including the table path the rule evaluation uses.
#[test]
fn numeric_named_columns() {
    let left = numeric_left();
    let right = numeric_right();
    let batches = vec![
        batch(
            schema(&[("L", DataType::Utf8, true), ("R", DataType::Int64, true)]),
            vec![("L", utf8(&left[..5])), ("R", int64(&right[..5]))],
        ),
        batch(
            schema(&[("L", DataType::Utf8, true), ("R", DataType::Int64, true)]),
            vec![("L", utf8(&left[5..])), ("R", int64(&right[5..]))],
        ),
    ];
    let equal = Plan::equal_to_with_conversion(
        Column::Name("L".to_string()),
        Operand::Column(Column::Name("R".to_string())),
        EqualityConversion::Numeric,
    );
    assert_eq!(
        tags(&equal.collect(Some(&batches), &Budget::default()).unwrap()),
        NUMERIC_EQ
    );
    let not_equal = Plan::not_equal_to_with_conversion(
        Column::Name("L".to_string()),
        Operand::Column(Column::Name("R".to_string())),
        EqualityConversion::Numeric,
    );
    assert_eq!(
        tags(
            &not_equal
                .collect(Some(&batches), &Budget::default())
                .unwrap()
        ),
        NUMERIC_NE
    );
}

/// The null-safe cast: two unconvertible cells are equal to each
/// other but not to a valid number, and an empty cell never reaches
/// the cast — `""` against a malformed-but-populated `bad` counts as
/// absent-vs-present, not malformed-vs-malformed.
#[test]
fn numeric_unconvertible_and_empty() {
    let left = Column::Chunks(vec![utf8(&[
        Some("x"),
        Some("x"),
        Some("bad"),
        Some(""),
        Some("bad"),
    ])]);
    let right = Operand::Column(Column::Chunks(vec![utf8(&[
        Some("y"),
        Some("1"),
        Some("bad"),
        Some("bad"),
        Some("17"),
    ])]));
    let equal = Plan::equal_to_with_conversion(left, right.clone(), EqualityConversion::Numeric);
    assert_eq!(
        tags(&equal.collect(None, &Budget::default()).unwrap()),
        ["fail", "pass", "fail", "pass", "pass"]
    );
    let left = Column::Chunks(vec![utf8(&[
        Some("x"),
        Some("x"),
        Some("bad"),
        Some(""),
        Some("bad"),
    ])]);
    let not_equal = Plan::not_equal_to_with_conversion(left, right, EqualityConversion::Numeric);
    assert_eq!(
        tags(&not_equal.collect(None, &Budget::default()).unwrap()),
        ["pass", "fail", "pass", "fail", "fail"]
    );
}

/// `Float64` operands format through Rust's shortest decimal display:
/// space-trimmed `.5` equals `0.5`, a `NaN` is unconvertible like any
/// malformed text, and an unconvertible cell never equals a valid
/// number.
#[test]
fn numeric_float_right() {
    let left = Column::Chunks(vec![utf8(&[
        Some("  .5  "),
        Some("bad"),
        Some("bad"),
        Some("1e2"),
    ])]);
    let right = Operand::Column(Column::Chunks(vec![float64(&[
        Some(0.5),
        Some(f64::NAN),
        Some(1.0),
        Some(100.0),
    ])]));
    let equal = Plan::equal_to_with_conversion(left, right.clone(), EqualityConversion::Numeric);
    assert_eq!(
        tags(&equal.collect(None, &Budget::default()).unwrap()),
        ["fail", "fail", "pass", "fail"]
    );
    let left = Column::Chunks(vec![utf8(&[
        Some("  .5  "),
        Some("bad"),
        Some("bad"),
        Some("1e2"),
    ])]);
    let not_equal = Plan::not_equal_to_with_conversion(left, right, EqualityConversion::Numeric);
    assert_eq!(
        tags(&not_equal.collect(None, &Budget::default()).unwrap()),
        ["pass", "pass", "fail", "pass"]
    );
}

/// `Text` conversion compares byte-exact: `0` equals the `Int64` `0`'s
/// formatted `0`, but `00` and ` 0` (no trimming) do not.
#[test]
fn text_conversion_is_byte_exact() {
    let left = Column::Chunks(vec![utf8(&[
        Some("0"),
        Some("00"),
        Some(" 0"),
        Some("0"),
        Some("x"),
    ])]);
    let right = Operand::Column(Column::Chunks(vec![int64(&[
        Some(0),
        Some(0),
        Some(0),
        None,
        Some(0),
    ])]));
    let equal = Plan::equal_to_with_conversion(left, right.clone(), EqualityConversion::Text);
    assert_eq!(
        tags(&equal.collect(None, &Budget::default()).unwrap()),
        ["fail", "pass", "pass", "pass", "pass"]
    );
    let left = Column::Chunks(vec![utf8(&[
        Some("0"),
        Some("00"),
        Some(" 0"),
        Some("0"),
        Some("x"),
    ])]);
    let not_equal = Plan::not_equal_to_with_conversion(left, right, EqualityConversion::Text);
    assert_eq!(
        tags(&not_equal.collect(None, &Budget::default()).unwrap()),
        ["pass", "fail", "fail", "fail", "fail"]
    );
}

/// A scalar right operand pins its one row: `Text` mode keeps `0.0`
/// distinct from `0` while `Numeric` casts it equal.
#[test]
fn scalar_operand_conversion() {
    let values = utf8(&[
        Some("0"),
        Some("00"),
        Some("0.0"),
        Some(""),
        None,
        Some("x"),
    ]);
    let not_equal_text = Plan::not_equal_to_with_conversion(
        Column::Chunks(vec![values.clone()]),
        scalar_int64(Some(0)),
        EqualityConversion::Text,
    );
    assert_eq!(
        tags(&not_equal_text.collect(None, &Budget::default()).unwrap()),
        ["pass", "fail", "fail", "fail", "fail", "fail"]
    );
    let equal_numeric = Plan::equal_to_with_conversion(
        Column::Chunks(vec![values]),
        scalar_int64(Some(0)),
        EqualityConversion::Numeric,
    );
    assert_eq!(
        tags(&equal_numeric.collect(None, &Budget::default()).unwrap()),
        ["fail", "fail", "fail", "pass", "pass", "pass"]
    );
}

/// CORE-900002: `TDSTOFF not_equal_to 0` with `type_insensitive: true`
/// — the `0` literal binds `Int64` while `TDSTOFF` stays text; `0`
/// equals it, `00`/`0.0`/`1` and absent cells do not.
#[test]
fn yaml_type_insensitive_true_literal() {
    let batches = table(
        schema(&[("TDSTOFF", DataType::Utf8, true)]),
        vec![(
            "TDSTOFF",
            utf8(&[
                Some("0"),
                Some("00"),
                Some("0.0"),
                Some("1"),
                Some(""),
                None,
            ]),
        )],
    );
    let yaml = rule(
        "  all:\n    - name: TDSTOFF\n      operator: not_equal_to\n      value: 0\n      type_insensitive: true",
    );
    let report = evaluate_yaml(&yaml, "td", &batches, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(global_rows(&report), [1, 2, 3, 4, 5]);
}

/// CORE-900001: `--STRESC not_equal_to --STRESN` with
/// `type_insensitive: numeric` — both names expand through the bound
/// domain and compare through the safe numeric cast.
#[test]
fn yaml_type_insensitive_numeric_columns() {
    let batches = table(
        schema(&[
            ("SSSTRESC", DataType::Utf8, true),
            ("SSSTRESN", DataType::Float64, true),
        ]),
        vec![
            (
                "SSSTRESC",
                utf8(&[
                    Some("1.5"),
                    Some("5"),
                    Some(""),
                    Some("bad"),
                    Some("2"),
                    None,
                ]),
            ),
            (
                "SSSTRESN",
                float64(&[Some(1.5), Some(5.0), Some(2.0), Some(1.0), Some(2.5), None]),
            ),
        ],
    );
    let yaml = rule(
        "  all:\n    - name: --STRESC\n      operator: not_equal_to\n      value: --STRESN\n      type_insensitive: numeric",
    );
    let report = evaluate_yaml(&yaml, "ss-id", &batches, "SS", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // Rows 0-1 equal (`1.5`/`5` cast to 1.5/5.0), row 5 is both-absent.
    assert_eq!(global_rows(&report), [2, 3, 4]);
}

/// The code-built counterpart keeps `type_insensitive` through the
/// `--`-prefix domain rebuild — `bind_plan_names` re-instantiates the
/// comparison and must carry the conversion over.
#[test]
fn code_built_domain_binding_preserves_conversion() {
    let batches = table(
        schema(&[
            ("SSSTRESC", DataType::Utf8, true),
            ("SSSTRESN", DataType::Int64, true),
        ]),
        vec![
            (
                "SSSTRESC",
                utf8(&[Some("120"), Some("bad"), Some(""), Some("42")]),
            ),
            ("SSSTRESN", int64(&[Some(120), Some(17), Some(0), Some(42)])),
        ],
    );
    let rule = Rule::record_data(
        Plan::all([Plan::not_equal_to_with_conversion(
            Column::Name("--STRESC".to_string()),
            Operand::Column(Column::Name("--STRESN".to_string())),
            EqualityConversion::Numeric,
        )]),
        "value mismatch",
        Sensitivity::Record,
    )
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["ALL".to_string()])
            .with_domains_include(vec!["ALL".to_string()]),
    );
    let submission = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ss-id").with_domain("SS")],
            &Budget::default(),
            |_| -> Result<Option<Vec<RecordBatch>>, String> { Ok(Some(batches.clone())) },
        )
        .unwrap();
    let report = select(submission, "ss-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // `120`/`bad-vs-17`/`""-vs-0`/`42`: equal, not equal, absent, equal.
    assert_eq!(global_rows(&report), [1, 2]);
}

/// `type_insensitive: numeric` reaches Float32 and Decimal128 through
/// their canonical numeric text. In particular both binary-single `0.1`
/// and Decimal128 `0.10` compare equal to the string `0.1`.
#[test]
fn numeric_conversion_includes_float32_and_decimal128() {
    for (left, scalar) in [
        (
            Column::Chunks(vec![float32(&[Some(0.1), Some(0.5), None])]),
            scalar_utf8(Some("0.1")),
        ),
        (
            Column::Chunks(vec![decimal128(&[Some(10), Some(5), None], 2, 2)]),
            scalar_utf8(Some("0.1")),
        ),
    ] {
        let plan = Plan::equal_to_with_conversion(left, scalar, EqualityConversion::Numeric);
        assert_eq!(
            tags(&plan.collect(None, &Budget::default()).unwrap()),
            ["fail", "pass", "pass"]
        );
    }
}

/// `type_insensitive: true` canonicalizes Decimal128 before byte-exact
/// text comparison: numeric value `1.00` converts to `"1"`.
#[test]
fn text_conversion_canonicalizes_decimal128() {
    let plan = Plan::equal_to_with_conversion(
        Column::Chunks(vec![decimal128(&[Some(100), Some(120), None], 3, 2)]),
        scalar_utf8(Some("1")),
        EqualityConversion::Text,
    );
    assert_eq!(
        tags(&plan.collect(None, &Budget::default()).unwrap()),
        ["fail", "pass", "pass"]
    );
}

/// YAML decimal spellings convert through their typed numeric value,
/// not their literal spelling: `0.10` is `"0.1"` and `1e2` is `"100"`
/// under `type_insensitive: true`.
#[test]
fn yaml_numeric_literals_convert_by_value_not_spelling() {
    let batches = table(
        schema(&[("X", DataType::Utf8, true)]),
        vec![("X", utf8(&[Some("0.1"), Some("100"), Some("0.10")]))],
    );
    for (literal, rows) in [("0.10", vec![0]), ("1e2", vec![1])] {
        let yaml = rule(&format!(
            "  all:\n    - name: X\n      operator: equal_to\n      value: {literal}\n      type_insensitive: true"
        ));
        let report = evaluate_yaml(&yaml, "ds", &batches, None, None, &Budget::default());
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(global_rows(&report), rows, "literal {literal}");
    }
}

/// Explicit conversion is the exception to Decimal128/binary-float
/// incompatibility: both forms first convert to the requested common
/// representation.
#[test]
fn numeric_conversion_allows_decimal128_binary_float_mixture() {
    let plan = Plan::equal_to_with_conversion(
        Column::Chunks(vec![decimal128(&[Some(10), Some(11)], 2, 1)]),
        scalar_float64(Some(1.0)),
        EqualityConversion::Numeric,
    );
    assert_eq!(
        tags(&plan.collect(None, &Budget::default()).unwrap()),
        ["fail", "pass"]
    );
}

// ---------------------------------------------------------------------------
// type_insensitive on ordering comparisons
// ---------------------------------------------------------------------------

/// Text-converted ordering compares the formatted texts
/// lexicographically: `"10"` sorts before `"2"` — the inverse of the
/// numeric reading — and absent cells pass.
#[test]
fn ordering_text_conversion_is_lexicographic() {
    let rows: &[(&str, &str)] = &[
        ("10", "2"), // lexicographically less
        ("2", "10"), // lexicographically greater
        ("abc", "abd"),
        ("abc", "abc"),
        ("9", "10"), // lexicographically greater ("9" > "1")
    ];
    let assert = |operator_plan: fn(Column, Operand, EqualityConversion) -> Plan,
                  expected: [&str; 5]| {
        let left = Column::Chunks(vec![utf8(
            &rows.iter().map(|(l, _)| Some(*l)).collect::<Vec<_>>(),
        )]);
        let right = Operand::Column(Column::Chunks(vec![utf8(
            &rows.iter().map(|(_, r)| Some(*r)).collect::<Vec<_>>(),
        )]));
        let plan = operator_plan(left, right, EqualityConversion::Text);
        assert_eq!(
            tags(&plan.collect(None, &Budget::default()).unwrap()),
            expected
        );
    };
    assert(
        Plan::less_than_with_conversion,
        ["fail", "pass", "fail", "pass", "pass"],
    );
    assert(
        Plan::less_than_or_equal_to_with_conversion,
        ["fail", "pass", "fail", "fail", "pass"],
    );
    assert(
        Plan::greater_than_with_conversion,
        ["pass", "fail", "pass", "pass", "fail"],
    );
    assert(
        Plan::greater_than_or_equal_to_with_conversion,
        ["pass", "fail", "pass", "fail", "fail"],
    );
}

/// Numeric-converted ordering reads both sides through the exact
/// decimal cast: `"10"` exceeds `"2"`, `"01"` equals `"1.0"` for the
/// inclusive operators, scientific notation participates, and null,
/// empty, `NaN`, and unconvertible cells pass.
#[test]
fn ordering_numeric_conversion() {
    let lefts: &[Option<&str>] = &[
        Some("10"),
        Some("01"),
        Some("-5"),
        Some("bad"),
        Some(""),
        None,
        Some("1e2"),
        Some("NaN"),
        Some("  .5  "),
    ];
    let rights: &[Option<&str>] = &[
        Some("2"),
        Some("1.0"),
        Some("3"),
        Some("5"),
        Some("5"),
        Some("5"),
        Some("99"),
        Some("5"),
        Some("0.5"),
    ];
    let build = || {
        (
            Column::Chunks(vec![utf8(lefts)]),
            Operand::Column(Column::Chunks(vec![utf8(rights)])),
        )
    };
    let expect = |make: fn(Column, Operand, EqualityConversion) -> Plan, expected: [&str; 9]| {
        let (left, right) = build();
        let plan = make(left, right, EqualityConversion::Numeric);
        assert_eq!(
            tags(&plan.collect(None, &Budget::default()).unwrap()),
            expected
        );
    };
    expect(
        Plan::less_than_with_conversion,
        [
            "pass", "pass", "fail", "pass", "pass", "pass", "pass", "pass", "pass",
        ],
    );
    expect(
        Plan::less_than_or_equal_to_with_conversion,
        [
            "pass", "fail", "fail", "pass", "pass", "pass", "pass", "pass", "fail",
        ],
    );
    expect(
        Plan::greater_than_with_conversion,
        [
            "fail", "pass", "pass", "pass", "pass", "pass", "fail", "pass", "pass",
        ],
    );
    expect(
        Plan::greater_than_or_equal_to_with_conversion,
        [
            "fail", "fail", "pass", "pass", "pass", "pass", "fail", "pass", "fail",
        ],
    );
}

/// Mixed native types convert both directions: an `Int64` left
/// formats into the text or numeric cast, and a `Float64` right uses
/// its shortest decimal display.
#[test]
fn ordering_numeric_conversion_mixed_types() {
    let left = Column::Chunks(vec![int64(&[Some(10), Some(1), None])]);
    let right = Operand::Column(Column::Chunks(vec![utf8(&[
        Some("2"),
        Some("1.0"),
        Some("5"),
    ])]));
    let plan =
        Plan::greater_than_or_equal_to_with_conversion(left, right, EqualityConversion::Numeric);
    assert_eq!(
        tags(&plan.collect(None, &Budget::default()).unwrap()),
        ["fail", "fail", "pass"]
    );

    let left = Column::Chunks(vec![utf8(&[Some("1.5"), Some("0.5"), Some("bad")])]);
    let right = Operand::Column(Column::Chunks(vec![float64(&[
        Some(1.4),
        Some(0.5),
        Some(f64::NAN),
    ])]));
    let plan = Plan::greater_than_with_conversion(left, right, EqualityConversion::Numeric);
    assert_eq!(
        tags(&plan.collect(None, &Budget::default()).unwrap()),
        ["fail", "pass", "pass"]
    );

    let left = Column::Chunks(vec![decimal128(&[Some(150), Some(99)], 10, 2)]);
    let right = Operand::Column(Column::Chunks(vec![utf8(&[Some("1.5"), Some("1")])]));
    let plan = Plan::greater_than_with_conversion(left, right, EqualityConversion::Numeric);
    assert_eq!(
        tags(&plan.collect(None, &Budget::default()).unwrap()),
        ["pass", "pass"]
    );
    let left = Column::Chunks(vec![decimal128(&[Some(150), Some(99)], 10, 2)]);
    let right = Operand::Column(Column::Chunks(vec![utf8(&[Some("1.5"), Some("1")])]));
    let plan =
        Plan::greater_than_or_equal_to_with_conversion(left, right, EqualityConversion::Numeric);
    assert_eq!(
        tags(&plan.collect(None, &Budget::default()).unwrap()),
        ["fail", "pass"]
    );
}

/// YAML `type_insensitive` (`true` and `"numeric"`) flows into the
/// ordering comparisons through rule evaluation.
#[test]
fn yaml_type_insensitive_ordering() {
    let batches = table(
        schema(&[("A", DataType::Utf8, true), ("B", DataType::Utf8, true)]),
        vec![
            (
                "A",
                utf8(&[Some("10"), Some("2"), Some("bad"), Some(""), None]),
            ),
            (
                "B",
                utf8(&[Some("2"), Some("10"), Some("5"), Some("5"), Some("5")]),
            ),
        ],
    );
    let yaml = rule(
        "  all:\n    - name: A\n      operator: less_than\n      value: B\n      type_insensitive: true",
    );
    let report = evaluate_yaml(&yaml, "test-id", &batches, "TEST", None, &Budget::default());
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    // Text conversion: only `"10" < "2"` holds lexicographically.
    assert_eq!(global_rows(&report), [0]);

    let yaml = rule(
        "  all:\n    - name: A\n      operator: less_than\n      value: B\n      type_insensitive: numeric",
    );
    let report = evaluate_yaml(&yaml, "test-id", &batches, "TEST", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // Numeric conversion: only `"2" < "10"` holds.
    assert_eq!(global_rows(&report), [1]);

    let yaml = rule(
        "  all:\n    - name: A\n      operator: greater_than_or_equal_to\n      value: B\n      type_insensitive: numeric",
    );
    let report = evaluate_yaml(&yaml, "test-id", &batches, "TEST", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(global_rows(&report), [0]);
}

/// A numeric scalar literal participates through the same cast, and
/// an unsupported column type stays `incomplete` while a missing
/// column skips — the conversion only widens the accepted families.
#[test]
fn ordering_conversion_scalar_and_type_edges() {
    let batches = table(
        schema(&[("A", DataType::Utf8, true)]),
        vec![("A", utf8(&[Some("10"), Some("1"), Some("bad")]))],
    );
    let yaml = rule(
        "  all:\n    - name: A\n      operator: greater_than\n      value: 2\n      type_insensitive: numeric",
    );
    let report = evaluate_yaml(&yaml, "test-id", &batches, "TEST", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(global_rows(&report), [0]);

    let yaml = rule(
        "  all:\n    - name: A\n      operator: greater_than\n      value: 2\n      type_insensitive: numeric",
    );
    let bool_batches = table(
        schema(&[("A", DataType::Boolean, true)]),
        vec![(
            "A",
            std::sync::Arc::new(arrow_array::BooleanArray::from(vec![Some(true)])),
        )],
    );
    let report = evaluate_yaml(
        &yaml,
        "test-id",
        &bool_batches,
        "TEST",
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);

    let yaml = rule(
        "  all:\n    - name: MISSING\n      operator: less_than\n      value: 2\n      type_insensitive: numeric",
    );
    let report = evaluate_yaml(&yaml, "test-id", &batches, "TEST", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

/// Ordering conversions compose inside Boolean logic like any leaf.
#[test]
fn ordering_conversion_boolean_composition() {
    let batches = table(
        schema(&[("A", DataType::Utf8, true), ("B", DataType::Utf8, true)]),
        vec![
            ("A", utf8(&[Some("10"), Some("2"), Some("5")])),
            ("B", utf8(&[Some("2"), Some("10"), Some("5")])),
        ],
    );
    let yaml = rule(
        "  all:\n    - not:\n        name: A\n        operator: less_than\n        value: B\n        type_insensitive: numeric\n",
    );
    let report = evaluate_yaml(&yaml, "test-id", &batches, "TEST", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // `not(less_than)` is a finding exactly where `2 < 10` does not
    // hold: rows 0 (`10` vs `2`) and 2 (`5` vs `5`).
    assert_eq!(global_rows(&report), [0, 2]);
}

//! Numeric ordering comparisons (`less_than`, `less_than_or_equal_to`,
//! `greater_than`, `greater_than_or_equal_to`) over `Int64`: direct
//! plan evaluation, YAML rule decoding, and Record findings.

use crate::common::*;
use arrow_array::{BooleanArray, RecordBatch};
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, EvaluationError, ExecutionStatus, Operand,
    OutputValue, Plan, RowOrigin, Rule, Scope, Sensitivity,
};
use std::sync::Arc;

fn collect(plan: &Plan) -> Vec<String> {
    tags(&plan.collect(None, &Budget::default()).unwrap())
}

/// `AGE = [-1, 0, 1, null]` against the scalar `0`: each ordering
/// operator fails exactly the rows where the relation holds; the null
/// row always passes.
#[test]
fn int64_ordering_against_scalar() {
    let cases: [(fn(Column, Operand) -> Plan, Vec<&str>); 4] = [
        (Plan::less_than, vec!["fail", "pass", "pass", "pass"]),
        (
            Plan::less_than_or_equal_to,
            vec!["fail", "fail", "pass", "pass"],
        ),
        (Plan::greater_than, vec!["pass", "pass", "fail", "pass"]),
        (
            Plan::greater_than_or_equal_to,
            vec!["pass", "fail", "fail", "pass"],
        ),
    ];
    for (build, expected) in cases {
        let plan = build(
            Column::Chunks(vec![int64(&[Some(-1), Some(0), Some(1), None])]),
            scalar_int64(Some(0)),
        );
        assert_eq!(collect(&plan), expected);
    }
}

/// The same matrix with an `Int64` column operand `LIMIT = [0,0,0,0]`.
#[test]
fn int64_ordering_against_column() {
    let age = || Column::Chunks(vec![int64(&[Some(-1), Some(0), Some(1), None])]);
    let limit = || Operand::Column(Column::Chunks(vec![int64(&[Some(0); 4])]));
    assert_eq!(
        collect(&Plan::less_than(age(), limit())),
        ["fail", "pass", "pass", "pass"]
    );
    assert_eq!(
        collect(&Plan::less_than_or_equal_to(age(), limit())),
        ["fail", "fail", "pass", "pass"]
    );
    assert_eq!(
        collect(&Plan::greater_than(age(), limit())),
        ["pass", "pass", "fail", "pass"]
    );
    assert_eq!(
        collect(&Plan::greater_than_or_equal_to(age(), limit())),
        ["pass", "fail", "fail", "pass"]
    );
}

/// A typed-null `Int64` scalar makes every row pass, and a null in the
/// right column makes that row pass.
#[test]
fn null_operand_passes() {
    let left = || Column::Chunks(vec![int64(&[Some(-1), Some(0), Some(1), None])]);
    for build in [
        Plan::less_than as fn(Column, Operand) -> Plan,
        Plan::less_than_or_equal_to,
        Plan::greater_than,
        Plan::greater_than_or_equal_to,
    ] {
        assert_eq!(
            collect(&build(left(), scalar_int64(None))),
            ["pass", "pass", "pass", "pass"]
        );
    }
    let right = Operand::Column(Column::Chunks(vec![int64(&[
        Some(0),
        None,
        Some(0),
        Some(0),
    ])]));
    assert_eq!(
        collect(&Plan::greater_than(left(), right)),
        ["pass", "pass", "fail", "pass"]
    );
}

/// Ordering operators accept numeric native types and numeric text;
/// other logical types such as Boolean report `UnsupportedType`, even
/// with zero rows.
#[test]
fn ordering_rejects_non_numeric_types() {
    let boolean = || {
        Column::Chunks(vec![
            Arc::new(BooleanArray::from(vec![Some(true)])) as arrow_array::ArrayRef
        ])
    };
    let plan = Plan::less_than(boolean(), scalar_int64(Some(0)));
    assert!(matches!(
        plan.collect(None, &Budget::default()),
        Err(EvaluationError::UnsupportedType { .. })
    ));

    let empty = Plan::greater_than(
        Column::Chunks(vec![int64(&[])]),
        Operand::Column(Column::Chunks(vec![
            Arc::new(BooleanArray::from(Vec::<bool>::new())) as arrow_array::ArrayRef,
        ])),
    );
    assert!(matches!(
        empty.collect(None, &Budget::default()),
        Err(EvaluationError::UnsupportedType { .. })
    ));
}

/// Numeric text columns compare by exact decimal value, not lexical
/// order or binary64 rounding. Null, empty, and unparseable cells pass.
#[test]
fn utf8_numeric_strings_order_exactly() {
    let left = Column::Chunks(vec![utf8(&[
        Some("29.9"),
        Some("9"),
        Some("-10"),
        Some("1.8"),
        Some("N/A"),
        Some(""),
        None,
        Some("9007199254740993"),
    ])]);
    let right = Operand::Column(Column::Chunks(vec![utf8(&[
        Some("30"),
        Some("30"),
        Some("-2"),
        Some("1.80"),
        Some("0"),
        Some("0"),
        Some("0"),
        Some("9007199254740992"),
    ])]));
    assert_eq!(
        collect(&Plan::less_than_or_equal_to(left, right)),
        [
            "fail", "fail", "fail", "fail", "pass", "pass", "pass", "pass"
        ]
    );
}

/// Numeric text interoperates with native integer and float operands
/// in both column and scalar positions.
#[test]
fn utf8_numeric_strings_interoperate_with_native_numbers() {
    let text = || Column::Chunks(vec![utf8(&[Some("29.9"), Some("30"), Some("N/A"), None])]);
    assert_eq!(
        collect(&Plan::less_than_or_equal_to(text(), scalar_int64(Some(30)))),
        ["fail", "fail", "pass", "pass"]
    );
    assert_eq!(
        collect(&Plan::less_than(text(), scalar_float64(Some(30.0)))),
        ["fail", "pass", "pass", "pass"]
    );

    let ints = Column::Chunks(vec![int64(&[Some(29), Some(30), Some(31), None])]);
    assert_eq!(
        collect(&Plan::less_than(ints, scalar_utf8(Some("30")))),
        ["fail", "pass", "pass", "pass"]
    );
    let floats = Column::Chunks(vec![float64(&[Some(29.9), Some(30.0), None])]);
    assert_eq!(
        collect(&Plan::less_than_or_equal_to(
            floats,
            scalar_utf8(Some("30"))
        )),
        ["fail", "fail", "pass"]
    );
}

/// The CORE-900001 shape: original normal-range limits remain text but
/// the upper/lower comparison itself is numeric.
#[test]
fn text_limit_ordering() {
    let upper = Column::Chunks(vec![utf8(&[Some("29.9"), Some("31"), Some("N/A"), None])]);
    let lower = Operand::Column(Column::Chunks(vec![utf8(&[
        Some("30"),
        Some("30"),
        Some("29"),
        Some("29"),
    ])]));
    assert_eq!(
        collect(&Plan::less_than_or_equal_to(upper, lower)),
        ["fail", "pass", "pass", "pass"]
    );
}

/// A comparison reading an absent column is not an error: its rows
/// skip, and a zero-row input simply collects nothing.
#[test]
fn ordering_unknown_column_rows_skip() {
    let batches = table(
        schema(&[("OTHER", DataType::Int64, true)]),
        vec![("OTHER", int64(&[Some(0)]))],
    );
    let plan = Plan::less_than(Column::Name("AGE".to_string()), scalar_int64(Some(0)));
    let outcome = plan.collect(Some(&batches), &Budget::default()).unwrap();
    let tags: Vec<_> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|value| value.unwrap().to_string()))
        .collect();
    assert_eq!(tags, ["skip"]);

    let empty = table(
        schema(&[("OTHER", DataType::Int64, true)]),
        vec![("OTHER", int64(&[]))],
    );
    plan.collect(Some(&empty), &Budget::default()).unwrap();
}

// ---------------------------------------------------------------------------
// YAML rules
// ---------------------------------------------------------------------------

/// A complete rule in the adopted subset; `check` is a raw YAML
/// fragment inserted at a fixed indentation.
fn rule(check: &str) -> String {
    rule_scoped(
        check,
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n",
        "Record",
        "",
    )
}

/// A complete rule with explicit scope, sensitivity, and extra
/// `Outcome` lines.
fn rule_scoped(check: &str, scope: &str, sensitivity: &str, extra_outcome: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE01\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: {sensitivity}\n\
         {scope}\
         Outcome:\n  Message: value mismatch\n{extra_outcome}\
         Check:\n{check}"
    )
}

fn leaf(name: &str, operator: &str, value: &str) -> String {
    format!("    - name: {name}\n      operator: {operator}\n      value: {value}")
}

fn eval(yaml: &str, batches: &[RecordBatch]) -> TestReport {
    evaluate_yaml(yaml, "ds-test", batches, None, None, &Budget::default())
}

/// `AGE less_than_or_equal_to 0` over `[row0], [], [row1, row2, row3]`
/// finds global rows 0 and 1; the second finding keeps its physical
/// origin in batch 2. The column-reference form `value: LIMIT` finds
/// the same rows.
#[test]
fn ordering_findings_across_batches() {
    let table_schema = schema(&[
        ("AGE", DataType::Int64, true),
        ("LIMIT", DataType::Int64, true),
    ]);
    let make = |values: &[Option<i64>]| {
        batch(
            table_schema.clone(),
            vec![
                ("AGE", int64(values)),
                ("LIMIT", int64(&vec![Some(0); values.len()])),
            ],
        )
    };
    let batches = vec![
        make(&[Some(-1)]),
        RecordBatch::new_empty(table_schema.clone()),
        make(&[Some(0), Some(1), None]),
    ];
    for value in ["0", "LIMIT"] {
        let yaml = rule(&format!(
            "  all:\n{}",
            leaf("AGE", "less_than_or_equal_to", value)
        ));
        let report = eval(&yaml, &batches);
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "value: {value}"
        );
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        let origins: Vec<RowOrigin> = report
            .record_findings()
            .iter()
            .map(|f| f.origin())
            .collect();
        assert_eq!(
            origins,
            [
                RowOrigin {
                    batch_ordinal: 0,
                    row_in_batch: 0,
                    global_row: 0
                },
                RowOrigin {
                    batch_ordinal: 2,
                    row_in_batch: 0,
                    global_row: 1
                }
            ],
            "value: {value}"
        );
    }
}

/// The CORE-900003 negative shape: `all(non_empty --STDY,
/// non_empty --DY, --STDY greater_than --DY)` on `CESTDY = [8, 3]` and
/// `CEDY = [8, 1]` finds only row 1.
#[test]
fn column_reference_ordering_with_domain_expansion() {
    let table_schema = schema(&[
        ("CESTDY", DataType::Int64, true),
        ("CEDY", DataType::Int64, true),
    ]);
    let batches = table(
        table_schema,
        vec![
            ("CESTDY", int64(&[Some(8), Some(3)])),
            ("CEDY", int64(&[Some(8), Some(1)])),
        ],
    );
    let yaml = rule(
        "  all:\n    - name: --STDY\n      operator: non_empty\n\
         \x20   - name: --DY\n      operator: non_empty\n\
         \x20   - name: --STDY\n      operator: greater_than\n      value: --DY",
    );
    let report = evaluate_yaml(&yaml, "CE", &batches, "CE", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row)
        .collect();
    assert_eq!(rows, [1]);
}

/// A type-mismatched or missing operand column is `incomplete` before
/// any batch is scanned, including on a zero-row input; correct types
/// with zero rows are `succeeded` with `skip`.
#[test]
fn ordering_column_resolution_is_incomplete() {
    for (batches, label) in [
        (
            table(
                schema(&[("AGE", DataType::Boolean, true)]),
                vec![(
                    "AGE",
                    Arc::new(BooleanArray::from(vec![Some(true)])) as arrow_array::ArrayRef,
                )],
            ),
            "boolean left column",
        ),
        (
            vec![RecordBatch::new_empty(schema(&[(
                "AGE",
                DataType::Boolean,
                true,
            )]))],
            "zero-row mismatched type",
        ),
    ] {
        // `value: AGE` on a Boolean left mismatches the ordering domain.
        let yaml = rule(&format!("  all:\n{}", leaf("AGE", "greater_than", "0")));
        let report = eval(&yaml, &batches);
        assert_eq!(
            report.status(),
            ExecutionStatus::Incomplete,
            "case: {label}"
        );
        assert!(report.record_findings().is_empty());
    }

    // `value: LIMIT` resolves a string operand as a column reference;
    // absent, the rows skip rather than reporting incomplete — with or
    // without rows to scan.
    for (batches, label) in [
        (
            table(
                schema(&[("AGE", DataType::Int64, true)]),
                vec![("AGE", int64(&[Some(1)]))],
            ),
            "missing right column",
        ),
        (
            vec![RecordBatch::new_empty(schema(&[(
                "AGE",
                DataType::Int64,
                true,
            )]))],
            "zero-row missing column",
        ),
    ] {
        let yaml = rule(&format!("  all:\n{}", leaf("AGE", "greater_than", "LIMIT")));
        let report = eval(&yaml, &batches);
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "case: {label}");
        assert_eq!(report.outcome(), Some(CheckOutcome::Skip), "case: {label}");
        assert!(report.record_findings().is_empty());
    }

    let empty = vec![RecordBatch::new_empty(schema(&[(
        "AGE",
        DataType::Int64,
        true,
    )]))];
    let yaml = rule(&format!("  all:\n{}", leaf("AGE", "less_than", "0")));
    let report = eval(&yaml, &empty);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

/// `value_is_literal` does not change numeric resolution: a numeric
/// string literal parses as decimal text under an ordering operator,
/// while integer and float literals evaluate normally against an
/// `Int64` column through exact mixed numeric comparison.
#[test]
fn ordering_literal_flag_and_float_operand() {
    let batches = table(
        schema(&[("AGE", DataType::Int64, true)]),
        vec![("AGE", int64(&[Some(3), Some(7)]))],
    );

    let flagged_string = rule(&format!(
        "  all:\n{}\n      value_is_literal: true",
        leaf("AGE", "greater_than", "\"5\"")
    ));
    let report = eval(&flagged_string, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|f| f.origin().global_row)
            .collect::<Vec<_>>(),
        [1]
    );

    let flagged_integer = rule(&format!(
        "  all:\n{}\n      value_is_literal: true",
        leaf("AGE", "greater_than", "5")
    ));
    let report = eval(&flagged_integer, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|f| f.origin().global_row)
            .collect::<Vec<_>>(),
        [1]
    );

    // A float literal compares exactly against the Int64 column.
    let float_literal = rule(&format!("  all:\n{}", leaf("AGE", "less_than", "0.5")));
    let report = eval(&float_literal, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

// ---------------------------------------------------------------------------
// Float64 ordering
// ---------------------------------------------------------------------------

/// The Float64 acceptance matrix `X = [-0.5, -0.0, 0.5, null, NaN, +∞,
/// -∞]` against scalar `0`. An `Int64` scalar `0` and a `Float64`
/// scalar `0.0` bind identically: null and NaN rows pass, `-0.0`
/// equals `0`, and the infinities compare numerically.
#[test]
fn float64_ordering_against_scalar() {
    let x = || {
        Column::Chunks(vec![float64(&[
            Some(-0.5),
            Some(-0.0),
            Some(0.5),
            None,
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(f64::NEG_INFINITY),
        ])])
    };
    let cases: [(fn(Column, Operand) -> Plan, Vec<&str>); 4] = [
        (
            Plan::less_than,
            vec!["fail", "pass", "pass", "pass", "pass", "pass", "fail"],
        ),
        (
            Plan::less_than_or_equal_to,
            vec!["fail", "fail", "pass", "pass", "pass", "pass", "fail"],
        ),
        (
            Plan::greater_than,
            vec!["pass", "pass", "fail", "pass", "pass", "fail", "pass"],
        ),
        (
            Plan::greater_than_or_equal_to,
            vec!["pass", "fail", "fail", "pass", "pass", "fail", "pass"],
        ),
    ];
    for (build, expected) in cases {
        assert_eq!(
            collect(&build(x(), scalar_int64(Some(0)))),
            expected,
            "Int64 scalar"
        );
        assert_eq!(
            collect(&build(x(), scalar_float64(Some(0.0)))),
            expected,
            "Float64 scalar"
        );
    }
}

/// `X greater_than 0.25` with a Float64 literal: only `0.5` and `+∞`
/// fail.
#[test]
fn float64_fractional_literal() {
    let x = Column::Chunks(vec![float64(&[
        Some(-0.5),
        Some(-0.0),
        Some(0.5),
        None,
        Some(f64::NAN),
        Some(f64::INFINITY),
        Some(f64::NEG_INFINITY),
    ])]);
    assert_eq!(
        collect(&Plan::greater_than(x, scalar_float64(Some(0.25)))),
        ["pass", "pass", "fail", "pass", "pass", "fail", "pass"]
    );
}

/// A Float64 column operand compares per row; NaN on either side
/// passes.
#[test]
fn float64_column_against_column() {
    let left = Column::Chunks(vec![float64(&[Some(1.0), Some(f64::NAN), Some(0.5), None])]);
    let right = Operand::Column(Column::Chunks(vec![float64(&[
        Some(0.5),
        Some(0.5),
        Some(f64::NAN),
        Some(0.5),
    ])]));
    assert_eq!(
        collect(&Plan::greater_than(left, right)),
        ["fail", "pass", "pass", "pass"]
    );
}

/// `Int64` scalars compare exactly against `Float64` columns without
/// rounding through binary64. The decisive cases are `2^53 + 1` and
/// `i64::MAX`, neither of which has an exact `Float64` representation.
#[test]
fn int64_scalar_exactness() {
    // `2^53` exactly as a float is still below the integer `2^53 + 1`;
    // rounding the integer to Float64 would incorrectly make them equal.
    let plan = Plan::less_than(
        Column::Chunks(vec![float64(&[Some(9007199254740992.0)])]),
        scalar_int64(Some((1i64 << 53) + 1)),
    );
    assert_eq!(collect(&plan), ["fail"]);

    // `i64::MAX` is strictly below `2^63` even though casting it to
    // `f64` rounds up to exactly `2^63`.
    let plan = Plan::greater_than(
        Column::Chunks(vec![float64(&[Some(9223372036854775808.0)])]),
        scalar_int64(Some(i64::MAX)),
    );
    assert_eq!(collect(&plan), ["fail"]);

    // `i64::MIN` is exactly representable and equals `-2^63`; `-0.0`
    // equals integer zero.
    let plan = Plan::greater_than_or_equal_to(
        Column::Chunks(vec![float64(&[Some(-9223372036854775808.0)])]),
        scalar_int64(Some(i64::MIN)),
    );
    assert_eq!(collect(&plan), ["fail"]);
    let plan = Plan::less_than_or_equal_to(
        Column::Chunks(vec![float64(&[Some(-0.0)])]),
        scalar_int64(Some(0)),
    );
    assert_eq!(collect(&plan), ["fail"]);

    // Mixed scalar comparison is preflight-valid even with zero rows,
    // and a typed-null scalar passes every row.
    let empty = Plan::less_than(
        Column::Chunks(vec![float64(&[])]),
        scalar_int64(Some(i64::MAX)),
    );
    assert!(empty.collect(None, &Budget::default()).is_ok());
    let plan = Plan::greater_than(
        Column::Chunks(vec![float64(&[Some(1.0)])]),
        scalar_int64(None),
    );
    assert_eq!(collect(&plan), ["pass"]);
}

/// Mixed numeric column pairs and a `Float64` scalar against an
/// `Int64` column compare exactly, including with zero rows.
#[test]
fn mixed_numeric_types_compare_exactly() {
    let int_left = || Column::Chunks(vec![int64(&[Some(1), Some(2), None])]);
    let float_left = || Column::Chunks(vec![float64(&[Some(1.0), Some(1.5), None])]);
    let int_right = || Operand::Column(Column::Chunks(vec![int64(&[Some(1), Some(1), Some(1)])]));
    let float_right = || {
        Operand::Column(Column::Chunks(vec![float64(&[
            Some(1.0),
            Some(1.5),
            Some(1.0),
        ])]))
    };
    assert_eq!(
        collect(&Plan::greater_than(int_left(), float_right())),
        ["pass", "fail", "pass"]
    );
    assert_eq!(
        collect(&Plan::greater_than(float_left(), int_right())),
        ["pass", "fail", "pass"]
    );
    assert_eq!(
        collect(&Plan::greater_than(int_left(), scalar_float64(Some(1.5)))),
        ["pass", "fail", "pass"]
    );
    for plan in [
        Plan::greater_than(
            Column::Chunks(vec![int64(&[])]),
            Operand::Column(Column::Chunks(vec![float64(&[])])),
        ),
        Plan::greater_than(
            Column::Chunks(vec![float64(&[])]),
            Operand::Column(Column::Chunks(vec![int64(&[])])),
        ),
        Plan::greater_than(Column::Chunks(vec![int64(&[])]), scalar_float64(Some(1.0))),
    ] {
        assert!(plan.collect(None, &Budget::default()).is_ok());
    }
}

/// Chunk-boundary spans in standalone mode keep independent left and
/// right offsets while comparing exact mixed numerics.
#[test]
fn mixed_numeric_chunk_spans_align() {
    let left = Column::Chunks(vec![
        int64(&[Some(0)]),
        int64(&[Some((1i64 << 53) + 1), Some(1)]),
    ]);
    let right = Operand::Column(Column::Chunks(vec![
        float64(&[Some(0.5), Some(9007199254740992.0)]),
        float64(&[Some(2.0)]),
    ]));
    assert_eq!(
        collect(&Plan::greater_than(left, right)),
        ["pass", "fail", "pass"]
    );
}

/// Equality operators compare native numeric values exactly, including
/// binary floating-point values and large integer/float mixtures.
#[test]
fn equality_compares_float64_and_mixed_numerics() {
    for build in [
        Plan::equal_to as fn(Column, Operand) -> Plan,
        Plan::not_equal_to,
    ] {
        let both = build(
            Column::Chunks(vec![float64(&[Some(1.0)])]),
            Operand::Column(Column::Chunks(vec![float64(&[Some(1.0)])])),
        );
        assert!(both.collect(None, &Budget::default()).is_ok());
        let mixed = build(
            Column::Chunks(vec![int64(&[Some(1)])]),
            scalar_float64(Some(1.0)),
        );
        assert!(mixed.collect(None, &Budget::default()).is_ok());
    }
    assert_eq!(
        collect(&Plan::equal_to(
            Column::Chunks(vec![float64(&[
                Some(1.0),
                Some(-0.0),
                Some(f64::NAN),
                None
            ])]),
            scalar_float64(Some(0.0)),
        )),
        ["pass", "fail", "pass", "pass"]
    );
}

/// The Float64 `X` matrix through `evaluate_rule`: `value: 0` (Int64
/// literal) and `value: 0.0` (Float64 literal) produce identical
/// findings, and `0.25` fires only at `0.5` and `+∞`.
#[test]
fn float64_yaml_findings() {
    let table_schema = schema(&[("X", DataType::Float64, true)]);
    let batches = table(
        table_schema,
        vec![(
            "X",
            float64(&[
                Some(-0.5),
                Some(-0.0),
                Some(0.5),
                None,
                Some(f64::NAN),
                Some(f64::INFINITY),
                Some(f64::NEG_INFINITY),
            ]),
        )],
    );
    let found = |yaml: &str| {
        let report = eval(yaml, &batches);
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        report
            .record_findings()
            .iter()
            .map(|f| f.origin().global_row)
            .collect::<Vec<_>>()
    };
    for (operator, value, expected) in [
        ("less_than", "0", vec![0, 6]),
        ("less_than", "0.0", vec![0, 6]),
        ("less_than_or_equal_to", "0.0", vec![0, 1, 6]),
        ("greater_than", "0", vec![2, 5]),
        ("greater_than", "0.0", vec![2, 5]),
        ("greater_than_or_equal_to", "0.0", vec![1, 2, 5]),
        ("greater_than", "0.25", vec![2, 5]),
    ] {
        let yaml = rule(&format!("  all:\n{}", leaf("X", operator, value)));
        assert_eq!(found(&yaml), expected, "{operator} {value}");
    }
}

/// Non-finite literals under an ordering operator flag `unsupported` at the
/// `value` path before any batch is loaded.
#[test]
fn float_literal_unsupported_cases() {
    let batches = table(
        schema(&[("X", DataType::Float64, true)]),
        vec![("X", float64(&[Some(1.0)]))],
    );

    for value in [".inf", "-.inf", ".nan", "1e400"] {
        let yaml = rule(&format!("  all:\n{}", leaf("X", "greater_than", value)));
        let mut loaded = false;
        let report = evaluate_yaml_loader(
            &yaml,
            "ds-test",
            None,
            None,
            &Budget::default(),
            || -> Result<&[RecordBatch], std::convert::Infallible> {
                loaded = true;
                Ok(batches.as_slice())
            },
        )
        .unwrap();
        assert!(!loaded, "loader must not run for value: {value}");
        assert_eq!(
            report.status(),
            ExecutionStatus::Unsupported,
            "value: {value}"
        );
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some("Check.all[0].value"),
            "value: {value}"
        );
    }
}

/// A float literal against an `Int64` column and mixed numeric column
/// pairs compare exactly through YAML rules, including with zero rows.
#[test]
fn yaml_mixed_numeric_compares_exactly() {
    let int_col = schema(&[("X", DataType::Int64, true)]);
    for (batches, label) in [
        (
            table(int_col.clone(), vec![("X", int64(&[Some(1), Some(2)]))]),
            "float literal vs Int64 column",
        ),
        (
            vec![RecordBatch::new_empty(int_col.clone())],
            "zero-row float literal vs Int64 column",
        ),
    ] {
        let yaml = rule(&format!("  all:\n{}", leaf("X", "greater_than", "1.5")));
        let report = eval(&yaml, &batches);
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "case: {label}");
        let rows: Vec<usize> = report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect();
        assert_eq!(
            rows,
            if label.starts_with("zero-row") {
                Vec::new()
            } else {
                vec![1]
            },
            "case: {label}"
        );
    }

    // An `Int64` column compared against an absent column still skips
    // its rows instead of reporting incomplete.
    let missing = table(int_col.clone(), vec![("X", int64(&[Some(1)]))]);
    let yaml = rule(&format!("  all:\n{}", leaf("X", "greater_than", "Y")));
    let report = eval(&yaml, &missing);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    // Int64 column against a Float64 column.
    let mixed_schema = schema(&[("X", DataType::Int64, true), ("Y", DataType::Float64, true)]);
    let both = table(
        mixed_schema.clone(),
        vec![
            ("X", int64(&[Some(1), Some(2)])),
            ("Y", float64(&[Some(1.0), Some(1.5)])),
        ],
    );
    let yaml = rule(&format!("  all:\n{}", leaf("X", "greater_than", "Y")));
    let report = eval(&yaml, &both);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [1]
    );
    let empty = vec![RecordBatch::new_empty(mixed_schema)];
    let report = eval(&yaml, &empty);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

// ---------------------------------------------------------------------------
// Float64 Record output values (CORE-900002 negative shape)
// ---------------------------------------------------------------------------

/// The CORE-900002 negative: domain `BE`, class `EVENTS`, Float64
/// `BEDY = [10.0, 1.0, 3.0]` and `BESTDY = [10.0, 0.1, 2.9]`, with
/// `non_empty` on both columns and `BEDY greater_than BESTDY` under
/// `all`. Findings carry the original `f64` output values.
fn bedy_yaml() -> String {
    rule_scoped(
        "  all:\n    - name: BEDY\n      operator: non_empty\n\
         \x20   - name: BESTDY\n      operator: non_empty\n\
         \x20   - name: BEDY\n      operator: greater_than\n      value: BESTDY",
        "Scope:\n  Classes:\n    Include: [EVENTS]\n  Domains:\n    Include: [BE]\n",
        "Record",
        "  Output Variables: [BEDY, BESTDY]\n",
    )
}

fn bedy_eval<'a>(batches: &'a [RecordBatch]) -> TestReport {
    evaluate_yaml(
        &bedy_yaml(),
        "BE",
        batches,
        "BE",
        "EVENTS",
        &Budget::default(),
    )
}

fn be_columns() -> (
    std::sync::Arc<arrow_schema::Schema>,
    Vec<arrow_array::ArrayRef>,
) {
    (
        schema(&[
            ("BEDY", DataType::Float64, true),
            ("BESTDY", DataType::Float64, true),
        ]),
        vec![
            float64(&[Some(10.0), Some(1.0), Some(3.0)]),
            float64(&[Some(10.0), Some(0.1), Some(2.9)]),
        ],
    )
}

/// Rows 1 and 2 fail; `BESTDY` keeps `0.1`/`2.9` and `BEDY` keeps
/// `1.0`/`3.0` as `Float64` output values.
#[test]
fn float64_output_values() {
    let (table_schema, columns) = be_columns();
    let batches = vec![RecordBatch::try_new(table_schema, columns).unwrap()];
    let report = bedy_eval(&batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    for (finding, row, bedy, bestdy) in [(&findings[0], 1, 1.0, 0.1), (&findings[1], 2, 3.0, 2.9)] {
        assert_eq!(finding.origin().global_row, row);
        assert_eq!(finding.values()[0].name(), "BEDY");
        assert_eq!(finding.values()[0].value(), &OutputValue::Float64(bedy));
        assert_eq!(finding.values()[1].name(), "BESTDY");
        assert_eq!(finding.values()[1].value(), &OutputValue::Float64(bestdy));
    }
}

/// The same input split `[row0], [], [row1, row2]` keeps physical
/// origins: batch 2 rows 0 and 1, global rows 1 and 2.
#[test]
fn float64_findings_keep_origins_across_batches() {
    let (table_schema, columns) = be_columns();
    let batches = vec![
        RecordBatch::try_new(
            table_schema.clone(),
            columns.iter().map(|c| c.slice(0, 1)).collect(),
        )
        .unwrap(),
        RecordBatch::new_empty(table_schema.clone()),
        RecordBatch::try_new(
            table_schema,
            columns.iter().map(|c| c.slice(1, 2)).collect(),
        )
        .unwrap(),
    ];
    let report = bedy_eval(&batches);
    let origins: Vec<RowOrigin> = report
        .record_findings()
        .iter()
        .map(|f| f.origin())
        .collect();
    assert_eq!(
        origins,
        [
            RowOrigin {
                batch_ordinal: 2,
                row_in_batch: 0,
                global_row: 1
            },
            RowOrigin {
                batch_ordinal: 2,
                row_in_batch: 1,
                global_row: 2
            }
        ]
    );
}

/// An Arrow null output cell on a finding row stays `OutputValue::Null`.
#[test]
fn float64_null_output_value() {
    let table_schema = schema(&[
        ("X", DataType::Float64, true),
        ("Y", DataType::Float64, true),
        ("MISS", DataType::Float64, true),
    ]);
    let batches = table(
        table_schema,
        vec![
            ("X", float64(&[Some(2.0)])),
            ("Y", float64(&[Some(1.0)])),
            ("MISS", float64(&[None])),
        ],
    );
    let yaml = rule_scoped(
        &format!("  all:\n{}", leaf("X", "greater_than", "Y")),
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n",
        "Record",
        "  Output Variables: [X, MISS]\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let finding = &report.record_findings()[0];
    assert_eq!(finding.values()[0].value(), &OutputValue::Float64(2.0));
    assert_eq!(finding.values()[1].value(), &OutputValue::Null);
}

/// `Dataset` sensitivity projects a `Float64` output column as
/// positional decimal text with the rows that produced each value.
#[test]
fn dataset_sensitivity_projects_float64_output() {
    let (table_schema, columns) = be_columns();
    let batches = vec![RecordBatch::try_new(table_schema, columns).unwrap()];
    let yaml = rule_scoped(
        &format!("  all:\n{}", leaf("BEDY", "greater_than", "BESTDY")),
        "Scope:\n  Classes:\n    Include: [EVENTS]\n  Domains:\n    Include: [BE]\n",
        "Dataset",
        "  Output Variables: [BESTDY]\n",
    );
    let report = evaluate_yaml(&yaml, "BE", &batches, "BE", "EVENTS", &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.values()[0].name(), "BESTDY");
    assert_eq!(finding.values()[0].value(), "10, 0.1, 2.9");
    assert_eq!(
        finding.values()[0]
            .contributions()
            .iter()
            .map(|contribution| (contribution.value(), contribution.rows().len()))
            .collect::<Vec<_>>(),
        [("10", 1), ("0.1", 1), ("2.9", 1)]
    );
}

/// A YAML integer literal that has no exact `Float64` representation
/// (`2^53 + 1`) still compares exactly against a `Float64` column,
/// including preflight on zero rows.
#[test]
fn yaml_inexact_integer_literal_compares_exactly() {
    let float_schema = schema(&[("X", DataType::Float64, true)]);
    let yaml = rule(&format!(
        "  all:\n{}",
        leaf("X", "less_than", "9007199254740993")
    ));
    let batches = table(
        float_schema.clone(),
        vec![("X", float64(&[Some(9007199254740992.0)]))],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [0]
    );

    let empty = vec![RecordBatch::new_empty(float_schema)];
    let report = eval(&yaml, &empty);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

/// The actual CORE-900002 mixed-type shape: `BEDY` infers as `Int64`
/// while `BESTDY` infers as `Float64`; exact mixed ordering compares
/// them without forcing one input type.
#[test]
fn int64_bedy_against_float64_bestdy() {
    let table_schema = schema(&[
        ("BEDY", DataType::Int64, true),
        ("BESTDY", DataType::Float64, true),
    ]);
    let batches = table(
        table_schema,
        vec![
            ("BEDY", int64(&[Some(10), Some(1), Some(3)])),
            ("BESTDY", float64(&[Some(10.0), Some(0.1), Some(2.9)])),
        ],
    );
    let report = bedy_eval(&batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [1, 2]
    );
}

// ---------------------------------------------------------------------------
// Dataset-JSON numeric comparison types (Float32 and Decimal128)
// ---------------------------------------------------------------------------

/// Float32 participates in equality and ordering as a native binary
/// float. Widening to Float64 is exact, so a Float32 `0.1` does not
/// equal the different Float64 literal `0.1`, while `-0.0` equals `0.0`.
#[test]
fn float32_compares_as_binary_float() {
    assert_eq!(
        collect(&Plan::equal_to(
            Column::Chunks(vec![float32(&[
                Some(0.5),
                Some(-0.0),
                Some(f32::NAN),
                None
            ])]),
            scalar_float32(Some(0.0)),
        )),
        ["pass", "fail", "pass", "pass"]
    );
    assert_eq!(
        collect(&Plan::equal_to(
            Column::Chunks(vec![float32(&[Some(0.1), Some(0.5)])]),
            scalar_float64(Some(0.1)),
        )),
        ["pass", "pass"]
    );
    assert_eq!(
        collect(&Plan::greater_than(
            Column::Chunks(vec![float32(&[Some(0.1), Some(0.5)])]),
            scalar_float64(Some(0.1)),
        )),
        ["fail", "fail"]
    );
}

/// Decimal128 equality and integer/decimal mixed comparisons are exact
/// mathematical comparisons across scale and preserve large integers.
#[test]
fn decimal128_compares_exactly() {
    let left = Column::Chunks(vec![decimal128(
        &[Some(120), Some(119), Some(0), None],
        3,
        2,
    )]);
    assert_eq!(
        collect(&Plan::equal_to(
            left.clone(),
            scalar_decimal128(Some(12), 2, 1),
        )),
        ["fail", "pass", "pass", "pass"]
    );

    let decimal = Column::Chunks(vec![decimal128(&[Some(1001), Some(1000)], 4, 3)]);
    assert_eq!(
        collect(&Plan::greater_than(decimal, scalar_int64(Some(1)))),
        ["fail", "pass"]
    );
    assert_eq!(
        collect(&Plan::equal_to(
            Column::Chunks(vec![decimal128(&[Some(1000)], 4, 3)]),
            scalar_int64(Some(1)),
        )),
        ["fail"]
    );
}

/// Decimal128 and binary floating point are incompatible outside an
/// explicit numeric conversion, including on equality.
#[test]
fn decimal128_binary_float_is_incompatible() {
    let error = match Plan::equal_to(
        Column::Chunks(vec![decimal128(&[Some(1)], 1, 0)]),
        scalar_float64(Some(1.0)),
    )
    .collect(None, &Budget::default())
    {
        Err(error) => error,
        Ok(_) => panic!("decimal/binary-float equality must be incompatible"),
    };
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));
}

/// A YAML decimal literal retains its exact spelling against a
/// Decimal128 column instead of rounding through binary64.
#[test]
fn yaml_decimal_literal_preserves_exact_precision() {
    let batches = table(
        schema(&[("X", DataType::Decimal128(19, 18), true)]),
        vec![(
            "X",
            decimal128(
                &[
                    Some(1_000_000_000_000_000_001),
                    Some(1_000_000_000_000_000_000),
                ],
                19,
                18,
            ),
        )],
    );
    let yaml = rule(&format!(
        "  all:\n{}",
        leaf("X", "equal_to", "1.000000000000000001")
    ));
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [0]
    );
}

/// YAML decimal spellings that no Decimal128 precision/scale can carry
/// are binding-time incompatibilities when the other side is Decimal128.
#[test]
fn yaml_decimal_literal_rejects_unrepresentable_decimal() {
    for literal in ["1e40", "1e-39"] {
        let batches = table(
            schema(&[("X", DataType::Decimal128(1, 0), true)]),
            vec![("X", decimal128(&[Some(1)], 1, 0))],
        );
        let yaml = rule(&format!("  all:\n{}", leaf("X", "equal_to", literal)));
        let report = eval(&yaml, &batches);
        assert_eq!(report.status(), ExecutionStatus::Incomplete, "{literal}");
    }
}

/// Fractional zeroes that make the literal spelling exceed Decimal128
/// are insignificant: the exact value still binds when removing them
/// leaves a representable coefficient and scale.
#[test]
fn yaml_decimal_literal_trims_unrepresentable_fractional_zeroes() {
    let batches = table(
        schema(&[("X", DataType::Decimal128(1, 0), true)]),
        vec![("X", decimal128(&[Some(1), Some(2)], 1, 0))],
    );
    let literal = format!("1.{}", "0".repeat(40));
    let yaml = rule(&format!(
        "  all:
{}",
        leaf("X", "equal_to", &literal)
    ));
    let report = eval(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{literal}: {:?}",
        report.diagnostic()
    );
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [0]
    );

    let zeroes = table(
        schema(&[("X", DataType::Decimal128(1, 0), true)]),
        vec![("X", decimal128(&[Some(0), Some(1)], 1, 0))],
    );
    let yaml = rule(
        "  all:
    - name: X
      operator: equal_to
      value: 0e-40",
    );
    let report = eval(&yaml, &zeroes);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "0e-40: {:?}",
        report.diagnostic()
    );
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [0]
    );
}

/// Numeric strings order against Decimal128 by exact parsed decimal
/// value; Decimal128 scale differences do not change the value.
#[test]
fn decimal128_numeric_string_ordering_is_exact() {
    let batches = table(
        schema(&[("X", DataType::Decimal128(3, 2), true)]),
        vec![(
            "X",
            decimal128(&[Some(9), Some(10), Some(11), Some(100), None], 3, 2),
        )],
    );
    let check = format!(
        "  all:\n{}\n      value_is_literal: true",
        leaf("X", "greater_than", "\"0.10\"")
    );
    let yaml = rule(&check);
    let report = eval(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}; yaml: {yaml}",
        report.diagnostic()
    );
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [2, 3]
    );
}

/// Code-built value-carrying Float32 and Decimal128 scalar operands
/// survive typed-rule conversion and schema validation rather than
/// being rejected as escaped literals.
#[test]
fn code_built_float32_and_decimal128_scalars_are_accepted() {
    for (data_type, array, scalar) in [
        (
            DataType::Float32,
            float32(&[Some(0.0), Some(-0.0), Some(1.0)]),
            scalar_float32(Some(0.0)),
        ),
        (
            DataType::Decimal128(3, 2),
            decimal128(&[Some(0), Some(100)], 3, 2),
            scalar_decimal128(Some(0), 2, 1),
        ),
    ] {
        let batches = table(
            schema(&[("X", data_type.clone(), true)]),
            vec![("X", array)],
        );
        let rule = Rule::record_data(
            Plan::all([Plan::equal_to(Column::Name("X".to_string()), scalar)]),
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
                &[DatasetEntry::new("ds")],
                &Budget::default(),
                |_| -> Result<Option<Vec<RecordBatch>>, String> { Ok(Some(batches.clone())) },
            )
            .unwrap();
        assert_eq!(
            submission.status(),
            ExecutionStatus::Succeeded,
            "submission diagnostic: {:?}",
            submission.diagnostic()
        );
        let report = select(submission, "ds");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{:?}",
            report.diagnostic()
        );
        let expected: Vec<usize> = if data_type == DataType::Float32 {
            vec![0, 1]
        } else {
            vec![0]
        };
        assert_eq!(
            report
                .record_findings()
                .iter()
                .map(|finding| finding.origin().global_row)
                .collect::<Vec<_>>(),
            expected
        );
    }
}

/// A negative Decimal128 scale is a binding-time incompatibility even
/// though Arrow can carry the type.
#[test]
fn decimal128_negative_scale_is_incompatible() {
    let field_schema = schema(&[("X", DataType::Decimal128(2, -1), true)]);
    let batches = table(
        field_schema.clone(),
        vec![("X", decimal128(&[Some(1)], 2, -1))],
    );
    let yaml = rule(&format!("  all:\n{}", leaf("X", "equal_to", "1")));
    for batches in [batches, vec![RecordBatch::new_empty(field_schema)]] {
        let report = eval(&yaml, &batches);
        assert_eq!(report.status(), ExecutionStatus::Incomplete);
    }
}

/// A scalar `max` over Float32 projects the source Float32 type in
/// rule evaluation: conversion back to text uses Float32's shortest
/// decimal spelling rather than the widened binary64 payload.
#[test]
fn float32_max_projection_preserves_float32_type() {
    let batches = table(
        schema(&[("X", DataType::Float32, true)]),
        vec![("X", float32(&[Some(0.123456789_f32), None]))],
    );
    let yaml = rule(
        "  all:\n    - name: $max\n      operator: equal_to\n      value: \"0.12345679\"\n      value_is_literal: true\n      type_insensitive: true\nOperations:\n  - id: $max\n    name: X\n    operator: max\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
}

/// Decimal/integer comparisons do not align scales through an
/// overflowing integer multiplication: the largest Decimal128 coefficient
/// and a 38-digit scale compare mathematically.
#[test]
fn decimal128_extreme_scales_do_not_overflow_alignment() {
    let maximum = (10i128.pow(38)) - 1;
    assert_eq!(
        collect(&Plan::greater_than(
            Column::Chunks(vec![decimal128(&[Some(maximum)], 38, 0)]),
            scalar_int64(Some(1)),
        )),
        ["fail"]
    );
    assert_eq!(
        collect(&Plan::greater_than(
            Column::Chunks(vec![decimal128(&[Some(1)], 38, 38)]),
            scalar_int64(Some(0)),
        )),
        ["fail"]
    );
}

/// Decimal128/binary-float incompatibility is validated before row
/// scanning, so even an incompatible empty table is `incomplete`.
#[test]
fn decimal128_binary_float_empty_table_is_incompatible() {
    let batches = vec![RecordBatch::new_empty(schema(&[
        ("X", DataType::Decimal128(1, 0), true),
        ("Y", DataType::Float64, true),
    ]))];
    let yaml = rule(&format!("  all:\n{}", leaf("X", "equal_to", "Y")));
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

/// YAML decimal literals keep their own precision and scale rather than
/// the Decimal128 column's scale: `0.125` remains a three-scale boundary
/// beside `Decimal128(5, 2)`, while `1000.0` still equals numeric `1000`.
#[test]
fn yaml_decimal_literals_ignore_column_scale() {
    let batches = table(
        schema(&[("X", DataType::Decimal128(5, 2), true)]),
        vec![("X", decimal128(&[Some(12), Some(13), Some(100000)], 5, 2))],
    );

    let yaml = rule(&format!("  all:\n{}", leaf("X", "greater_than", "0.125")));
    let report = eval(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [1, 2]
    );

    let yaml = rule(&format!("  all:\n{}", leaf("X", "equal_to", "1000.0")));
    let report = eval(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [2]
    );
}

/// The same high-precision YAML spelling depends on the operand type:
/// against an Int64 column it stays a legacy Float64 literal and rounds
/// to `1.0`, unlike the exact Decimal128 interpretation.
#[test]
fn yaml_high_precision_literal_is_float64_against_int64() {
    let batches = table(
        schema(&[("X", DataType::Int64, true)]),
        vec![("X", int64(&[Some(1), Some(0)]))],
    );
    let yaml = rule(&format!(
        "  all:\n{}",
        leaf("X", "equal_to", "1.000000000000000001")
    ));
    let report = eval(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [0]
    );
}

/// Mixed numeric/text ordering formats Float32 through its shortest
/// round-trip spelling, so Float32 `0.1` and text `"0.1"` satisfy both
/// inclusive comparisons but neither strict inequality.
#[test]
fn float32_numeric_text_ordering_uses_float32_spelling() {
    let left = || Column::Chunks(vec![float32(&[Some(0.1)])]);
    let right = || scalar_utf8(Some("0.1"));
    assert_eq!(
        collect(&Plan::less_than_or_equal_to(left(), right())),
        ["fail"]
    );
    assert_eq!(
        collect(&Plan::greater_than_or_equal_to(left(), right())),
        ["fail"]
    );
    assert_eq!(collect(&Plan::less_than(left(), right())), ["pass"]);
    assert_eq!(collect(&Plan::greater_than(left(), right())), ["pass"]);
}

/// YAML integer zero equality reaches every native numeric type. Signed
/// binary zero is ordinary equality, null is absent, and a nonzero value
/// does not compare equal.
#[test]
fn yaml_zero_equality_across_numeric_types() {
    let cases: Vec<(DataType, arrow_array::ArrayRef, Vec<usize>)> = vec![
        (DataType::Int64, int64(&[Some(0), Some(1), None]), vec![0]),
        (
            DataType::Float32,
            float32(&[Some(0.0), Some(-0.0), Some(1.0), None]),
            vec![0, 1],
        ),
        (
            DataType::Float64,
            float64(&[Some(0.0), Some(-0.0), Some(1.0), None]),
            vec![0, 1],
        ),
        (
            DataType::Decimal128(3, 2),
            decimal128(&[Some(0), Some(100), None], 3, 2),
            vec![0],
        ),
    ];
    for (data_type, array, expected) in cases {
        let batches = table(
            schema(&[("X", data_type.clone(), true)]),
            vec![("X", array)],
        );
        let yaml = rule(&format!("  all:\n{}", leaf("X", "equal_to", "0")));
        let report = eval(&yaml, &batches);
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{data_type}: {:?}",
            report.diagnostic()
        );
        assert_eq!(
            report
                .record_findings()
                .iter()
                .map(|finding| finding.origin().global_row)
                .collect::<Vec<_>>(),
            expected,
            "{data_type}"
        );
    }
}

/// Rust standalone zero equality exercises Float32 and Decimal128 without
/// a YAML literal in between; NaN and null remain absent.
#[test]
fn standalone_zero_equality_float32_and_decimal128() {
    assert_eq!(
        collect(&Plan::equal_to(
            Column::Chunks(vec![float32(&[
                Some(0.0),
                Some(-0.0),
                Some(f32::NAN),
                None
            ])]),
            scalar_float32(Some(0.0)),
        )),
        ["fail", "fail", "pass", "pass"]
    );
    assert_eq!(
        collect(&Plan::equal_to(
            Column::Chunks(vec![decimal128(&[Some(0), Some(100), None], 3, 2)]),
            scalar_decimal128(Some(0), 2, 1),
        )),
        ["fail", "pass", "pass"]
    );
}

/// YAML decimal spellings remain legacy Float64 literals beside a
/// Float32 column: `0.1` is not the binary32 value, while exactly
/// representable `0.5` matches.
#[test]
fn yaml_float_literals_compare_against_float32_by_binary_width() {
    let batches = table(
        schema(&[("X", DataType::Float32, true)]),
        vec![("X", float32(&[Some(0.1), Some(0.5)]))],
    );
    for (literal, expected) in [("0.1", Vec::<usize>::new()), ("0.5", vec![1])] {
        let yaml = rule(&format!("  all:\n{}", leaf("X", "equal_to", literal)));
        let report = eval(&yaml, &batches);
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{:?}",
            report.diagnostic()
        );
        assert_eq!(
            report
                .record_findings()
                .iter()
                .map(|finding| finding.origin().global_row)
                .collect::<Vec<_>>(),
            expected,
            "{literal}"
        );
    }
}

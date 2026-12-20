//! Public `evaluate_rule` acceptance tests for presence leaf operators,
//! recursive `all`/`any`/`not` Boolean checks, extended `Classes`/`Domains`
//! scope with `--NAME` expansion, and `Dataset`-sensitivity findings.

use crate::common::*;
use arrow_array::{ArrayRef, BooleanArray, Float32Array, Float64Array, RecordBatch, UInt64Array};
use arrow_schema::DataType;
use core_rs::{Budget, CheckOutcome, ExecutionStatus, RowOrigin};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// YAML builders
// ---------------------------------------------------------------------------

/// A complete rule; `check` and `scope` are raw YAML fragments and
/// `sensitivity`/`outputs` fill the fixed envelope.
fn rule(check: &str, scope: &str, sensitivity: &str, outputs: &[&str]) -> String {
    let outputs_yaml = if outputs.is_empty() {
        String::new()
    } else {
        format!("  Output Variables: [{}]\n", outputs.join(", "))
    };
    format!(
        "Core:\n  Id: TESTRULE02\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: {sensitivity}\n\
         {scope}\
         Outcome:\n  Message: value mismatch\n{outputs_yaml}\
         Check:\n{check}"
    )
}

fn scope_all() -> String {
    "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n".to_string()
}

/// One presence leaf under a root `all` group.
fn presence_check(name: &str, operator: &str) -> String {
    format!("  all:\n    - name: {name}\n      operator: {operator}\n")
}

fn eval(yaml: &str, batches: &[RecordBatch]) -> TestReport {
    evaluate_yaml(yaml, "ds-test", batches, None, None, &Budget::default())
}

fn origins(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row)
        .collect()
}

fn uint64(values: &[Option<u64>]) -> ArrayRef {
    Arc::new(UInt64Array::from(values.to_vec()))
}

fn float64(values: &[Option<f64>]) -> ArrayRef {
    Arc::new(Float64Array::from(values.to_vec()))
}

fn float32(values: &[Option<f32>]) -> ArrayRef {
    Arc::new(Float32Array::from(values.to_vec()))
}

fn boolean(values: &[Option<bool>]) -> ArrayRef {
    Arc::new(BooleanArray::from(values.to_vec()))
}

// ---------------------------------------------------------------------------
// Presence
// ---------------------------------------------------------------------------

/// `exists`/`not_exists` depend only on the declared schema: a
/// present column fails `exists` and passes `not_exists` even when
/// every cell is null; an absent column inverts both — no values are
/// ever scanned.
#[test]
fn exists_operators_read_schema_only() {
    let present = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[None, None]))],
    );
    let absent = table(
        schema(&[("OTHER", DataType::Utf8, true)]),
        vec![("OTHER", utf8(&[Some("X"), Some("Y")]))],
    );

    let report = eval(
        &rule(
            &presence_check("IDVAR", "exists"),
            &scope_all(),
            "Record",
            &[],
        ),
        &present,
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0, 1]);

    let report = eval(
        &rule(
            &presence_check("IDVAR", "not_exists"),
            &scope_all(),
            "Record",
            &[],
        ),
        &present,
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());

    let report = eval(
        &rule(
            &presence_check("IDVAR", "exists"),
            &scope_all(),
            "Record",
            &[],
        ),
        &absent,
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    let report = eval(
        &rule(
            &presence_check("IDVAR", "not_exists"),
            &scope_all(),
            "Record",
            &[],
        ),
        &absent,
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0, 1]);
}

/// `empty`/`non_empty` on an absent column skip every row; present
/// columns classify per cell: null and empty text are empty, while
/// zero and false are populated.
#[test]
fn empty_operators_truth_table() {
    // Absent column: every row is indeterminate, the aggregate skips.
    let absent = table(
        schema(&[("OTHER", DataType::Utf8, true)]),
        vec![("OTHER", utf8(&[Some("X"), Some("Y")]))],
    );
    let report = eval(
        &rule(
            &presence_check("IDVAR", "empty"),
            &scope_all(),
            "Record",
            &[],
        ),
        &absent,
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
    assert!(report.dataset_finding().is_none());
    assert!(report.diagnostic().unwrap().message.contains("skip"));

    // Distinct from "absent": a present all-null column classifies
    // every cell as empty.
    let all_null = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[None, None]))],
    );
    let report = eval(
        &rule(
            &presence_check("IDVAR", "empty"),
            &scope_all(),
            "Record",
            &[],
        ),
        &all_null,
    );
    assert_eq!(origins(&report), [0, 1]);
    let report = eval(
        &rule(
            &presence_check("IDVAR", "non_empty"),
            &scope_all(),
            "Record",
            &[],
        ),
        &all_null,
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // Null and empty text, not falsey values.
    let cases: Vec<(&str, DataType, ArrayRef, Vec<usize>, Vec<usize>)> = vec![
        (
            "utf8",
            DataType::Utf8,
            utf8(&[Some(""), Some("x"), None]),
            vec![0, 2],
            vec![1],
        ),
        (
            "int64",
            DataType::Int64,
            int64(&[Some(0), Some(7), None]),
            vec![2],
            vec![0, 1],
        ),
        (
            "float64",
            DataType::Float64,
            float64(&[Some(0.0), Some(-0.0), Some(1.5), None]),
            vec![3],
            vec![0, 1, 2],
        ),
        (
            "bool",
            DataType::Boolean,
            boolean(&[Some(false), Some(true), None]),
            vec![2],
            vec![0, 1],
        ),
        (
            "uint64",
            DataType::UInt64,
            uint64(&[Some(0), Some(9), None]),
            vec![2],
            vec![0, 1],
        ),
        (
            "large_utf8",
            DataType::LargeUtf8,
            large_utf8(&[Some(""), Some("x"), None]),
            vec![0, 2],
            vec![1],
        ),
        (
            "int32",
            DataType::Int32,
            Arc::new(arrow_array::Int32Array::from(vec![Some(0), Some(-4), None])),
            vec![2],
            vec![0, 1],
        ),
        (
            "float32",
            DataType::Float32,
            Arc::new(arrow_array::Float32Array::from(vec![
                Some(0.0),
                Some(-0.0),
                Some(2.5),
            ])),
            vec![],
            vec![0, 1, 2],
        ),
    ];
    for (label, data_type, array, empty_fails, nonempty_fails) in cases {
        let batches = table(
            schema(&[("IDVAR", data_type, true)]),
            vec![("IDVAR", array)],
        );
        let report = eval(
            &rule(
                &presence_check("IDVAR", "empty"),
                &scope_all(),
                "Record",
                &[],
            ),
            &batches,
        );
        assert_eq!(origins(&report), empty_fails, "empty/{label}");
        let report = eval(
            &rule(
                &presence_check("IDVAR", "non_empty"),
                &scope_all(),
                "Record",
                &[],
            ),
            &batches,
        );
        assert_eq!(origins(&report), nonempty_fails, "non_empty/{label}");
    }
}

/// A populated-value guard keeps zero while excluding a missing dose.
#[test]
fn populated_dose_guard_includes_zero() {
    let batches = table(
        schema(&[("DOSE", DataType::Int64, true)]),
        vec![("DOSE", int64(&[Some(0), None, Some(-1), Some(3)]))],
    );
    let yaml = rule(
        "  all:\n    - name: DOSE\n      operator: less_than_or_equal_to\n      value: 0\n    - name: DOSE\n      operator: non_empty\n",
        &scope_all(),
        "Record",
        &[],
    );
    assert_eq!(origins(&eval(&yaml, &batches)), [0, 2]);
}

/// A `UInt64` value beyond `i64::MAX` is `incomplete` at scan time —
/// even after a clean earlier span and even when a Boolean sibling
/// would have decided the row without it.
#[test]
fn uint64_beyond_i64_max_is_incomplete() {
    let yaml = rule(
        &presence_check("NUM", "non_empty"),
        &scope_all(),
        "Record",
        &[],
    );
    let table_schema = schema(&[("NUM", DataType::UInt64, true)]);
    let batches = vec![
        batch(
            table_schema.clone(),
            vec![("NUM", uint64(&[Some(0), Some(7)]))],
        ),
        batch(table_schema, vec![("NUM", uint64(&[Some(u64::MAX)]))]),
    ];
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.record_findings().is_empty());

    // Inside `any`, where a `not_exists` sibling could pass the row,
    // the scan error is not swallowed.
    let yaml = rule(
        "  any:\n    - name: NUM\n      operator: non_empty\n    - name: GHOST\n      operator: not_exists\n",
        &scope_all(),
        "Record",
        &[],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

/// Declared types the presence operators cannot scan are rejected
/// before any row — zero-row input included.
#[test]
fn unsupported_presence_type_rejected_before_scan() {
    // `exists` never reads the declared type, so the same column is a
    // constant fail there but `incomplete` under `empty`.
    let zero_rows = vec![RecordBatch::new_empty(schema(&[(
        "IDVAR",
        DataType::Date32,
        true,
    )]))];
    let report = eval(
        &rule(
            &presence_check("IDVAR", "empty"),
            &scope_all(),
            "Record",
            &[],
        ),
        &zero_rows,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let report = eval(
        &rule(
            &presence_check("IDVAR", "exists"),
            &scope_all(),
            "Record",
            &[],
        ),
        &zero_rows,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(
        report.record_findings().is_empty(),
        "schema-only zero-row exists has no public row finding"
    );

    // The absent column is vacuously true on the same zero-row input.
    let absent_zero_rows = vec![RecordBatch::new_empty(schema(&[]))];
    let report = eval(
        &rule(
            &presence_check("IDVAR", "exists"),
            &scope_all(),
            "Record",
            &[],
        ),
        &absent_zero_rows,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

// ---------------------------------------------------------------------------
// Boolean checks
// ---------------------------------------------------------------------------

/// The guide example: `all([non_empty(IDVAR), not(empty(RDOMAIN))])`
/// over `IDVAR = [VISIT, VISITNUM, null]` and `RDOMAIN = [null, AE,
/// AE]` produces row outcomes `pass, fail, pass`. Without `RDOMAIN`
/// every row skips.
#[test]
fn guide_boolean_example() {
    let check = "  all:\n    - name: IDVAR\n      operator: non_empty\n    - not:\n        name: RDOMAIN\n        operator: empty\n";
    let yaml = rule(check, &scope_all(), "Record", &[]);
    let batches = table(
        schema(&[
            ("IDVAR", DataType::Utf8, true),
            ("RDOMAIN", DataType::Utf8, true),
        ]),
        vec![
            ("IDVAR", utf8(&[Some("VISIT"), Some("VISITNUM"), None])),
            ("RDOMAIN", utf8(&[None, Some("AE"), Some("AE")])),
        ],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [1]);

    // The missing presence column skips every row; it is not a
    // missing-column error.
    let no_rdomain = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("VISIT"), Some("VISITNUM"), None]))],
    );
    let report = eval(&yaml, &no_rdomain);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
}

/// `all([exists(IDVAR), not_exists(RDOMAIN)])`: `exists` fails where
/// the column is declared and `not_exists` fails where it is not.
#[test]
fn exists_compound_example() {
    let check = "  all:\n    - name: IDVAR\n      operator: exists\n    - name: RDOMAIN\n      operator: not_exists\n";
    let yaml = rule(check, &scope_all(), "Record", &[]);
    // IDVAR present (all null) + RDOMAIN absent: both leaves fail.
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[None, None]))],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(origins(&report), [0, 1]);

    // RDOMAIN present: `not_exists` passes, so `all` passes.
    let batches = table(
        schema(&[
            ("IDVAR", DataType::Utf8, true),
            ("RDOMAIN", DataType::Utf8, true),
        ]),
        vec![
            ("IDVAR", utf8(&[None, None])),
            ("RDOMAIN", utf8(&[Some("AE"), Some("AE")])),
        ],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

/// `any` and `not` are valid root groups; a wide group composes.
#[test]
fn any_and_not_roots() {
    // `any` fires where either leaf fires.
    let yaml = rule(
        "  any:\n    - name: IDVAR\n      operator: equal_to\n      value: X\n      value_is_literal: true\n    - name: IDVAR\n      operator: equal_to\n      value: Y\n      value_is_literal: true\n",
        &scope_all(),
        "Record",
        &[],
    );
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("X"), Some("Y"), Some("Z")]))],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(origins(&report), [0, 1]);

    // `not` inverts one leaf: `equal_to: X` fires only on row 0, so
    // `not` fails rows 1 and 2.
    let yaml = rule(
        "  not:\n    name: IDVAR\n    operator: equal_to\n    value: X\n    value_is_literal: true\n",
        &scope_all(),
        "Record",
        &[],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(origins(&report), [1, 2]);
}

/// Malformed Boolean shapes are definition errors: `not` sequences,
/// multi-key groups, empty lists, and a bare leaf root.
#[test]
fn malformed_boolean_shapes_are_errors() {
    for check in [
        // `not` takes a single mapping, never a sequence.
        "  not:\n    - name: IDVAR\n      operator: exists\n",
        // A group mapping holds exactly one key.
        "  all:\n    - name: IDVAR\n      operator: exists\n  any:\n    - name: IDVAR\n      operator: exists\n",
        // An empty child list.
        "  all:\n    - any: []\n",
        // `not` over an empty mapping has no operator.
        "  not: {}\n",
        // The root must be a group, not a bare leaf.
        "  name: IDVAR\n  operator: exists\n",
    ] {
        let yaml = rule(check, &scope_all(), "Record", &[]);
        let report = eval(&yaml, &[]);
        assert_eq!(report.status(), ExecutionStatus::Error, "check:\n{check}");
    }
}

/// Indents every line of `text`.
fn indent(text: &str, spaces: usize) -> String {
    let pad = " ".repeat(spaces);
    text.lines()
        .map(|line| format!("{pad}{line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A chain of `depth` nested `all` groups around one leaf, as the
/// `Check:` body fragment.
fn nested_check(depth: usize) -> String {
    let mut body =
        "- name: IDVAR\n  operator: equal_to\n  value: X\n  value_is_literal: true".to_string();
    for _ in 1..depth {
        body = format!("- all:\n{}", indent(&body, 4));
    }
    format!("  all:\n{}", indent(&body, 2))
}

/// Boolean depth is the longest group path, root included: 32 is
/// accepted and evaluated; 33 is a definition error raised before
/// scope applicability or any Arrow access.
#[test]
fn boolean_depth_boundary() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("X")]))],
    );
    let report = eval(
        &rule(&nested_check(32), &scope_all(), "Record", &[]),
        &batches,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));

    // Depth 33 errors even when scope could not be decided — the
    // definition is rejected before the missing-attribute question.
    let yaml = rule(
        &nested_check(33),
        "Scope:\n  Classes:\n    Include: [FINDINGS]\n  Domains:\n    Include: [ALL]\n",
        "Record",
        &[],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.diagnostic().unwrap().message.contains("depth"));
}

// ---------------------------------------------------------------------------
// Scope
// ---------------------------------------------------------------------------

const FINDINGS_SCOPE: &str = "Scope:\n  Classes:\n    Include: [FINDINGS]\n  Domains:\n    Include: [ALL]\n    Exclude: [QS]\n";

fn lit_x_check() -> &'static str {
    "  all:\n    - name: IDVAR\n      operator: equal_to\n      value: Z\n      value_is_literal: true\n"
}

/// The spec's selector example: `Classes.Include: [FINDINGS]` with
/// `Domains.Include: [ALL], Exclude: [QS]` — membership is total, so
/// a missing attribute is a definite non-match, never an error.
#[test]
fn scope_class_and_domain_verdicts() {
    let yaml = rule(lit_x_check(), FINDINGS_SCOPE, "Record", &[]);
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("Z")]))],
    );

    // In scope: FINDINGS class and a non-excluded domain evaluate.
    let report = evaluate_yaml(
        &yaml,
        "ds-test",
        &batches,
        "LB",
        "FINDINGS",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0]);

    // A missing class is a definite non-match: the class selector
    // excludes the dataset, diagnosed like a class mismatch.
    let report = evaluate_yaml(&yaml, "ds-test", &batches, "LB", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    let diagnostic = report.diagnostic().expect("out-of-scope diagnostic");
    assert_eq!(diagnostic.code, "out_of_scope");
    assert_eq!(diagnostic.path.as_deref(), Some("Scope.Classes"));

    // The excluded domain is a definite false too — and the domain
    // diagnostic is the one the double exclusion reports.
    let report = evaluate_yaml(&yaml, "ds-test", &batches, "QS", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Scope.Domains")
    );

    // A definite class mismatch skips too.
    let report = evaluate_yaml(
        &yaml,
        "ds-test",
        &batches,
        "LB",
        "EVENTS",
        &Budget::default(),
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

#[test]
fn findings_scope_includes_its_findings_about_subtype() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("Z")]))],
    );
    for (direction, scope_class, dataset_class, expected) in [
        ("Include", "FINDINGS", "FINDINGS ABOUT", CheckOutcome::Fail),
        ("Exclude", "FINDINGS", "FINDINGS ABOUT", CheckOutcome::Skip),
        ("Include", "FINDINGS ABOUT", "FINDINGS", CheckOutcome::Skip),
        ("Exclude", "FINDINGS ABOUT", "FINDINGS", CheckOutcome::Fail),
        (
            "Include",
            "FINDINGS ABOUT",
            "FINDINGS ABOUT",
            CheckOutcome::Fail,
        ),
    ] {
        let scope = format!(
            "Scope:\n  Classes:\n    {direction}: [{scope_class}]\n  Domains:\n    Include: [ALL]\n"
        );
        let yaml = rule(lit_x_check(), &scope, "Record", &[]);
        let report = evaluate_yaml(
            &yaml,
            "ds-test",
            &batches,
            "FA",
            dataset_class,
            &Budget::default(),
        );
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(
            report.outcome(),
            Some(expected),
            "{direction} {scope_class}: {dataset_class}"
        );
    }
}

/// `Domains: {}` filters nothing; `ALL` is valid only as a sole
/// entry; explicit empty lists are malformed.
#[test]
fn scope_empty_and_all_forms() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("Z")]))],
    );

    // `Domains: {}` is unrestricted — no domain attribute needed.
    let yaml = rule(
        lit_x_check(),
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains: {}\n",
        "Record",
        &[],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));

    // `Classes.Exclude: [ALL]` excludes every dataset without
    // needing the attribute.
    let yaml = rule(
        lit_x_check(),
        "Scope:\n  Classes:\n    Exclude: [ALL]\n  Domains:\n    Include: [ALL]\n",
        "Record",
        &[],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    // `ALL` inside a longer list is malformed, in either selector.
    for scope in [
        "Scope:\n  Classes:\n    Include: [ALL, FINDINGS]\n  Domains:\n    Include: [ALL]\n",
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL, AE]\n",
        "Scope:\n  Classes:\n    Include: []\n  Domains:\n    Include: [ALL]\n",
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Exclude: []\n",
        // Classes admits Include XOR Exclude — both is malformed.
        "Scope:\n  Classes:\n    Include: [ALL]\n    Exclude: [EVENTS]\n  Domains:\n    Include: [ALL]\n",
        // `ALL` mixed with a derived selector is a shape error, not
        // merely an unsupported selection.
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL, AP--]\n",
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Exclude: [ALL, SUPP--]\n",
    ] {
        let yaml = rule(lit_x_check(), scope, "Record", &[]);
        assert_eq!(
            eval(&yaml, &batches).status(),
            ExecutionStatus::Error,
            "scope:\n{scope}"
        );
    }
}

/// Adopted derived selectors read the declared dataset kind — an
/// entry without one simply never matches, so the kindless target
/// is out of scope; SQ-- is the supplemental alias and excludes the
/// same way.
#[test]
fn scope_derived_selectors_never_match_kindless() {
    for scope in [
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [AP--]\n",
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [SQ--]\n",
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [SPLIT DATASETS]\n",
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [AP SPLIT DATASETS]\n",
    ] {
        let yaml = rule(lit_x_check(), scope, "Record", &[]);
        let batches = table(
            schema(&[("IDVAR", DataType::Utf8, true)]),
            vec![("IDVAR", utf8(&[Some("Z")]))],
        );
        let report = eval(&yaml, &batches);
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "scope:\n{scope}"
        );
        assert_eq!(
            report.outcome(),
            Some(CheckOutcome::Skip),
            "scope:\n{scope}"
        );
        let diagnostic = report.diagnostic().expect("out-of-scope diagnostic");
        assert_eq!(diagnostic.code, "out_of_scope", "scope:\n{scope}");
        assert_eq!(
            diagnostic.path.as_deref(),
            Some("Scope.Domains"),
            "scope:\n{scope}"
        );
    }
}

// ---------------------------------------------------------------------------
// `--NAME` expansion
// ---------------------------------------------------------------------------

/// `--NAME` expands to `domain + NAME` on comparison `name`, column
/// `value`, and `Output Variables` — never on text literals, and only
/// when an explicit domain is supplied.
#[test]
fn domain_prefix_expansion() {
    let yaml = rule(
        "  all:\n    - name: --TERM\n      operator: equal_to\n      value: --REF\n",
        &scope_all(),
        "Record",
        &["--TERM"],
    );
    let batches = table(
        schema(&[
            ("AETERM", DataType::Utf8, true),
            ("AEREF", DataType::Utf8, true),
        ]),
        vec![
            ("AETERM", utf8(&[Some("X"), Some("Y")])),
            ("AEREF", utf8(&[Some("X"), Some("Z")])),
        ],
    );
    let report = evaluate_yaml(&yaml, "ds-test", &batches, "AE", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
    let finding = &report.record_findings()[0];
    assert_eq!(finding.values()[0].name(), "AETERM");

    // Without the domain attribute the prefixed operand cannot
    // resolve: incomplete.
    let report = evaluate_yaml(&yaml, "ds-test", &batches, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(
        report
            .diagnostic()
            .unwrap()
            .message
            .contains("domain prefix")
    );

    // A literal keeps `--` verbatim — never expanded.
    let yaml = rule(
        "  all:\n    - name: IDVAR\n      operator: equal_to\n      value: --FOO\n      value_is_literal: true\n",
        &scope_all(),
        "Record",
        &[],
    );
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("--FOO"), Some("AEFOO")]))],
    );
    let report = evaluate_yaml(&yaml, "ds-test", &batches, "AE", None, &Budget::default());
    assert_eq!(origins(&report), [0]);

    // Plain names need no domain: no attribute required at all.
    let report = evaluate_yaml(
        &rule(lit_x_check(), &scope_all(), "Record", &[]),
        "ds-test",
        &batches,
        None,
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);

    // Type diagnostics name the resolved physical columns, not the
    // `--` spellings in the definition.
    let yaml = rule(
        "  all:\n    - name: --TERM\n      operator: equal_to\n      value: --REF\n",
        &scope_all(),
        "Record",
        &[],
    );
    let batches = table(
        schema(&[
            ("AETERM", DataType::Int64, true),
            ("AEREF", DataType::Utf8, true),
        ]),
        vec![("AETERM", int64(&[Some(1)])), ("AEREF", utf8(&[Some("1")]))],
    );
    let report = evaluate_yaml(&yaml, "ds-test", &batches, "AE", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let message = &report.diagnostic().unwrap().message;
    assert!(message.contains("AETERM"), "{message}");
    assert!(message.contains("AEREF"), "{message}");
    assert!(!message.contains("--TERM"), "{message}");
}

// ---------------------------------------------------------------------------
// Dataset sensitivity
// ---------------------------------------------------------------------------

const DATASET: &str = "Dataset";

/// The spec example: `FLAG = [0, 1, 0, 1, 0]` under `equal_to: 1`
/// fails at global rows 1 and 3; `TEXT` projected across a batch
/// boundary joins distinct values in first-occurrence order with
/// `\` and `,` escaped, and contributors keep their origins.
#[test]
fn dataset_finding_projects_and_groups() {
    let table_schema = schema(&[
        ("FLAG", DataType::Int64, true),
        ("TEXT", DataType::Utf8, true),
    ]);
    let batches = vec![
        batch(
            table_schema.clone(),
            vec![
                ("FLAG", int64(&[Some(0), Some(1)])),
                ("TEXT", utf8(&[Some("A,B"), Some("C\\D")])),
            ],
        ),
        batch(
            table_schema,
            vec![
                ("FLAG", int64(&[Some(0), Some(1), Some(0)])),
                ("TEXT", utf8(&[Some("A,B"), Some("Z"), Some("Z")])),
            ],
        ),
    ];
    let yaml = rule(
        "  all:\n    - name: FLAG\n      operator: equal_to\n      value: 1\n",
        &scope_all(),
        DATASET,
        &["TEXT"],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(report.record_findings().is_empty());
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.dataset_id(), "ds-test");
    assert_eq!(finding.message(), "value mismatch");
    assert_eq!(
        finding.failing_rows(),
        [
            RowOrigin {
                batch_ordinal: 0,
                row_in_batch: 1,
                global_row: 1
            },
            RowOrigin {
                batch_ordinal: 1,
                row_in_batch: 1,
                global_row: 3
            },
        ]
    );
    let values = finding.values();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].name(), "TEXT");
    assert_eq!(values[0].value(), "A\\,B, C\\\\D, Z");
    let contributions = values[0].contributions();
    assert_eq!(contributions.len(), 3);
    assert_eq!(contributions[0].value(), "A,B");
    assert_eq!(
        contributions[0]
            .rows()
            .iter()
            .map(|r| r.global_row)
            .collect::<Vec<_>>(),
        [0, 2]
    );
    assert_eq!(contributions[1].value(), "C\\D");
    assert_eq!(contributions[1].rows()[0].global_row, 1);
    assert_eq!(contributions[2].value(), "Z");
    assert_eq!(
        contributions[2]
            .rows()
            .iter()
            .map(|r| (r.batch_ordinal, r.row_in_batch))
            .collect::<Vec<_>>(),
        [(1, 1), (1, 2)]
    );
}

/// Dataset row outputs accept the numeric Arrow family by formatting
/// each finite cell as decimal text before the shared distinct-value
/// folding. Integers stay lossless, nulls do not contribute, and the
/// first-occurrence contributor order is unchanged.
#[test]
fn dataset_finding_projects_numeric_cells_as_decimal_text() {
    let batches = table(
        schema(&[
            ("FLAG", DataType::Int64, true),
            ("NUM", DataType::Int64, true),
        ]),
        vec![
            ("FLAG", int64(&[Some(0), Some(1), Some(0), Some(0)])),
            ("NUM", int64(&[Some(2), Some(1), Some(2), None])),
        ],
    );
    let yaml = rule(
        "  all:\n    - name: FLAG\n      operator: equal_to\n      value: 1\n",
        &scope_all(),
        DATASET,
        &["NUM"],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    let finding = report.dataset_finding().expect("a dataset finding");
    let [value] = finding.values() else {
        panic!("expected one output column")
    };
    assert_eq!(value.name(), "NUM");
    assert_eq!(value.value(), "2, 1");
    assert_eq!(value.contributions().len(), 2);
    assert_eq!(value.contributions()[0].value(), "2");
    assert_eq!(
        value.contributions()[0]
            .rows()
            .iter()
            .map(|row| row.global_row)
            .collect::<Vec<_>>(),
        [0, 2]
    );
    assert_eq!(value.contributions()[1].value(), "1");
    assert_eq!(
        value.contributions()[1]
            .rows()
            .iter()
            .map(|row| row.global_row)
            .collect::<Vec<_>>(),
        [1]
    );
}

/// Finite floats use the same positional shortest decimal display as
/// the engine's text conversion: integral floats do not gain `.0`,
/// signed zero collapses, small and large magnitudes stay positional,
/// and null/NaN cells have no contribution. `Float32` formats as the
/// input type rather than exposing a widened binary64 rendering.
#[test]
fn dataset_finding_formats_finite_floats_positionally() {
    for (label, data_type, values, expected) in [
        (
            "float64",
            DataType::Float64,
            float64(&[
                Some(1.0),
                Some(0.5),
                Some(-0.0),
                Some(1e-7),
                Some(1e20),
                Some(f64::NAN),
                None,
            ]),
            "1, 0.5, 0, 0.0000001, 100000000000000000000",
        ),
        (
            "float32",
            DataType::Float32,
            float32(&[
                Some(0.1),
                Some(-0.0),
                Some(f32::NAN),
                None,
                None,
                None,
                None,
            ]),
            "0.1, 0",
        ),
    ] {
        let batches = table(
            schema(&[("FLAG", DataType::Int64, true), ("NUM", data_type, true)]),
            vec![("FLAG", int64(&[Some(1); 7])), ("NUM", values)],
        );
        let yaml = rule(
            "  all:\n    - name: FLAG\n      operator: equal_to\n      value: 1\n",
            &scope_all(),
            DATASET,
            &["NUM"],
        );
        let report = eval(&yaml, &batches);
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{label}: {:?}",
            report.diagnostic()
        );
        let finding = report.dataset_finding().expect("a dataset finding");
        assert_eq!(finding.values()[0].value(), expected, "{label}");
        assert!(
            finding.values()[0]
                .contributions()
                .iter()
                .all(|contribution| contribution.value() != "NaN"),
            "{label}"
        );
    }
}

/// An infinite numeric output cell is not a displayable finite value:
/// the finding projection is `incomplete` with the shared output
/// diagnostic instead of silently dropping the cell.
#[test]
fn dataset_finding_rejects_infinite_output_cells() {
    for value in [f64::INFINITY, f64::NEG_INFINITY] {
        let batches = table(
            schema(&[
                ("FLAG", DataType::Int64, true),
                ("NUM", DataType::Float64, true),
            ]),
            vec![
                ("FLAG", int64(&[Some(1)])),
                ("NUM", float64(&[Some(value)])),
            ],
        );
        let yaml = rule(
            "  all:\n    - name: FLAG\n      operator: equal_to\n      value: 1\n",
            &scope_all(),
            DATASET,
            &["NUM"],
        );
        let report = eval(&yaml, &batches);
        assert_eq!(report.status(), ExecutionStatus::Incomplete, "{value}");
        let diagnostic = report.diagnostic().expect("a diagnostic");
        assert_eq!(diagnostic.code, "invalid_output");
        assert!(
            diagnostic.message.contains("non-finite numeric cell"),
            "{}",
            diagnostic.message
        );
    }
}

/// `record_findings` and `dataset_finding` are mutually exclusive:
/// each getter answers only for its own sensitivity, and failure
/// statuses publish nothing.
#[test]
fn finding_getters_are_exclusive() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("X")]))],
    );
    let check = lit_x_check().replace("value: Z", "value: X");

    // Record report: findings through `record_findings`, none through
    // `dataset_finding`.
    let yaml = rule(&check, &scope_all(), "Record", &[]);
    let report = eval(&yaml, &batches);
    assert_eq!(report.record_findings().len(), 1);
    assert!(report.dataset_finding().is_none());

    // Dataset report: the finding through `dataset_finding`, and
    // `record_findings` stays empty.
    let yaml = rule(&check, &scope_all(), DATASET, &[]);
    let report = eval(&yaml, &batches);
    assert!(report.dataset_finding().is_some());
    assert!(report.record_findings().is_empty());

    // A non-failure report publishes neither.
    let yaml = rule(lit_x_check(), &scope_all(), DATASET, &[]);
    let report = eval(&yaml, &batches);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());
    assert!(report.record_findings().is_empty());

    // Failure statuses publish nothing either.
    let report = eval("Core: [unclosed", &batches);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.record_findings().is_empty());
    assert!(report.dataset_finding().is_none());
}

/// Dataset output columns are inspected only when a failure exists:
/// missing or unsupported-type candidates are ignored on a passing
/// scan and `incomplete` on failure, while null or empty cells are
/// skipped as non-display texts.
#[test]
fn dataset_projection_deferred_until_failure() {
    let yaml = |check: &str| rule(check, &scope_all(), DATASET, &["TEXT", "MISSING"]);
    let passing = "  all:\n    - name: FLAG\n      operator: equal_to\n      value: 9\n";
    let failing = "  all:\n    - name: FLAG\n      operator: equal_to\n      value: 1\n";

    // A missing output column is never resolved without a failure.
    let batches = table(
        schema(&[("FLAG", DataType::Int64, true)]),
        vec![("FLAG", int64(&[Some(1)]))],
    );
    let report = eval(&yaml(passing), &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    let report = eval(&yaml(failing), &batches);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.dataset_finding().is_none());

    // Null and empty cells are omitted as non-display texts — they
    // never contribute a value or an origin — while the rows still
    // report the violation.
    for (label, text_values, expected_value, expected_origin) in [
        ("null", vec![None, Some("OK")], "OK", Some(1)),
        ("empty", vec![Some("OK"), Some("")], "OK", Some(0)),
        ("all blank", vec![None, Some("")], "", None),
    ] {
        let schema = schema(&[
            ("FLAG", DataType::Int64, true),
            ("TEXT", DataType::Utf8, true),
        ]);
        let batches = table(
            schema,
            vec![
                ("FLAG", int64(&[Some(0), Some(1)])),
                ("TEXT", utf8(&text_values)),
            ],
        );
        let yaml = |check: &str| rule(check, &scope_all(), DATASET, &["TEXT"]);
        let report = eval(&yaml(passing), &batches);
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{label}");
        let report = eval(&yaml(failing), &batches);
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail), "{label}");
        let finding = report.dataset_finding().unwrap();
        assert_eq!(finding.failing_rows()[0].global_row, 1);
        let [value] = finding.values() else {
            panic!("expected one output column")
        };
        assert_eq!(value.value(), expected_value);
        assert_eq!(
            value
                .contributions()
                .iter()
                .flat_map(|c| c.rows())
                .map(|row| row.global_row)
                .collect::<Vec<_>>(),
            expected_origin.into_iter().collect::<Vec<_>>()
        );
    }

    // Unsupported output types are rejected on failure too.
    let batches = table(
        schema(&[
            ("FLAG", DataType::Int64, true),
            ("TEXT", DataType::Boolean, true),
        ]),
        vec![
            ("FLAG", int64(&[Some(0), Some(1)])),
            ("TEXT", boolean(&[Some(true), Some(false)])),
        ],
    );
    let yaml = |check: &str| rule(check, &scope_all(), DATASET, &["TEXT"]);
    assert_eq!(
        eval(&yaml(passing), &batches).status(),
        ExecutionStatus::Succeeded
    );
    assert_eq!(
        eval(&yaml(failing), &batches).status(),
        ExecutionStatus::Incomplete
    );
}

/// Result capacity is reserved while the dataset finding lives and
/// released on drop; a late projection failure restores the prior
/// live baseline and releases working reservations.
#[test]
fn dataset_result_lifecycle_and_rollback() {
    let table_schema = schema(&[
        ("FLAG", DataType::Int64, true),
        ("TEXT", DataType::Utf8, true),
    ]);
    let batches = vec![
        batch(
            table_schema.clone(),
            vec![
                ("FLAG", int64(&[Some(0), Some(1)])),
                ("TEXT", utf8(&[Some("A,B"), Some("C")])),
            ],
        ),
        batch(
            table_schema,
            vec![
                ("FLAG", int64(&[Some(0), Some(1)])),
                ("TEXT", utf8(&[Some("A,B"), Some("Z")])),
            ],
        ),
    ];
    let yaml = rule(
        "  all:\n    - name: FLAG\n      operator: equal_to\n      value: 1\n",
        &scope_all(),
        DATASET,
        &["TEXT"],
    );

    // Derive the result requirement from observed usage; the working
    // pool returns to zero as soon as evaluation finishes.
    let probe = Budget::default();
    let report = evaluate_yaml(&yaml, "ds-test", &batches, None, None, &probe);
    assert!(report.dataset_finding().is_some());
    let full = probe.usage().1;
    assert!(full > 0);
    assert_eq!(probe.usage().0, 0, "working released after evaluation");
    drop(report);
    assert_eq!(probe.usage(), (0, 0));

    // Below the requirement the finding cannot be retained: Error
    // publishes nothing and the budget returns to the baseline.
    let tight = Budget::new(None, Some(full - 1));
    let report = evaluate_yaml(&yaml, "ds-test", &batches, None, None, &tight);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.dataset_finding().is_none());
    drop(report);
    assert_eq!(tight.usage(), (0, 0));

    // A failed projection — here the missing output column —
    // publishes no finding. A live finding from an earlier run on the
    // same budget keeps its reservation: the failed run returns to
    // that baseline, not zero.
    let shared = Budget::default();
    let live = evaluate_yaml(&yaml, "ds-test", &batches, None, None, &shared);
    assert!(live.dataset_finding().is_some());
    let baseline = shared.usage().1;
    assert!(baseline > 0);
    let missing_column = vec![batch(
        schema(&[("FLAG", DataType::Int64, true)]),
        vec![("FLAG", int64(&[Some(0), Some(1)]))],
    )];
    let report = evaluate_yaml(&yaml, "ds-test", &missing_column, None, None, &shared);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.dataset_finding().is_none());
    drop(report);
    assert_eq!(
        shared.usage(),
        (0, baseline),
        "live baseline restored after the failed projection"
    );
    drop(live);
    assert_eq!(shared.usage(), (0, 0));
}

/// The joined reservation scales with real UTF-8 bytes: a multi-byte
/// output value charges its byte length for both the contributor copy
/// and the escaped join, and non-ASCII text escapes exactly like
/// ASCII.
#[test]
fn dataset_joined_reservation_scales_with_utf8_bytes() {
    let table_schema = schema(&[
        ("FLAG", DataType::Int64, true),
        ("TEXT", DataType::Utf8, true),
    ]);
    let yaml = rule(
        "  all:\n    - name: FLAG\n      operator: equal_to\n      value: 1\n",
        &scope_all(),
        DATASET,
        &["TEXT"],
    );
    let run = |text: &str| {
        let batches = vec![batch(
            table_schema.clone(),
            vec![("FLAG", int64(&[Some(1)])), ("TEXT", utf8(&[Some(text)]))],
        )];
        let budget = Budget::default();
        let report = evaluate_yaml(&yaml, "ds-test", &batches, None, None, &budget);
        (report, budget.usage().1)
    };

    // Same character count, different UTF-8 byte lengths.
    let ascii = "aa,bbb";
    let unicode = "ééé,üü"; // 6 chars like `ascii`, 11 bytes
    assert_eq!(ascii.chars().count(), unicode.chars().count());

    let (_ascii_report, ascii_bytes) = run(ascii);
    let (unicode_report, unicode_bytes) = run(unicode);
    let byte_diff = unicode.len() - ascii.len();
    assert_eq!(byte_diff, 5);
    // The raw contributor copy and the escaped join each carry the
    // difference.
    assert!(
        unicode_bytes - ascii_bytes >= 2 * byte_diff,
        "result usage {unicode_bytes} vs {ascii_bytes}"
    );

    let finding = unicode_report.dataset_finding().unwrap();
    assert_eq!(finding.values()[0].value(), "ééé\\,üü");
    assert_eq!(finding.values()[0].contributions()[0].value(), "ééé,üü");
}

/// `exists`/`not_exists` stage a broadcast scalar, so their working
/// charge is fixed bookkeeping and does not grow with row count.
#[test]
fn constant_presence_working_charge_is_fixed() {
    let yaml = rule(
        &presence_check("IDVAR", "not_exists"),
        &scope_all(),
        "Record",
        &[],
    );
    let make = |rows: usize| {
        table(
            schema(&[("IDVAR", DataType::Int64, true)]),
            vec![("IDVAR", int64(&vec![Some(1); rows]))],
        )
    };
    // Derive a fixed working limit that admits one row — a present
    // column under `not_exists` passes every row, so no result
    // reservation is needed either.
    let mut limit = 64usize;
    let fits = |rows: usize, working: usize| {
        let batches = make(rows);
        evaluate_yaml(
            &yaml,
            "ds-test",
            &batches,
            None,
            None,
            &Budget::new(Some(working), None),
        )
        .status()
    };
    while fits(1, limit) != ExecutionStatus::Succeeded {
        limit *= 2;
        assert!(limit <= 1 << 24, "working requirement did not settle");
    }
    assert_eq!(fits(1, limit), ExecutionStatus::Succeeded);
    // A per-row staged charge would blow the same fixed limit.
    assert_eq!(fits(1 << 16, limit), ExecutionStatus::Succeeded);
}

/// Type diagnostics name the resolved operands of the one condition
/// that failed; other conditions in the same check do not leak in.
/// Zero-row inputs hit the same preflight failure.
#[test]
fn type_diagnostic_names_only_failing_operands() {
    let table_schema = schema(&[
        ("GOOD", DataType::Int64, true),
        ("LBGOOD", DataType::Int64, true),
        ("LBBAD", DataType::Boolean, true),
    ]);
    let check = |name: &str| {
        format!(
            "  all:\n    - name: {name}\n      operator: equal_to\n      value: 1\n    - name: --BAD\n      operator: equal_to\n      value: 2\n"
        )
    };
    for sensitivity in ["Record", DATASET] {
        for good in ["GOOD", "--GOOD"] {
            let yaml = rule(&check(good), &scope_all(), sensitivity, &[]);
            for batches in [
                table(
                    table_schema.clone(),
                    vec![
                        ("GOOD", int64(&[Some(0)])),
                        ("LBGOOD", int64(&[Some(0)])),
                        (
                            "LBBAD",
                            Arc::new(BooleanArray::from(vec![Some(false)])) as ArrayRef,
                        ),
                    ],
                ),
                vec![RecordBatch::new_empty(table_schema.clone())],
            ] {
                let report =
                    evaluate_yaml(&yaml, "ds-test", &batches, "LB", None, &Budget::default());
                assert_eq!(
                    report.status(),
                    ExecutionStatus::Incomplete,
                    "{sensitivity}/{good}/{} rows",
                    batches.iter().map(RecordBatch::num_rows).sum::<usize>()
                );
                let message = &report.diagnostic().unwrap().message;
                assert!(message.contains("LBBAD"), "{message}");
                assert!(!message.contains("GOOD"), "{message}");
                assert!(!message.contains("--"), "{message}");
            }
        }
    }
}

/// The first failing output entry sets the diagnostic, including a
/// duplicate that emerges only after binding the domain.
#[test]
fn output_variables_resolve_in_declared_order() {
    let failing = "  all:\n    - name: IDVAR\n      operator: equal_to\n      value: X\n      value_is_literal: true\n";
    let batches = table(
        schema(&[
            ("IDVAR", DataType::Utf8, true),
            ("LBTEST", DataType::Utf8, true),
        ]),
        vec![
            ("IDVAR", utf8(&[Some("X")])),
            ("LBTEST", utf8(&[Some("Test")])),
        ],
    );
    for sensitivity in ["Record", DATASET] {
        for (outputs, domain, expected) in [
            (["MISSING", "--TEST"], None, "\"MISSING\" is not present"),
            (
                ["--TEST", "MISSING"],
                None,
                "\"--TEST\" uses the `--` domain prefix",
            ),
            (
                ["--TEST", "MISSING"],
                Some("AE"),
                "\"AETEST\" is not present",
            ),
            (
                ["LBTEST", "--TEST"],
                Some("LB"),
                "duplicate column \"LBTEST\"",
            ),
        ] {
            let yaml = rule(failing, &scope_all(), sensitivity, &outputs);
            let report =
                evaluate_yaml(&yaml, "ds-test", &batches, domain, None, &Budget::default());
            if sensitivity == "Record" && outputs == ["--TEST", "MISSING"] && domain == Some("AE") {
                assert_eq!(report.status(), ExecutionStatus::Succeeded);
                assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
                let findings = report.record_findings();
                assert_eq!(findings.len(), 1);
                assert_eq!(
                    findings[0]
                        .values()
                        .iter()
                        .map(|value| value.name())
                        .collect::<Vec<_>>(),
                    ["AETEST", "MISSING"]
                );
                assert!(findings[0].values().iter().all(|value| {
                    value.value() == &core_rs::OutputValue::Text("Not in dataset".to_string())
                }));
                continue;
            }
            let expected = if sensitivity == "Record"
                && outputs == ["MISSING", "--TEST"]
                && domain.is_none()
            {
                "\"--TEST\" uses the `--` domain prefix"
            } else {
                expected
            };
            assert_eq!(
                report.status(),
                ExecutionStatus::Incomplete,
                "{sensitivity}: {outputs:?}"
            );
            let diagnostic = report.diagnostic().unwrap();
            assert_eq!(diagnostic.path.as_deref(), Some("Outcome.Output Variables"));
            assert!(
                diagnostic.message.contains(expected),
                "{}",
                diagnostic.message
            );
            assert_eq!(report.outcome(), None);
            assert!(report.record_findings().is_empty());
            assert!(report.dataset_finding().is_none());
        }
    }
}

/// The extended scope selectors gate Boolean record checks: a
/// universal `Data Structures` admission evaluates the `all`/`any`
/// composition, while a named data structure the single-dataset
/// path never declares skips before any column is read.
#[test]
fn extended_scope_selectors_gate_boolean_checks() {
    let batches = table(
        schema(&[("FLAG", DataType::Int64, true)]),
        vec![("FLAG", int64(&[Some(0), Some(1)]))],
    );
    let check = "  all:\n    - any:\n        - name: FLAG\n          operator: equal_to\n          value: 1\n        - name: FLAG\n          operator: equal_to\n          value: 2\n";

    let scope = "Scope:\n  Data Structures:\n    Include:\n      - ALL\n";
    let yaml = rule(check, scope, "Record", &[]);
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 1);

    let scope =
        "Scope:\n  Data Structures:\n    Include:\n      - SUBJECT LEVEL ANALYSIS DATASET\n";
    let yaml = rule(check, scope, "Record", &[]);
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "out_of_scope");
    assert_eq!(diagnostic.path.as_deref(), Some("Scope.Data Structures"));

    // `Subclasses` Exclude passes missing metadata, so the check
    // evaluates; `Datasets` Include naming another dataset skips.
    let scope = "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Subclasses:\n    Exclude:\n      - ADVERSE EVENT\n";
    let yaml = rule(check, scope, "Record", &[]);
    let report = eval(&yaml, &batches);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));

    let scope = "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Datasets:\n    Include:\n      - LB\n";
    let yaml = rule(check, scope, "Record", &[]);
    let report = eval(&yaml, &batches);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.path.as_deref(), Some("Scope.Datasets"));

    let scope = "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Dataset or Domain or Item Group:\n    Include:\n      - LB\n";
    let yaml = rule(check, scope, "Record", &[]);
    let report = eval(&yaml, &batches);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(
        diagnostic.path.as_deref(),
        Some("Scope.Dataset or Domain or Item Group")
    );
}

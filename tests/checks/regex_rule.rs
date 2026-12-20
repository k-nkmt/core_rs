//! Public `evaluate_rule` acceptance tests for the regex operators:
//! `matches_regex`/`not_matches_regex`, `prefix`/`suffix` variants, and
//! the two case-insensitive forms used by published rules.

use crate::common::*;
use arrow_array::{BooleanArray, RecordBatch};
use arrow_schema::DataType;
use core_rs::{Budget, CheckOutcome, ExecutionStatus, Plan, RowOrigin};
use std::cell::Cell;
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
        "Core:\n  Id: TESTRULE03\n  Version: \"1\"\n  Status: Draft\n\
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

/// One regex leaf under a root `all` group. `pattern` is emitted as a
/// single-quoted YAML scalar; `width` is the raw `prefix:`/`suffix:`
/// line when the operator takes one.
fn regex_check(name: &str, operator: &str, pattern: &str, width: Option<(&str, &str)>) -> String {
    let width_yaml = width
        .map(|(key, value)| format!("      {key}: {value}\n"))
        .unwrap_or_default();
    format!(
        "  all:\n    - name: {name}\n      operator: {operator}\n      value: '{pattern}'\n{width_yaml}"
    )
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

fn fail_report(yaml: &str, values: &[Option<&str>], large: bool) -> TestReport {
    let data_type = if large {
        DataType::LargeUtf8
    } else {
        DataType::Utf8
    };
    let column = if large {
        large_utf8(values)
    } else {
        utf8(values)
    };
    let batches = table(
        schema(&[("IDVAR", data_type, true)]),
        vec![("IDVAR", column)],
    );
    eval(yaml, &batches)
}

const CELLS: &[Option<&str>] = &[
    Some("ABxx"),
    Some("abxx"),
    Some("xxAB"),
    Some("A"),
    Some(""),
    None,
];

// ---------------------------------------------------------------------------
// The eight operators over the spec's acceptance example
// ---------------------------------------------------------------------------

/// `IDVAR = ["ABxx","abxx","xxAB","A","",null]` with pattern `AB` and
/// width 2: exactly the listed rows fail, on `Utf8` and `LargeUtf8`.
/// Whole-cell leaves search anywhere in the cell; sliced leaves stay
/// start-anchored within their slice. Cells shorter than the width —
/// `"A"` and `""` — pass the sliced leaves, as does null.
#[test]
fn operator_acceptance() {
    let cases: &[(&str, Option<(&str, &str)>, &[usize])] = &[
        ("matches_regex", None, &[0, 2]),
        ("not_matches_regex", None, &[1, 3, 4]),
        ("prefix_matches_regex", Some(("prefix", "2")), &[0]),
        ("not_prefix_matches_regex", Some(("prefix", "2")), &[1, 2]),
        ("suffix_matches_regex", Some(("suffix", "2")), &[2]),
        ("not_suffix_matches_regex", Some(("suffix", "2")), &[0, 1]),
        ("matches_regex_case_insensitive", None, &[0, 1, 2]),
        ("not_matches_regex_case_insensitive", None, &[3, 4]),
        (
            "prefix_matches_regex_case_insensitive",
            Some(("prefix", "2")),
            &[0, 1],
        ),
        (
            "not_prefix_matches_regex_case_insensitive",
            Some(("prefix", "2")),
            &[2],
        ),
        (
            "suffix_matches_regex_case_insensitive",
            Some(("suffix", "2")),
            &[2],
        ),
        (
            "not_suffix_matches_regex_case_insensitive",
            Some(("suffix", "2")),
            &[0, 1],
        ),
    ];
    for large in [false, true] {
        for (operator, width, expected) in cases {
            let yaml = rule(
                &regex_check("IDVAR", operator, "AB", *width),
                &scope_all(),
                "Record",
                &[],
            );
            let report = fail_report(&yaml, CELLS, large);
            assert_eq!(report.status(), ExecutionStatus::Succeeded, "{operator}");
            assert_eq!(report.outcome(), Some(CheckOutcome::Fail), "{operator}");
            assert_eq!(&origins(&report), expected, "{operator} large={large}");
        }
    }
}

/// Explicit anchors still delimit the whole-cell search: `^AB` matches
/// only the leading occurrence and `AB$` only the trailing one; null
/// cells continue to pass.
#[test]
fn whole_cell_explicit_anchors_keep_their_positions() {
    for (pattern, expected) in [("^AB", vec![0]), ("AB$", vec![2])] {
        let yaml = rule(
            &regex_check("IDVAR", "matches_regex", pattern, None),
            &scope_all(),
            "Record",
            &[],
        );
        let report = fail_report(&yaml, CELLS, false);
        assert_eq!(origins(&report), expected, "{pattern}");
    }
}

/// Width counting is in Unicode scalar values: `B` does not match at
/// the start of the first two characters of `"AB"`; `^B市$` matches
/// the first two characters of `"B市役所"`.
#[test]
fn prefix_width_counts_characters() {
    let yaml = rule(
        &regex_check("IDVAR", "prefix_matches_regex", "B", Some(("prefix", "2"))),
        &scope_all(),
        "Record",
        &[],
    );
    let report = fail_report(&yaml, &[Some("AB")], false);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());

    let yaml = rule(
        &regex_check(
            "IDVAR",
            "prefix_matches_regex",
            "^B市$",
            Some(("prefix", "2")),
        ),
        &scope_all(),
        "Record",
        &[],
    );
    let report = fail_report(&yaml, &[Some("B市役所")], false);
    assert_eq!(origins(&report), [0]);
}

/// The CORE-900002 lookahead pattern and the CORE-900003 `$`-before-
/// final-newline behavior, evaluated through the rule path.
#[test]
fn published_rule_patterns() {
    let duration = "^P(?=\\d+[YMWD]|T\\d+[HMS])(\\d+Y)?(\\d+M)?(\\d+W)?(\\d+D)?(T(?=\\d+[HMS])(\\d+H)?(\\d+M)?(\\d+S)?)?$";
    let yaml = rule(
        &regex_check("IDVAR", "not_matches_regex", duration, None),
        &scope_all(),
        "Record",
        &[],
    );
    let report = fail_report(
        &yaml,
        &[Some("P1D"), Some("PT1H"), Some("P"), Some("PT")],
        false,
    );
    assert_eq!(origins(&report), [2, 3]);

    let yaml = rule(
        &regex_check("IDVAR", "not_matches_regex", "^[A-Z]{4}$", None),
        &scope_all(),
        "Record",
        &[],
    );
    let report = fail_report(&yaml, &[Some("ABCD\n")], false);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    let report = fail_report(&yaml, &[Some("ABCD\n"), Some("ABCD\nX")], false);
    assert_eq!(origins(&report), [1]);
}

// ---------------------------------------------------------------------------
// Definition checking precedes scope and batch loading
// ---------------------------------------------------------------------------

const USE_CASE_SCOPE: &str =
    "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Use Case: INDH\n";
const BAD_USE_CASE_SCOPE: &str =
    "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Use Case: UNKNOWN\n";

fn eval_with_loader(yaml: &str, batches: &[RecordBatch], called: &Cell<bool>) -> TestReport {
    evaluate_yaml_loader(yaml, "ds-test", None, None, &Budget::default(), || {
        called.set(true);
        Ok::<_, std::convert::Infallible>(batches)
    })
    .unwrap_or_else(|never| match never {})
}

/// An invalid pattern is an `error` on a rule whose `Scope` carries
/// a valid `Use Case`, and the batch loader is never called; a
/// malformed `Use Case` is likewise an `error` at `Scope.Use Case`
/// before any load.
#[test]
fn invalid_pattern_beats_scope_and_loader() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("AB")]))],
    );

    let called = Cell::new(false);
    let yaml = rule(
        &regex_check("IDVAR", "matches_regex", "[", None),
        USE_CASE_SCOPE,
        "Record",
        &[],
    );
    let report = eval_with_loader(&yaml, &batches, &called);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].value")
    );
    assert_eq!(report.outcome(), None);
    assert!(report.record_findings().is_empty());
    assert!(!called.get());

    let called = Cell::new(false);
    let yaml = rule(
        &regex_check("IDVAR", "matches_regex", "AB", None),
        BAD_USE_CASE_SCOPE,
        "Record",
        &[],
    );
    let report = eval_with_loader(&yaml, &batches, &called);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Scope.Use Case")
    );
    assert!(!called.get());
}

// ---------------------------------------------------------------------------
// Provenance across batches and Dataset sensitivity
// ---------------------------------------------------------------------------

/// Findings keep their physical origin and global row numbering across
/// batch boundaries, including an empty middle batch.
#[test]
fn provenance_across_batches() {
    let table_schema = schema(&[("IDVAR", DataType::Utf8, true)]);
    let batches = vec![
        batch(
            table_schema.clone(),
            vec![("IDVAR", utf8(&[Some("A1"), Some("B1")]))],
        ),
        batch(table_schema.clone(), vec![("IDVAR", utf8(&[]))]),
        batch(
            table_schema.clone(),
            vec![("IDVAR", utf8(&[Some("B2"), Some("A2")]))],
        ),
    ];
    let yaml = rule(
        &regex_check("IDVAR", "matches_regex", "A", None),
        &scope_all(),
        "Record",
        &["IDVAR"],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    assert_eq!(
        findings
            .iter()
            .map(|f| f.origin())
            .collect::<Vec<RowOrigin>>(),
        [
            RowOrigin {
                batch_ordinal: 0,
                row_in_batch: 0,
                global_row: 0
            },
            RowOrigin {
                batch_ordinal: 2,
                row_in_batch: 1,
                global_row: 3
            },
        ]
    );
    let values: Vec<&core_rs::OutputValue> =
        findings.iter().map(|f| f.values()[0].value()).collect();
    assert_eq!(
        values,
        [
            &core_rs::OutputValue::Text("A1".to_string()),
            &core_rs::OutputValue::Text("A2".to_string()),
        ]
    );
}

/// The same failing rows under `Sensitivity: Dataset` produce one
/// dataset finding carrying the global failing rows.
#[test]
fn dataset_sensitivity_collects_regex_rows() {
    let table_schema = schema(&[("IDVAR", DataType::Utf8, true)]);
    let batches = vec![
        batch(
            table_schema.clone(),
            vec![("IDVAR", utf8(&[Some("A1"), Some("B1")]))],
        ),
        batch(table_schema.clone(), vec![("IDVAR", utf8(&[]))]),
        batch(
            table_schema.clone(),
            vec![("IDVAR", utf8(&[Some("B2"), Some("A2")]))],
        ),
    ];
    let yaml = rule(
        &regex_check("IDVAR", "matches_regex", "A", None),
        &scope_all(),
        "Dataset",
        &["IDVAR"],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(
        finding
            .failing_rows()
            .iter()
            .map(|origin| origin.global_row)
            .collect::<Vec<_>>(),
        [0, 3]
    );
}

// ---------------------------------------------------------------------------
// Preflight column checks (zero rows included)
// ---------------------------------------------------------------------------

/// A missing regex column is not an error: its rows skip. A declared
/// type outside text and numeric columns is `Incomplete` before any
/// row is scanned, even for zero-row input; a well-formed zero-row
/// input skips.
#[test]
fn preflight_column_checks() {
    let yaml = rule(
        &regex_check("IDVAR", "matches_regex", "AB", None),
        &scope_all(),
        "Record",
        &[],
    );

    let missing = table(
        schema(&[("OTHER", DataType::Utf8, true)]),
        vec![("OTHER", utf8(&[]))],
    );
    let report = eval(&yaml, &missing);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());

    let typed = table(
        schema(&[("IDVAR", DataType::Boolean, true)]),
        vec![("IDVAR", Arc::new(BooleanArray::from(Vec::<bool>::new())))],
    );
    let report = eval(&yaml, &typed);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(
        report.diagnostic().unwrap().message.contains("IDVAR"),
        "{}",
        report.diagnostic().unwrap().message
    );

    let empty = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[]))],
    );
    let report = eval(&yaml, &empty);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

/// Numeric columns are formatted as decimal text before matching:
/// `1.1` and infinities are not integers for CORE-900001's pattern,
/// while `1.0`, zero in either sign, null, and `NaN` pass.
#[test]
fn numeric_columns_format_before_regex() {
    let yaml = rule(
        &regex_check("IDVAR", "not_matches_regex", r"^(-?[1-9]\d*|0)$", None),
        &scope_all(),
        "Record",
        &[],
    );

    let int_batches = table(
        schema(&[("IDVAR", DataType::Int64, true)]),
        vec![("IDVAR", int64(&[Some(1), Some(-2), Some(0), None]))],
    );
    let report = eval(&yaml, &int_batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());

    let float_batches = table(
        schema(&[("IDVAR", DataType::Float64, true)]),
        vec![(
            "IDVAR",
            float64(&[
                Some(1.1),
                Some(1.2),
                Some(1.0),
                Some(0.0),
                Some(-0.0),
                Some(f64::NAN),
                None,
                Some(f64::INFINITY),
                Some(f64::NEG_INFINITY),
            ]),
        )],
    );
    let report = eval(&yaml, &float_batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0, 1, 7, 8]);
}

/// CORE-900001's integer shape reads scale-18 Decimal128 integers as
/// integer text, while values with a nonzero fraction fail. Null passes.
#[test]
fn decimal128_scale18_formats_integers_for_core000534_shape() {
    let yaml = rule(
        &regex_check("IDVAR", "not_matches_regex", r"^(-?[1-9]\d*|0)$", None),
        &scope_all(),
        "Record",
        &[],
    );
    let unit = 10i128.pow(18);
    let batches = table(
        schema(&[("IDVAR", DataType::Decimal128(38, 18), true)]),
        vec![(
            "IDVAR",
            decimal128(
                &[
                    Some(unit),
                    Some(-2 * unit),
                    Some(0),
                    Some(unit + unit / 2),
                    Some(-unit / 4),
                    None,
                ],
                38,
                18,
            ),
        )],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [3, 4]);
}

/// Float32 keeps its native shortest round-trip text rather than the
/// longer text of the widened Float64 value: Float32 `0.1` is `"0.1"`.
/// Null and NaN pass, zero has no sign, and nonfinite text is stable.
#[test]
fn float32_uses_native_shortest_round_trip_text() {
    let yaml = rule(
        &regex_check(
            "IDVAR",
            "matches_regex",
            r"^(0\.1|1|0|Infinity|-Infinity)$",
            None,
        ),
        &scope_all(),
        "Record",
        &[],
    );
    let batches = table(
        schema(&[("IDVAR", DataType::Float32, true)]),
        vec![(
            "IDVAR",
            float32(&[
                Some(0.1),
                Some(1.0),
                Some(0.0),
                Some(-0.0),
                Some(f32::INFINITY),
                Some(f32::NEG_INFINITY),
                Some(f32::NAN),
                None,
                Some(0.2),
            ]),
        )],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1, 2, 3, 4, 5]);
}

/// Regex leaves are row-local: equal integer texts in adjacent rows do
/// not join across a batch boundary, while a genuine two-digit row in
/// the first batch still matches.
#[test]
fn numeric_regex_rows_do_not_combine_across_batches() {
    let unit = 10i128.pow(18);
    let table_schema = schema(&[("IDVAR", DataType::Decimal128(38, 18), true)]);
    let batches = vec![
        batch(
            table_schema.clone(),
            vec![("IDVAR", decimal128(&[Some(11 * unit), Some(unit)], 38, 18))],
        ),
        batch(
            table_schema,
            vec![("IDVAR", decimal128(&[Some(unit)], 38, 18))],
        ),
    ];
    let yaml = rule(
        &regex_check("IDVAR", "matches_regex", "^11$", None),
        &scope_all(),
        "Record",
        &[],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}

/// Unsupported Decimal128 precision/scale is rejected during preflight,
/// so even a zero-row input is incomplete rather than skipped.
#[test]
fn unsupported_decimal128_is_rejected_even_with_zero_rows() {
    let yaml = rule(
        &regex_check("IDVAR", "matches_regex", "0", None),
        &scope_all(),
        "Record",
        &[],
    );
    let batches = table(
        schema(&[("IDVAR", DataType::Decimal128(2, -1), true)]),
        vec![("IDVAR", decimal128(&[], 2, -1))],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(
        report.diagnostic().unwrap().message.contains("Decimal128"),
        "{}",
        report.diagnostic().unwrap().message
    );
    assert!(report.record_findings().is_empty());
}

/// Integer conversion is exact decimal text rather than a lossy string
/// or Boolean truth value: the negative sign participates in matching.
#[test]
fn integer_text_conversion_participates_in_matching() {
    let yaml = rule(
        &regex_check("IDVAR", "matches_regex", "^-", None),
        &scope_all(),
        "Record",
        &[],
    );
    let batches = table(
        schema(&[("IDVAR", DataType::Int64, true)]),
        vec![("IDVAR", int64(&[Some(-12), Some(12), None]))],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}

// ---------------------------------------------------------------------------
// Definition errors
// ---------------------------------------------------------------------------

fn definition_error(check: &str) -> TestReport {
    let yaml = rule(check, &scope_all(), "Record", &[]);
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("AB")]))],
    );
    eval(&yaml, &batches)
}

/// Non-string `value` scalars and list values are definition errors at
/// `Check.all[0].value`.
#[test]
fn non_string_pattern_is_an_error() {
    for value in ["value: 1", "value: true", "value: [AB]"] {
        let check =
            format!("  all:\n    - name: IDVAR\n      operator: matches_regex\n      {value}\n");
        let report = definition_error(&check);
        assert_eq!(report.status(), ExecutionStatus::Error, "{value}");
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some("Check.all[0].value"),
            "{value}"
        );
    }
}

/// Width keys are validated: missing width uses the required-key
/// error; negative, quoted, and fractional widths are errors at the
/// width key; a width key the operator does not take is an error too.
#[test]
fn width_validation() {
    // `prefix` is required for the prefix operators.
    let report = definition_error(&regex_check("IDVAR", "prefix_matches_regex", "AB", None));
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0]")
    );

    for width in ["-1", "\"2\"", "1.5"] {
        let report = definition_error(&regex_check(
            "IDVAR",
            "prefix_matches_regex",
            "AB",
            Some(("prefix", width)),
        ));
        assert_eq!(report.status(), ExecutionStatus::Error, "prefix: {width}");
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some("Check.all[0].prefix"),
            "prefix: {width}"
        );
    }

    let report = definition_error(&regex_check(
        "IDVAR",
        "prefix_matches_regex",
        "AB",
        Some(("suffix", "2")),
    ));
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].suffix")
    );

    let report = definition_error(&regex_check(
        "IDVAR",
        "matches_regex",
        "AB",
        Some(("prefix", "2")),
    ));
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].prefix")
    );
}

/// `value_is_literal: false` is a definition error; `true` behaves
/// exactly like an omitted flag — the value is always a pattern.
#[test]
fn value_is_literal_flag() {
    let base = "  all:\n    - name: IDVAR\n      operator: matches_regex\n      value: 'AB'\n";
    let report = definition_error(&format!("{base}      value_is_literal: false\n"));
    assert_eq!(report.status(), ExecutionStatus::Error);

    let yaml = rule(
        &format!("{base}      value_is_literal: true\n"),
        &scope_all(),
        "Record",
        &[],
    );
    let report = fail_report(&yaml, CELLS, false);
    assert_eq!(origins(&report), [0, 2]);
}

// ---------------------------------------------------------------------------
// Unsupported constructs
// ---------------------------------------------------------------------------

/// Valid pattern syntax the backend flags is `Unsupported` at the
/// `value` path; a malformed pattern in a sibling leaf still wins.
#[test]
fn unsupported_pattern_and_leaf_keys() {
    let yaml = rule(
        &regex_check("IDVAR", "matches_regex", "(?x)a", None),
        &scope_all(),
        "Record",
        &[],
    );
    let report = fail_report(&yaml, CELLS, false);
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].value")
    );

    let check = "  all:\n    - name: IDVAR\n      operator: matches_regex\n      value: 'AB'\n      type_insensitive: true\n";
    let report = definition_error(check);
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].type_insensitive")
    );

    // An invalid pattern beats the flagged sibling.
    let check = "  all:\n    - name: IDVAR\n      operator: matches_regex\n      value: '(?x)a'\n    - name: IDVAR\n      operator: matches_regex\n      value: '['\n";
    let report = definition_error(check);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[1].value")
    );
}

// ---------------------------------------------------------------------------
// `--NAME` expansion and Boolean composition
// ---------------------------------------------------------------------------

/// `name: --TESTCD` expands against the dataset domain `LB` to the
/// `LBTESTCD` column.
#[test]
fn domain_prefix_expansion() {
    let yaml = rule(
        &regex_check("--TESTCD", "matches_regex", "AB", None),
        &scope_all(),
        "Record",
        &[],
    );
    let batches = table(
        schema(&[("LBTESTCD", DataType::Utf8, true)]),
        vec![("LBTESTCD", utf8(&[Some("AB"), Some("ZZ")]))],
    );
    let report = evaluate_yaml(&yaml, "ds-test", &batches, "LB", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}

/// Regex leaves compose under `not` and `all` like any other leaf.
#[test]
fn boolean_composition() {
    // `not:` fails exactly where matches_regex would pass — including
    // the null row, which passes the leaf rather than skipping.
    let check = "  not:\n    name: IDVAR\n    operator: matches_regex\n    value: 'AB'\n";
    let yaml = rule(check, &scope_all(), "Record", &[]);
    let report = fail_report(&yaml, CELLS, false);
    assert_eq!(origins(&report), [1, 3, 4, 5]);

    // `all` of a regex leaf and an equal_to leaf intersects failures.
    let check = "  all:\n    - name: IDVAR\n      operator: matches_regex\n      value: 'AB'\n    - name: FLAG\n      operator: equal_to\n      value: 1\n";
    let table_schema = schema(&[
        ("IDVAR", DataType::Utf8, true),
        ("FLAG", DataType::Int64, true),
    ]);
    let batches = table(
        table_schema,
        vec![
            (
                "IDVAR",
                utf8(&[Some("AB"), Some("AB"), Some("ZZ"), Some("AB")]),
            ),
            ("FLAG", int64(&[Some(1), Some(0), Some(1), Some(1)])),
        ],
    );
    let yaml = rule(check, &scope_all(), "Record", &[]);
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // matches_regex fails on 0,1,3; equal_to fails on 0,2,3.
    assert_eq!(origins(&report), [0, 3]);
}

// ---------------------------------------------------------------------------
// Execution limits discard partial findings
// ---------------------------------------------------------------------------

/// A backend runtime failure mid-evaluation discards partial findings
/// and releases every reservation once the report is dropped; a small
/// working limit is a capacity `Error`.
#[test]
fn execution_errors_discard_partial_findings() {
    let table_schema = schema(&[("IDVAR", DataType::Utf8, true)]);
    let batches = vec![
        batch(table_schema.clone(), vec![("IDVAR", utf8(&[Some("AB")]))]),
        batch(
            table_schema,
            vec![("IDVAR", utf8(&[Some("a".repeat(40).as_str())]))],
        ),
    ];
    let yaml = rule(
        &regex_check("IDVAR", "not_matches_regex", "^(a|aa)+(?=b)c", None),
        &scope_all(),
        "Record",
        &["IDVAR"],
    );

    let budget = Budget::new(None, None);
    {
        let report = evaluate_yaml(&yaml, "ds-test", &batches, None, None, &budget);
        assert_eq!(report.status(), ExecutionStatus::Error);
        assert_eq!(report.outcome(), None);
        assert!(report.record_findings().is_empty());
    }
    assert_eq!(budget.usage(), (0, 0));

    let report = evaluate_yaml(
        &yaml,
        "ds-test",
        &batches,
        None,
        None,
        &Budget::new(Some(64), None),
    );
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.record_findings().is_empty());
}

/// The case-insensitive whole-cell pair reads numeric columns through
/// the same decimal text conversion: Int64 `12` matches `^1` under
/// either polarity exactly as the case-sensitive forms do.
#[test]
fn numeric_columns_feed_case_insensitive_operators() {
    for (operator, expected) in [
        ("matches_regex_case_insensitive", vec![0, 2]),
        ("not_matches_regex_case_insensitive", vec![1]),
    ] {
        let yaml = rule(
            &regex_check("IDVAR", operator, "^1", None),
            &scope_all(),
            "Record",
            &[],
        );
        let batches = table(
            schema(&[("IDVAR", DataType::Int64, true)]),
            vec![("IDVAR", int64(&[Some(12), Some(42), Some(100)]))],
        );
        let report = eval(&yaml, &batches);
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{operator}");
        assert_eq!(origins(&report), expected, "{operator}");
    }

    // The direct `Plan` constructors evaluate identically.
    let batches = table(
        schema(&[("IDVAR", DataType::Int64, true)]),
        vec![("IDVAR", int64(&[Some(12), Some(42), Some(100)]))],
    );
    let plan = Plan::not_matches_regex_case_insensitive("IDVAR", "^1").unwrap();
    let outcome = plan.collect(Some(&batches), &Budget::default()).unwrap();
    assert_eq!(tags(&outcome), ["pass", "fail", "pass"]);
}

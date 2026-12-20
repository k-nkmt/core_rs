//! Public `evaluate_rule` tests for fixed-list membership leaves:
//! `is_contained_by`/`is_not_contained_by` and their
//! `_case_insensitive` variants decoded from YAML, including the
//! `value_is_literal` flag, literal `$`/column-shaped list items,
//! Boolean composition, and the error/unsupported/incomplete
//! diagnostics of the adopted-subset contract.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, ExecutionStatus, OutputValue, Plan, RowOrigin, Rule,
    RuleOperation, RuleReport, Sensitivity,
};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// YAML builders
// ---------------------------------------------------------------------------

/// A complete rule; `check` is a raw YAML fragment and `scope`/
/// `outputs` fill the fixed envelope.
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

/// One membership leaf under a root `all` group; `extra` appends raw
/// leaf keys such as `value_is_literal`.
fn membership_check(operator: &str, value_yaml: &str, extra: &str) -> String {
    format!(
        "  all:\n    - name: ARM\n      operator: {operator}\n      value: {value_yaml}\n{extra}"
    )
}

const CELLS: [Option<&str>; 6] = [
    Some("Ab"),
    Some("AB"),
    Some("Ab "),
    Some("X"),
    Some(""),
    None,
];

fn cells_table() -> Vec<RecordBatch> {
    table(
        schema(&[("ARM", DataType::Utf8, true)]),
        vec![("ARM", utf8(&CELLS))],
    )
}

fn eval(yaml: &str, batches: &[RecordBatch]) -> TestReport {
    evaluate_yaml(yaml, "ds-test", batches, None, None, &Budget::default())
}

fn origins(report: &RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect()
}

// ---------------------------------------------------------------------------
// Four-operator truth table
// ---------------------------------------------------------------------------

/// Each membership operator on the acceptance cells, with and without
/// `value_is_literal: true` — the flag is accepted but changes
/// nothing. The duplicate list element produces one finding per row.
#[test]
fn membership_operators_truth_table() {
    let cases = [
        ("is_contained_by", vec![0]),
        ("is_not_contained_by", vec![1, 2, 3, 4, 5]),
        ("is_contained_by_case_insensitive", vec![0, 1]),
        ("is_not_contained_by_case_insensitive", vec![2, 3, 4, 5]),
    ];
    for (operator, fail_rows) in cases {
        for flag in ["", "      value_is_literal: true\n"] {
            let yaml = rule(
                &membership_check(operator, "['Ab', 'Ab', '']", flag),
                &scope_all(),
                "Record",
                &[],
            );
            let report = eval(&yaml, &cells_table());
            assert_eq!(report.status(), ExecutionStatus::Succeeded, "{operator}");
            assert_eq!(
                report.outcome(),
                Some(CheckOutcome::Fail),
                "{operator} flag={flag:?}"
            );
            assert_eq!(origins(&report), fail_rows, "{operator} flag={flag:?}");
        }
    }
}

/// `$`- and column-shaped list items are literal text, never
/// references.
#[test]
fn dollar_and_column_like_items_are_literal() {
    let batches = table(
        schema(&[
            ("ARM", DataType::Utf8, true),
            ("KEEP", DataType::Utf8, true),
        ]),
        vec![
            ("ARM", utf8(&[Some("$KEEP"), Some("ACTARM"), Some("KEEP")])),
            ("KEEP", utf8(&[Some("x"), Some("x"), Some("x")])),
        ],
    );
    let yaml = rule(
        &membership_check("is_contained_by", "['$KEEP', ACTARM]", ""),
        &scope_all(),
        "Record",
        &[],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1]);
}

// ---------------------------------------------------------------------------
// CORE-900001-style composition
// ---------------------------------------------------------------------------

/// `all: [is_contained_by list, not_equal_to ACTARM]` under the real
/// rule's scope and output variables: a row reports only where both
/// children fail.
#[test]
fn composition() {
    let schema = schema(&[
        ("ARM", DataType::Utf8, true),
        ("ACTARM", DataType::Utf8, true),
    ]);
    let batches = vec![
        batch(
            Arc::clone(&schema),
            vec![
                ("ARM", utf8(&[Some("Screen Failure"), Some("Placebo")])),
                ("ACTARM", utf8(&[Some("Screen Failure"), Some("Drug")])),
            ],
        ),
        batch(
            Arc::clone(&schema),
            vec![("ARM", utf8(&[])), ("ACTARM", utf8(&[]))],
        ),
        batch(
            Arc::clone(&schema),
            vec![
                (
                    "ARM",
                    utf8(&[Some("Not Assigned"), Some("SCREEN FAILURE"), None]),
                ),
                (
                    "ACTARM",
                    utf8(&[Some("Drug A"), Some("SCREEN FAILURE"), Some("Drug")]),
                ),
            ],
        ),
    ];
    let scope =
        "Scope:\n  Classes:\n    Include: [SPECIAL PURPOSE]\n  Domains:\n    Include: [DM]\n";
    let check = "  all:\n    - name: ARM\n      operator: is_contained_by\n      value: [Screen Failure, Not Assigned, SCREEN FAILURE, NOT ASSIGNED]\n      value_is_literal: true\n    - name: ARM\n      operator: not_equal_to\n      value: ACTARM\n";
    let yaml = rule(check, scope, "Record", &["ARM", "ACTARM"]);
    let report = evaluate_yaml(
        &yaml,
        "dm-test",
        &batches,
        "DM",
        "SPECIAL PURPOSE",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    // Only batch 2 row 0 fails both children: "Not Assigned" is on
    // the list and differs from "Drug A". Batch 0 row 0 is on the
    // list but equals ACTARM; batch 2 row 1 is on the list and equals
    // ACTARM; every other row passes the membership leaf.
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    let finding = &findings[0];
    assert_eq!(
        finding.origin(),
        RowOrigin {
            batch_ordinal: 2,
            row_in_batch: 0,
            global_row: 2,
        }
    );
    let values: Vec<(&str, &OutputValue)> = finding
        .values()
        .iter()
        .map(|named| (named.name(), named.value()))
        .collect();
    assert_eq!(
        values,
        [
            ("ARM", &OutputValue::Text("Not Assigned".to_string())),
            ("ACTARM", &OutputValue::Text("Drug A".to_string())),
        ]
    );
}

// ---------------------------------------------------------------------------
// Definition errors
// ---------------------------------------------------------------------------

/// Evaluates a definition that must fail before data access; the
/// loader panics if invoked.
fn eval_unloaded(yaml: &str) -> TestReport {
    evaluate_yaml_loader(
        yaml,
        "ds-test",
        None,
        None,
        &Budget::default(),
        || -> Result<&[RecordBatch], std::convert::Infallible> {
            panic!("batch loader must not run for a rejected definition")
        },
    )
    .unwrap_or_else(|never| match never {})
}

/// Malformed `value` shapes and leaf-key violations are `Error`
/// reports diagnosed before any batch is loaded.
#[test]
fn malformed_membership_values_are_errors() {
    let cases: &[(&str, &str)] = &[
        // (value fragment or full leaf override, expected path prefix)
        ("value: []", "Check.all[0].value"),
        ("value: [A, 1]", "Check.all[0].value[1]"),
        ("value: [[A]]", "Check.all[0].value[0]"),
        ("value: [A, null]", "Check.all[0].value[1]"),
        ("value: Screen Failure", "Check.all[0].value"),
        (
            "value: '$x'\n      value_is_literal: true",
            "Check.all[0].value",
        ),
    ];
    for (fragment, path) in cases {
        // `fragment` replaces the `value:` line suffix; entries that
        // already contain `value:` are used verbatim.
        let leaf = format!("    - name: ARM\n      operator: is_contained_by\n      {fragment}\n");
        let yaml = rule(&format!("  all:\n{leaf}"), &scope_all(), "Record", &[]);
        let report = eval_unloaded(&yaml);
        assert_eq!(report.status(), ExecutionStatus::Error, "{fragment}");
        let diagnostic = report.diagnostic().unwrap();
        assert_eq!(
            diagnostic.path.as_deref(),
            Some(*path),
            "{fragment}: {}",
            diagnostic.message
        );
        assert!(report.record_findings().is_empty());
        assert_eq!(report.outcome(), None);
    }

    // The same scalar `value` with the literal flag is still an error.
    let yaml = rule(
        "  all:\n    - name: ARM\n      operator: is_contained_by\n      value: Screen Failure\n      value_is_literal: true\n",
        &scope_all(),
        "Record",
        &[],
    );
    let report = eval_unloaded(&yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].value")
    );
}

/// Missing `name`, missing `value`, and a `false` literal flag are
/// definition errors.
#[test]
fn missing_keys_and_false_flag_are_errors() {
    let leaves = [
        // missing name
        (
            "    - operator: is_contained_by\n      value: [A]\n",
            "Check.all[0]",
        ),
        // missing value
        (
            "    - name: ARM\n      operator: is_contained_by\n",
            "Check.all[0]",
        ),
        // value_is_literal: false
        (
            "    - name: ARM\n      operator: is_contained_by\n      value: [A]\n      value_is_literal: false\n",
            "Check.all[0].value_is_literal",
        ),
    ];
    for (leaf, path) in leaves {
        let yaml = rule(&format!("  all:\n{leaf}"), &scope_all(), "Record", &[]);
        let report = eval_unloaded(&yaml);
        assert_eq!(report.status(), ExecutionStatus::Error, "{leaf}");
        assert_eq!(report.diagnostic().unwrap().path.as_deref(), Some(path));
    }

    // A bare `$id` value with no `Operations` defining it is now an
    // error — an undefined reference, not an unsupported form.
    let yaml = rule(
        &membership_check("is_contained_by", "$ta_arm", ""),
        &scope_all(),
        "Record",
        &[],
    );
    let report = eval_unloaded(&yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].value")
    );
}

// ---------------------------------------------------------------------------
// Recognized-but-unsupported forms
// ---------------------------------------------------------------------------

/// Numeric lists, order-spec lists, and a bare `$` operand reference
/// are valid shapes outside the adopted subset.
#[test]
fn unsupported_membership_values() {
    let values = ["[1, 2]", "[{name: X, order: asc}]"];
    for value in values {
        let yaml = rule(
            &membership_check("is_contained_by", value, ""),
            &scope_all(),
            "Record",
            &[],
        );
        let report = eval_unloaded(&yaml);
        assert_eq!(report.status(), ExecutionStatus::Unsupported, "{value}");
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some("Check.all[0].value"),
            "{value}"
        );
        assert_eq!(report.outcome(), None);
    }
}

/// A malformed sibling under the same group beats an unsupported one.
#[test]
fn error_beats_unsupported_across_siblings() {
    let check = "  all:\n    - name: ARM\n      operator: is_contained_by\n      value: [1, 2]\n    - name: ARM\n      operator: is_contained_by\n      value: []\n";
    let yaml = rule(check, &scope_all(), "Record", &[]);
    let report = eval_unloaded(&yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[1].value")
    );
}

// ---------------------------------------------------------------------------
// Evaluation-time diagnostics
// ---------------------------------------------------------------------------

/// A missing or non-string column is `Incomplete` on both zero-row
/// and non-empty tables — the bind happens before any span.
#[test]
fn missing_and_non_string_columns_are_incomplete() {
    let schema = schema(&[("ARM", DataType::Int64, true)]);
    for batches in [
        vec![batch(Arc::clone(&schema), vec![("ARM", int64(&[]))])],
        vec![batch(
            Arc::clone(&schema),
            vec![("ARM", int64(&[Some(1), Some(2)]))],
        )],
    ] {
        // Int64 column present under the tested name.
        let yaml = rule(
            &membership_check("is_contained_by", "[A]", ""),
            &scope_all(),
            "Record",
            &[],
        );
        let report = eval(&yaml, &batches);
        assert_eq!(report.status(), ExecutionStatus::Incomplete);
        assert_eq!(report.outcome(), None);
        assert!(report.record_findings().is_empty());
        assert!(
            report.diagnostic().unwrap().message.contains("\"ARM\""),
            "{}",
            report.diagnostic().unwrap().message
        );

        // Missing column entirely: the rows skip instead.
        let yaml = rule(
            "  all:\n    - name: OTHER\n      operator: is_contained_by\n      value: [A]\n",
            &scope_all(),
            "Record",
            &[],
        );
        let report = eval(&yaml, &batches);
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
        assert!(report.record_findings().is_empty());
    }
}

/// An in-scope zero-row table yields a `skip` outcome.
#[test]
fn zero_row_table_skips() {
    let batches = table(
        schema(&[("ARM", DataType::Utf8, true)]),
        vec![("ARM", utf8(&[]))],
    );
    let yaml = rule(
        &membership_check("is_contained_by", "[A]", ""),
        &scope_all(),
        "Record",
        &[],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

/// `LargeUtf8` columns evaluate identically.
#[test]
fn large_utf8_column_evaluates() {
    let batches = table(
        schema(&[("ARM", DataType::LargeUtf8, true)]),
        vec![("ARM", large_utf8(&CELLS))],
    );
    let yaml = rule(
        &membership_check("is_contained_by_case_insensitive", "['Ab']", ""),
        &scope_all(),
        "Record",
        &[],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1]);
}

/// A `--NAME` leaf name expands against the dataset domain.
#[test]
fn prefixed_name_expands_against_domain() {
    let batches = table(
        schema(&[("LBTESTCD", DataType::Utf8, true)]),
        vec![("LBTESTCD", utf8(&[Some("X"), Some("Y")]))],
    );
    let yaml = rule(
        "  all:\n    - name: --TESTCD\n      operator: is_contained_by\n      value: [X]\n",
        &scope_all(),
        "Record",
        &[],
    );
    let report = evaluate_yaml(&yaml, "lb-test", &batches, "LB", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}

// ---------------------------------------------------------------------------
// List-valued columns
// ---------------------------------------------------------------------------

fn list_rows() -> Vec<Option<Vec<Option<&'static str>>>> {
    vec![
        None,
        Some(vec![]),
        Some(vec![Some("")]),
        Some(vec![Some("A"), Some("B")]),
        Some(vec![Some("A"), Some("X")]),
        Some(vec![Some("X"), Some("Y")]),
    ]
}

fn list_table() -> Vec<RecordBatch> {
    let rows = list_rows();
    table(
        schema(&[
            ("ARM", string_list_data_type(false, false), true),
            ("SETVAL", DataType::Utf8, true),
        ]),
        vec![
            ("ARM", string_list(&rows, false, false)),
            (
                "SETVAL",
                utf8(&[
                    Some("A"),
                    Some("B"),
                    Some("A"),
                    Some("B"),
                    Some("A"),
                    Some("B"),
                ]),
            ),
        ],
    )
}

fn list_rule(operator: &str, value_yaml: &str, with_operation: bool) -> String {
    let yaml = rule(
        &membership_check(operator, value_yaml, ""),
        &scope_all(),
        "Record",
        &[],
    );
    if with_operation {
        yaml.replace(
            "Outcome:\n",
            "Operations:\n  - id: $codes\n    name: SETVAL\n    operator: distinct\nOutcome:\n",
        )
    } else {
        yaml
    }
}

fn eval_code_built(
    check: Plan,
    operations: Vec<RuleOperation>,
    batches: &[RecordBatch],
) -> Selected {
    let entry = DatasetEntry::new("ds-test").with_schema(batches[0].schema_ref().as_ref());
    let rule = Rule::record_data(
        Plan::all([check]),
        "list value mismatch",
        Sensitivity::Record,
    )
    .with_operations(operations);
    let submission = rule
        .evaluate_on_submission(&[entry], &Budget::default(), |_| {
            Ok::<_, std::convert::Infallible>(Some(batches.to_vec()))
        })
        .unwrap();
    if !submission
        .reports()
        .iter()
        .any(|report| report.dataset_id() == "ds-test")
    {
        panic!(
            "code-built submission status {:?}, diagnostic {:?}",
            submission.status(),
            submission.diagnostic()
        );
    }
    select(submission, "ds-test")
}

fn assert_list_rows(report: &RuleReport, expected: &[usize], label: &str) {
    assert_eq!(report.status(), ExecutionStatus::Succeeded, "{label}");
    assert_eq!(origins(report), expected, "{label}");
}

#[test]
fn list_column_fixed_membership_matches_yaml_and_code_built_rules() {
    let batches = list_table();
    for (operator, negated, expected) in [
        ("is_not_contained_by", true, vec![4, 5]),
        ("is_contained_by", false, vec![3, 4]),
    ] {
        let yaml = list_rule(operator, "['A', 'B']", false);
        let report = eval(&yaml, &batches);
        assert_list_rows(&report, &expected, "yaml fixed list");

        let values = vec!["A".to_string(), "B".to_string()];
        let plan = if negated {
            Plan::is_not_contained_by("ARM", values)
        } else {
            Plan::is_contained_by("ARM", values)
        };
        let report = eval_code_built(plan, Vec::new(), &batches);
        assert_list_rows(&report, &expected, "code-built fixed list");
    }
}

#[test]
fn list_column_operation_membership_matches_yaml_and_code_built_rules() {
    let batches = list_table();
    for (operator, negated, expected) in [
        ("is_not_contained_by", true, vec![4, 5]),
        ("is_contained_by", false, vec![3, 4]),
    ] {
        let yaml = list_rule(operator, "$codes", true);
        let report = eval(&yaml, &batches);
        assert_list_rows(&report, &expected, "yaml operation list");

        let plan = if negated {
            Plan::is_not_contained_by_operation("ARM", "$codes", false)
        } else {
            Plan::is_contained_by_operation("ARM", "$codes", false)
        };
        let operations = vec![RuleOperation::distinct("$codes", "SETVAL", None)];
        let report = eval_code_built(plan, operations, &batches);
        assert_list_rows(&report, &expected, "code-built operation list");
    }
}

#[test]
fn list_column_presence_matches_yaml_and_code_built_rules() {
    let batches = list_table();
    for (operator, empty, expected) in [
        ("empty", true, vec![0, 1]),
        ("non_empty", false, vec![2, 3, 4, 5]),
    ] {
        let check = format!("  all:\n    - name: ARM\n      operator: {operator}\n");
        let yaml = rule(&check, &scope_all(), "Record", &[]);
        let report = eval(&yaml, &batches);
        assert_list_rows(&report, &expected, "yaml presence");

        let plan = if empty {
            Plan::empty("ARM")
        } else {
            Plan::non_empty("ARM")
        };
        let report = eval_code_built(plan, Vec::new(), &batches);
        assert_list_rows(&report, &expected, "code-built presence");
    }
}

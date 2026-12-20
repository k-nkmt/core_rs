//! Whole-table set and ordered-list checks: `not_contains_all`,
//! `shares_no_elements_with`, and `is_not_ordered_subset_of` decide
//! one verdict over every batch and pass it to every row.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{Budget, CheckOutcome, EvaluationError, ExecutionStatus, Plan, Rule, Sensitivity};

fn schema2() -> std::sync::Arc<arrow_schema::Schema> {
    schema(&[
        ("TSPARMCD", DataType::Utf8, true),
        ("TSVAL", DataType::Utf8, true),
    ])
}

/// One TSPARMCD column across the given batch value lists; TSVAL
/// stays populated so row-level leaves can compose.
fn ts_batches(parmcd: &[&[Option<&str>]], tsval: &[&[Option<&str>]]) -> Vec<RecordBatch> {
    let schema = schema2();
    parmcd
        .iter()
        .zip(tsval)
        .map(|(parm, val)| {
            batch(
                schema.clone(),
                vec![("TSPARMCD", utf8(parm)), ("TSVAL", utf8(val))],
            )
        })
        .collect()
}

fn tags_of(plan: &Plan, batches: &[RecordBatch]) -> Vec<String> {
    tags(&plan.collect(Some(batches), &Budget::default()).unwrap())
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn rule(check: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE22\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: value mismatch\n\
         Check:\n{check}",
    )
}

fn eval_ts(yaml: &str, batches: &[RecordBatch]) -> TestReport {
    evaluate_yaml(
        yaml,
        "ts.xpt",
        batches,
        "TS",
        "TRIAL DESIGN",
        &Budget::default(),
    )
}

fn finding_rows(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row + 1)
        .collect()
}

// The pinned TS shape: CTAUG and a gap row (null, then "") in batch
// 0, an empty batch, and the required EGBLIND in a later batch.
fn ts_required_in_later_batch() -> Vec<RecordBatch> {
    ts_batches(
        &[&[Some("CTAUG"), None, Some("")], &[], &[Some("EGBLIND")]],
        &[
            &[Some("QT Studies"), Some("x"), Some("x")],
            &[],
            &[Some("x")],
        ],
    )
}

#[test]
fn not_contains_all_required_across_batches() {
    let plan = Plan::not_contains_all("TSPARMCD", strings(&["EGBLIND"]));
    assert_eq!(
        tags_of(&plan, &ts_required_in_later_batch()),
        ["pass", "pass", "pass", "pass"]
    );
}

#[test]
fn not_contains_all_missing_required_fails_every_row() {
    let batches = ts_required_in_later_batch();
    for required in [
        vec!["CTAUG", "MISSING"],
        vec!["EGBLIND", "EGBLIND"],
        vec![""],
        vec!["egblind"],
        vec!["EGBLIND "],
    ] {
        let plan = Plan::not_contains_all("TSPARMCD", strings(&required));
        assert_eq!(
            tags_of(&plan, &batches),
            ["fail"; 4],
            "required {required:?}"
        );
    }
}

#[test]
fn not_contains_all_empty_list_passes() {
    let plan = Plan::not_contains_all("TSPARMCD", Vec::<String>::new());
    assert_eq!(tags_of(&plan, &ts_required_in_later_batch()), ["pass"; 4]);
}

#[test]
fn shares_no_elements_with_column_intersection() {
    // The only shared value sits in a later batch: the whole-table
    // verdict is pass everywhere.
    let batches = vec![
        batch(
            schema2(),
            vec![
                ("TSPARMCD", utf8(&[Some("AESTDTC"), None])),
                ("TSVAL", utf8(&[Some("VISIT"), Some("OTHER")])),
            ],
        ),
        batch(
            schema2(),
            vec![
                ("TSPARMCD", utf8(&[Some("AEENDTC")])),
                ("TSVAL", utf8(&[Some("AEENDTC")])),
            ],
        ),
    ];
    assert_eq!(
        tags_of(
            &Plan::shares_no_elements_with_column("TSPARMCD", "TSVAL"),
            &batches
        ),
        ["pass"; 3]
    );
}

#[test]
fn shares_no_elements_with_disjoint_sets() {
    let batches = vec![
        batch(
            schema2(),
            vec![
                ("TSPARMCD", utf8(&[Some("AEDECOD"), None, Some("")])),
                ("TSVAL", utf8(&[Some("VISIT"), Some(""), None])),
            ],
        ),
        batch(
            schema2(),
            vec![
                ("TSPARMCD", utf8(&[Some("")])),
                ("TSVAL", utf8(&[Some("AEENDTC")])),
            ],
        ),
    ];
    // Neither the fixed list nor the column operand shares an
    // element — empties never count.
    assert_eq!(
        tags_of(
            &Plan::shares_no_elements_with("TSPARMCD", strings(&["VISIT", "AEENDTC", ""])),
            &batches
        ),
        ["fail"; 4]
    );
    assert_eq!(
        tags_of(
            &Plan::shares_no_elements_with_column("TSPARMCD", "TSVAL"),
            &batches
        ),
        ["fail"; 4]
    );
}

fn order_table(left: &[Option<&str>], right: &[Option<&str>]) -> Vec<RecordBatch> {
    vec![batch(
        schema2(),
        vec![("TSPARMCD", utf8(left)), ("TSVAL", utf8(right))],
    )]
}

#[test]
fn is_not_ordered_subset_of_fixed_list() {
    let right = strings(&["STUDYID", "USUBJID", "AETERM"]);
    assert_eq!(
        tags_of(
            &Plan::is_not_ordered_subset_of("TSPARMCD", right.clone()),
            &order_table(&[Some("STUDYID"), None, Some("AETERM")], &[Some("x"); 3]),
        ),
        ["pass"; 3]
    );
    // Reversed right order: AETERM's first position precedes
    // STUDYID's, so the strictly increasing run breaks.
    let reversed = order_table(
        &[Some("STUDYID"), None, Some("AETERM")],
        &[Some("AETERM"), Some("STUDYID"), Some("AETERM")],
    );
    assert_eq!(
        tags_of(
            &Plan::is_not_ordered_subset_of_column("TSPARMCD", "TSVAL"),
            &reversed
        ),
        ["fail"; 3]
    );
}

#[test]
fn is_not_ordered_subset_of_edge_cases() {
    let right = strings(&["STUDYID", "USUBJID", "AETERM"]);
    // A repeated left value cannot advance past its first position.
    assert_eq!(
        tags_of(
            &Plan::is_not_ordered_subset_of("TSPARMCD", right.clone()),
            &order_table(&[Some("STUDYID"), Some("STUDYID")], &[Some("x"); 2]),
        ),
        ["fail"; 2]
    );
    // A left value absent from the right fails.
    assert_eq!(
        tags_of(
            &Plan::is_not_ordered_subset_of("TSPARMCD", right.clone()),
            &order_table(&[Some("STUDYID"), Some("MISSING")], &[Some("x"); 2]),
        ),
        ["fail"; 2]
    );
    // An all-empty left set passes.
    assert_eq!(
        tags_of(
            &Plan::is_not_ordered_subset_of("TSPARMCD", right),
            &order_table(&[None, Some("")], &[Some("x"); 2]),
        ),
        ["pass"; 2]
    );
}

/// 32 batches of 1024 rows with the same value on both sides: the
/// column index holds one entry, so a 64 KiB working cap suffices.
#[test]
fn column_operand_grows_only_on_new_values() {
    let repeated = vec![Some("A"); 1024];
    let batches: Vec<RecordBatch> = (0..32)
        .map(|_| {
            batch(
                schema2(),
                vec![("TSPARMCD", utf8(&repeated)), ("TSVAL", utf8(&repeated))],
            )
        })
        .collect();
    let budget = Budget::new(Some(64 * 1024), None);
    let shared = Plan::shares_no_elements_with_column("TSPARMCD", "TSVAL")
        .collect(Some(&batches), &budget)
        .unwrap();
    assert_eq!(tags(&shared), vec!["pass"; 32 * 1024]);
    // Every "A" maps to first position 0, so the repeated left value
    // cannot advance — the ordered check fails on every row.
    let ordered = Plan::is_not_ordered_subset_of_column("TSPARMCD", "TSVAL")
        .collect(Some(&batches), &budget)
        .unwrap();
    assert_eq!(tags(&ordered), vec!["fail"; 32 * 1024]);
    drop(shared);
    drop(ordered);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn column_operand_unique_growth_still_caps() {
    // Each distinct right value charges its map delta: 4096 unique
    // values reject inside a 4 KiB working cap before the left scan.
    let unique: Vec<String> = (0..4096).map(|index| format!("V{index:04}")).collect();
    let right: Vec<Option<&str>> = unique.iter().map(|value| Some(value.as_str())).collect();
    let left = vec![Some("A"); 4096];
    let batches = vec![batch(
        schema2(),
        vec![("TSPARMCD", utf8(&left)), ("TSVAL", utf8(&right))],
    )];
    let budget = Budget::new(Some(4 * 1024), None);
    assert!(matches!(
        Plan::shares_no_elements_with_column("TSPARMCD", "TSVAL").collect(Some(&batches), &budget),
        Err(EvaluationError::CapacityExceeded {
            resource: core_rs::CapacityResource::WorkingSet,
            ..
        })
    ));
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn large_utf8_columns_bind() {
    let schema = schema(&[
        ("TSPARMCD", DataType::LargeUtf8, true),
        ("TSVAL", DataType::Utf8, true),
    ]);
    let batches = vec![
        batch(
            schema.clone(),
            vec![
                ("TSPARMCD", large_utf8(&[Some("STUDYID"), None])),
                ("TSVAL", utf8(&[Some("STUDYID"), Some("USUBJID")])),
            ],
        ),
        batch(
            schema,
            vec![
                ("TSPARMCD", large_utf8(&[Some("AETERM")])),
                ("TSVAL", utf8(&[Some("AETERM")])),
            ],
        ),
    ];
    assert_eq!(
        tags_of(
            &Plan::is_not_ordered_subset_of_column("TSPARMCD", "TSVAL"),
            &batches
        ),
        ["pass"; 3]
    );
    assert_eq!(
        tags_of(
            &Plan::shares_no_elements_with("TSPARMCD", strings(&["AETERM"])),
            &batches
        ),
        ["pass"; 3]
    );
}

#[test]
fn schema_errors_even_on_empty_tables() {
    let batches = ts_batches(&[&[]], &[&[]]);
    // An absent column is not an error — collection succeeds and the
    // rows skip (empty here).
    Plan::not_contains_all("PARMCD", strings(&["EGBLIND"]))
        .collect(Some(&batches), &Budget::default())
        .unwrap();
    let typed = vec![batch(
        schema(&[("TSPARMCD", DataType::Int64, true)]),
        vec![("TSPARMCD", int64(&[]))],
    )];
    let wrong = Plan::shares_no_elements_with("TSPARMCD", strings(&["A"]))
        .collect(Some(&typed), &Budget::default());
    assert!(matches!(
        wrong,
        Err(EvaluationError::UnsupportedType { .. })
    ));
    let right_wrong = vec![batch(
        schema(&[
            ("TSPARMCD", DataType::Utf8, true),
            ("TSVAL", DataType::Int64, true),
        ]),
        vec![("TSPARMCD", utf8(&[])), ("TSVAL", int64(&[]))],
    )];
    let wrong = Plan::is_not_ordered_subset_of_column("TSPARMCD", "TSVAL")
        .collect(Some(&right_wrong), &Budget::default());
    assert!(matches!(
        wrong,
        Err(EvaluationError::UnsupportedType { .. })
    ));
}

#[test]
fn working_budget_covers_the_index() {
    let batches = ts_required_in_later_batch();
    let plan = Plan::not_contains_all("TSPARMCD", strings(&["EGBLIND"]));
    let budget = Budget::new(Some(1), None);
    assert!(matches!(
        plan.collect(Some(&batches), &budget),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn yaml_leaf_in_composed_rule() {
    let yaml = rule(
        "  all:\n\
         \x20   - name: --VAL\n\
         \x20     operator: starts_with\n\
         \x20     value: QT Studies\n\
         \x20     value_is_literal: true\n\
         \x20   - name: --PARMCD\n\
         \x20     operator: not_contains_all\n\
         \x20     value: [EGBLIND]\n",
    );
    // `all` findings are the rows where every leaf holds: the
    // missing EGBLIND flags every row and `starts_with` flags only
    // the "QT Studies" row — the intersection is row 1 only.
    let missing = ts_batches(
        &[&[Some("CTAUG")], &[Some("OTHER")]],
        &[&[Some("QT Studies")], &[Some("Other")]],
    );
    let direct = Plan::all([
        Plan::starts_with("TSVAL", "QT Studies"),
        Plan::not_contains_all("TSPARMCD", strings(&["EGBLIND"])),
    ]);
    assert_eq!(tags_of(&direct, &missing), ["fail", "pass"]);
    let report = eval_ts(&yaml, &missing);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(finding_rows(&report), [1]);

    // The required value arrives in a later batch: the set check
    // passes everywhere even though starts_with flags the first row.
    let later = ts_batches(
        &[&[Some("CTAUG")], &[Some("EGBLIND")]],
        &[&[Some("QT Studies")], &[Some("x")]],
    );
    let report = eval_ts(&yaml, &later);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert_eq!(finding_rows(&report), Vec::<usize>::new());
}

#[test]
fn built_rule_matches_yaml() {
    let yaml = rule(
        "  all:\n\
         \x20   - name: --VAL\n\
         \x20     operator: starts_with\n\
         \x20     value: QT Studies\n\
         \x20     value_is_literal: true\n\
         \x20   - name: --PARMCD\n\
         \x20     operator: not_contains_all\n\
         \x20     value: [EGBLIND]\n",
    );
    let built = Rule::record_data(
        Plan::all([
            Plan::starts_with("--VAL", "QT Studies"),
            Plan::not_contains_all("--PARMCD", strings(&["EGBLIND"])),
        ]),
        "value mismatch",
        Sensitivity::Record,
    );
    let batches = ts_batches(
        &[&[Some("CTAUG")], &[Some("EGBLIND")]],
        &[&[Some("QT Studies")], &[Some("Other")]],
    );
    let yaml_report = eval_ts(&yaml, &batches);
    let submission = built
        .evaluate_on_submission(
            &[core_rs::DatasetEntry::new("ts.xpt")
                .with_domain("TS")
                .with_class("TRIAL DESIGN")],
            &Budget::default(),
            |_| Ok::<_, String>(Some(batches.clone())),
        )
        .unwrap();
    let built_report = &submission.reports()[0];
    assert_eq!(built_report.status(), yaml_report.status());
    assert_eq!(built_report.outcome(), yaml_report.outcome());
    assert_eq!(
        built_report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        yaml_report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>()
    );
}

/// A `Rule::evaluate_*` loader that must never run — a rejected
/// definition reports before any table access.
fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("a rejected definition never loads a table")
}

#[test]
fn empty_list_in_built_rule_is_a_definition_error() {
    let built = Rule::record_data(
        Plan::all([Plan::not_contains_all("TSPARMCD", Vec::<String>::new())]),
        "value mismatch",
        Sensitivity::Record,
    );
    let submission = built
        .evaluate_on_submission(
            &[core_rs::DatasetEntry::new("ts.xpt").with_domain("TS")],
            &Budget::default(),
            never,
        )
        .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Error);
    let diagnostic = submission
        .diagnostic()
        .expect("empty fixed list carries a definition diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0].value"));
}

#[test]
fn unsupported_and_malformed_operands_reject_before_loading() {
    // An undefined `$id` in `not_contains_all` is a hard definition
    // error at the operand. The two column-operand forms also reject
    // the undefined scalar at `.value` before any table access.
    for (check, status, path) in [
        (
            "  all:\n    - name: TSPARMCD\n      operator: not_contains_all\n      \
             value: $missing\n",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "  all:\n    - name: TSPARMCD\n      operator: shares_no_elements_with\n      \
             value: $missing\n",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "  all:\n    - name: TSPARMCD\n      operator: is_not_ordered_subset_of\n      \
             value: $missing\n",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
    ] {
        let report = evaluate_yaml_loader(
            &rule(check),
            "ts.xpt",
            Some("TS"),
            Some("TRIAL DESIGN"),
            &Budget::default(),
            panic_batches,
        )
        .unwrap();
        assert_eq!(report.status(), status, "{check}");
        let diagnostic = report.diagnostic().expect("operand diagnostic");
        assert_eq!(diagnostic.code, "invalid_definition", "{check}");
        assert_eq!(diagnostic.path.as_deref(), Some(path), "{check}");
    }
    // A scalar under `value_is_literal` is malformed — the adopted
    // operand is a list or a column name.
    let report = evaluate_yaml_loader(
        &rule(
            "  all:\n    - name: TSPARMCD\n      operator: shares_no_elements_with\n      \
             value: LIT\n      value_is_literal: true\n",
        ),
        "ts.xpt",
        Some("TS"),
        Some("TRIAL DESIGN"),
        &Budget::default(),
        panic_batches,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().expect("literal scalar diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0].value"));
}

#[test]
fn yaml_column_operand() {
    let yaml = rule(
        "  all:\n    - name: TSPARMCD\n      operator: is_not_ordered_subset_of\n      \
         value: TSVAL\n",
    );
    let batches = vec![
        batch(
            schema2(),
            vec![
                ("TSPARMCD", utf8(&[Some("STUDYID"), Some("AETERM")])),
                ("TSVAL", utf8(&[Some("STUDYID"), Some("USUBJID")])),
            ],
        ),
        batch(
            schema2(),
            vec![
                ("TSPARMCD", utf8(&[Some("")])),
                ("TSVAL", utf8(&[Some("AETERM")])),
            ],
        ),
    ];
    let report = eval_ts(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

//! The positive-complement whole-table operators: `contains_all`,
//! `is_ordered_subset_of`, `shares_at_least_one_element_with`,
//! `shares_exactly_one_element_with` decide one verdict over every
//! batch, and `is_unique_set`, `is_unique_relationship`,
//! `has_different_values` mirror their negative counterparts row by
//! row.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{Budget, CheckOutcome, ExecutionStatus, Plan, Rule, Sensitivity};

fn schema2() -> std::sync::Arc<arrow_schema::Schema> {
    schema(&[
        ("TSPARMCD", DataType::Utf8, true),
        ("TSVAL", DataType::Utf8, true),
    ])
}

fn tags_of(plan: &Plan, batches: &[RecordBatch]) -> Vec<String> {
    tags(&plan.collect(Some(batches), &Budget::default()).unwrap())
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn rule(check: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE40\n  Version: \"1\"\n  Status: Draft\n\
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

// ---------------------------------------------------------------------------
// contains_all
// ---------------------------------------------------------------------------

/// The exact complement of `not_contains_all`: full coverage fails
/// every row, partial coverage passes — including the duplicate and
/// empty-string required elements that can never match.
#[test]
fn contains_all_complement() {
    let batches = ts_batches(
        &[&[Some("CTAUG"), None, Some("")], &[], &[Some("EGBLIND")]],
        &[&[Some("x"), Some("x"), Some("x")], &[], &[Some("x")]],
    );
    for (required, expected) in [
        (vec!["EGBLIND"], ["fail"; 4]),
        (vec!["CTAUG", "EGBLIND"], ["fail"; 4]),
        (vec!["CTAUG", "MISSING"], ["pass"; 4]),
        (vec!["EGBLIND", "EGBLIND"], ["pass"; 4]),
        (vec![""], ["pass"; 4]),
        (vec!["egblind"], ["pass"; 4]),
    ] {
        let plan = Plan::contains_all("TSPARMCD", strings(&required));
        assert_eq!(tags_of(&plan, &batches), expected, "required {required:?}");
    }
    // An empty required list is trivially covered — every row fails.
    let plan = Plan::contains_all("TSPARMCD", Vec::<String>::new());
    assert_eq!(tags_of(&plan, &batches), ["fail"; 4]);

    let yaml = rule(
        "  all:\n    - name: --PARMCD\n      operator: contains_all\n      value: [EGBLIND]\n",
    );
    let report = eval_ts(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(finding_rows(&report), [1, 2, 3, 4]);
}

// ---------------------------------------------------------------------------
// shares_at_least_one_element_with / shares_exactly_one_element_with
// ---------------------------------------------------------------------------

/// Intersection polarity: any shared element fails the positive leaf,
/// and exactly one distinct shared element fails the exact form —
/// repeated occurrences of one shared member still count once.
#[test]
fn shares_complements_fixed_list() {
    let batches = ts_batches(
        &[&[Some("AEENDTC"), Some("AEENDTC"), None, Some("")]],
        &[&[Some("x"); 4]],
    );
    assert_eq!(
        tags_of(
            &Plan::shares_at_least_one_element_with("TSPARMCD", strings(&["AEENDTC"])),
            &batches
        ),
        ["fail"; 4]
    );
    assert_eq!(
        tags_of(
            &Plan::shares_at_least_one_element_with("TSPARMCD", strings(&["OTHER"])),
            &batches
        ),
        ["pass"; 4]
    );
    // The same shared member twice is still exactly one distinct
    // element.
    assert_eq!(
        tags_of(
            &Plan::shares_exactly_one_element_with("TSPARMCD", strings(&["AEENDTC", "Q"])),
            &batches
        ),
        ["fail"; 4]
    );
    assert_eq!(
        tags_of(
            &Plan::shares_exactly_one_element_with("TSPARMCD", strings(&["AEENDTC"])),
            &batches
        ),
        ["fail"; 4]
    );
    // Zero shared elements pass.
    assert_eq!(
        tags_of(
            &Plan::shares_exactly_one_element_with("TSPARMCD", strings(&["Q"])),
            &batches
        ),
        ["pass"; 4]
    );
    // Two distinct shared members pass.
    let batches = ts_batches(&[&[Some("AEENDTC"), Some("VISIT")]], &[&[Some("x"); 2]]);
    assert_eq!(
        tags_of(
            &Plan::shares_exactly_one_element_with("TSPARMCD", strings(&["AEENDTC", "VISIT"])),
            &batches
        ),
        ["pass"; 2]
    );
    assert_eq!(
        tags_of(
            &Plan::shares_at_least_one_element_with("TSPARMCD", strings(&["AEENDTC", "VISIT"])),
            &batches
        ),
        ["fail"; 2]
    );
}

/// Column operands: the shared element may sit in a later batch —
/// the whole-table verdict still lands everywhere.
#[test]
fn shares_complements_column_operand() {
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
            &Plan::shares_at_least_one_element_with_column("TSPARMCD", "TSVAL"),
            &batches
        ),
        ["fail"; 3]
    );
    assert_eq!(
        tags_of(
            &Plan::shares_exactly_one_element_with_column("TSPARMCD", "TSVAL"),
            &batches
        ),
        ["fail"; 3]
    );
    // Both AEENDTC and AESTDTC shared: exactly-one passes.
    let batches = vec![batch(
        schema2(),
        vec![
            ("TSPARMCD", utf8(&[Some("AEENDTC"), Some("AESTDTC")])),
            ("TSVAL", utf8(&[Some("AEENDTC"), Some("AESTDTC")])),
        ],
    )];
    assert_eq!(
        tags_of(
            &Plan::shares_exactly_one_element_with_column("TSPARMCD", "TSVAL"),
            &batches
        ),
        ["pass"; 2]
    );
}

/// YAML decode of the pair inside a composed rule.
#[test]
fn yaml_shares_complements() {
    let yaml = rule(
        "  all:\n    - name: --PARMCD\n      operator: shares_at_least_one_element_with\n      value: [EGBLIND]\n",
    );
    let batches = ts_batches(&[&[Some("EGBLIND")]], &[&[Some("x")]]);
    let report = eval_ts(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(finding_rows(&report), [1]);

    let yaml = rule(
        "  all:\n    - name: --PARMCD\n      operator: shares_exactly_one_element_with\n      value: [EGBLIND, OTHER]\n",
    );
    let report = eval_ts(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(finding_rows(&report), [1]);
}

// ---------------------------------------------------------------------------
// is_ordered_subset_of
// ---------------------------------------------------------------------------

/// The complement of `is_not_ordered_subset_of`: an ordered
/// subsequence fails — including the empty left set — while a break
/// in order or a missing member passes.
#[test]
fn is_ordered_subset_of_complement() {
    let right = strings(&["STUDYID", "USUBJID", "AETERM"]);
    let ordered = vec![batch(
        schema2(),
        vec![
            ("TSPARMCD", utf8(&[Some("STUDYID"), None, Some("AETERM")])),
            ("TSVAL", utf8(&[Some("x"); 3])),
        ],
    )];
    assert_eq!(
        tags_of(
            &Plan::is_ordered_subset_of("TSPARMCD", right.clone()),
            &ordered
        ),
        ["fail"; 3]
    );
    assert_eq!(
        tags_of(
            &Plan::is_not_ordered_subset_of("TSPARMCD", right.clone()),
            &ordered
        ),
        ["pass"; 3]
    );
    // Reversed input order cannot advance: the positive leaf passes.
    let reversed = vec![batch(
        schema2(),
        vec![
            ("TSPARMCD", utf8(&[Some("AETERM"), Some("STUDYID")])),
            ("TSVAL", utf8(&[Some("x"); 2])),
        ],
    )];
    assert_eq!(
        tags_of(
            &Plan::is_ordered_subset_of("TSPARMCD", right.clone()),
            &reversed
        ),
        ["pass"; 2]
    );
    // An empty left set is an ordered subset — fails everywhere.
    let empty_left = vec![batch(
        schema2(),
        vec![
            ("TSPARMCD", utf8(&[None, Some("")])),
            ("TSVAL", utf8(&[Some("x"); 2])),
        ],
    )];
    assert_eq!(
        tags_of(&Plan::is_ordered_subset_of("TSPARMCD", right), &empty_left),
        ["fail"; 2]
    );
    // Column operand form.
    assert_eq!(
        tags_of(
            &Plan::is_ordered_subset_of_column("TSPARMCD", "TSVAL"),
            &ordered
        ),
        ["pass"; 3]
    );

    let yaml = rule(
        "  all:\n    - name: TSPARMCD\n      operator: is_ordered_subset_of\n      value: [STUDYID, USUBJID, AETERM]\n",
    );
    let report = eval_ts(&yaml, &ordered);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(finding_rows(&report), [1, 2, 3]);
}

// ---------------------------------------------------------------------------
// is_unique_set / is_unique_relationship / has_different_values
// ---------------------------------------------------------------------------

/// `is_unique_set` fails exactly the singleton rows `is_not_unique_set`
/// passes, across batches and with the same null/`""` folding.
#[test]
fn is_unique_set_complement() {
    let pairs = schema(&[("A", DataType::Utf8, true), ("B", DataType::Utf8, true)]);
    let batches = vec![
        batch(
            pairs.clone(),
            vec![
                ("A", utf8(&[Some("x"), Some("y")])),
                ("B", utf8(&[Some("1"), Some("1")])),
            ],
        ),
        batch(
            pairs,
            vec![
                ("A", utf8(&[Some("x"), None])),
                ("B", utf8(&[Some("1"), None])),
            ],
        ),
    ];
    // (x,1) repeats across the batches: rows 0 and 2 pass; the
    // singletons fail.
    assert_eq!(
        tags_of(&Plan::is_unique_set("A", vec!["B".to_string()]), &batches),
        ["pass", "fail", "pass", "fail"]
    );
    assert_eq!(
        tags_of(
            &Plan::is_not_unique_set("A", vec!["B".to_string()]),
            &batches
        ),
        ["fail", "pass", "fail", "pass"]
    );

    let yaml = rule("  all:\n    - name: A\n      operator: is_unique_set\n      value: B\n");
    let report = evaluate_yaml(&yaml, "ds", &batches, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|f| f.origin().global_row)
            .collect::<Vec<_>>(),
        [1, 3]
    );
}

/// `is_unique_relationship` fails the conflict-free rows
/// `is_not_unique_relationship` passes — a table with any broken
/// pairing still flags every uninvolved row.
#[test]
fn is_unique_relationship_complement() {
    let pairs = schema(&[("A", DataType::Utf8, true), ("B", DataType::Utf8, true)]);
    let batches = vec![batch(
        pairs,
        vec![
            ("A", utf8(&[Some("x"), Some("x"), Some("y"), Some("y")])),
            ("B", utf8(&[Some("1"), Some("2"), Some("3"), Some("3")])),
        ],
    )];
    // x pairs with both 1 and 2: rows 0 and 1 conflict and pass;
    // rows 2 and 3 share one consistent (y, 3) pair and fail.
    assert_eq!(
        tags_of(
            &Plan::is_unique_relationship("A", vec!["B".to_string()]).unwrap(),
            &batches
        ),
        ["pass", "pass", "fail", "fail"]
    );
    assert_eq!(
        tags_of(
            &Plan::is_not_unique_relationship("A", vec!["B".to_string()]).unwrap(),
            &batches
        ),
        ["fail", "fail", "pass", "pass"]
    );
    assert!(Plan::is_unique_relationship("A", vec![]).is_err());

    let yaml =
        rule("  all:\n    - name: A\n      operator: is_unique_relationship\n      value: B\n");
    let report = evaluate_yaml(&yaml, "ds", &batches, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|f| f.origin().global_row)
            .collect::<Vec<_>>(),
        [2, 3]
    );
}

/// `has_different_values` inverts the constant verdict of
/// `has_same_values`: two distinct values fail; uniform, one-row,
/// and zero-row tables pass.
#[test]
fn has_different_values_complement() {
    let column = |values: &[Option<&str>]| {
        vec![batch(
            schema(&[("A", DataType::Utf8, true)]),
            vec![("A", utf8(values))],
        )]
    };
    let mixed = column(&[Some("a"), Some("b"), None]);
    assert_eq!(
        tags_of(&Plan::has_different_values("A"), &mixed),
        ["fail"; 3]
    );
    assert_eq!(tags_of(&Plan::has_same_values("A"), &mixed), ["pass"; 3]);

    let uniform = column(&[Some("a"), Some("a"), Some("a")]);
    assert_eq!(
        tags_of(&Plan::has_different_values("A"), &uniform),
        ["pass"; 3]
    );
    assert_eq!(tags_of(&Plan::has_same_values("A"), &uniform), ["fail"; 3]);

    let single = column(&[Some("a")]);
    assert_eq!(
        tags_of(&Plan::has_different_values("A"), &single),
        ["pass"; 1]
    );

    let empty = column(&[]);
    assert_eq!(
        Plan::has_different_values("A")
            .collect(Some(&empty), &Budget::default())
            .is_ok(),
        true
    );

    let yaml = rule("  all:\n    - name: A\n      operator: has_different_values\n");
    let report = evaluate_yaml(&yaml, "ds", &mixed, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
}

/// Boolean composition and a code-built rule over the new leaves:
/// `any` fails when either whole-table verdict fails.
#[test]
fn composition_and_built_rule() {
    let batches = ts_batches(
        &[&[Some("CTAUG")], &[Some("EGBLIND")]],
        &[&[Some("QT Studies")], &[Some("x")]],
    );
    let any = Plan::any([
        Plan::contains_all("TSPARMCD", strings(&["EGBLIND"])),
        Plan::shares_at_least_one_element_with("TSPARMCD", strings(&["MISSING"])),
    ]);
    assert_eq!(tags_of(&any, &batches), ["fail"; 2]);

    let not = Plan::not(Plan::contains_all("TSPARMCD", strings(&["EGBLIND"])));
    assert_eq!(tags_of(&not, &batches), ["pass"; 2]);

    let built = Rule::record_data(
        Plan::all([
            Plan::starts_with("--VAL", "QT Studies"),
            Plan::contains_all("--PARMCD", strings(&["EGBLIND"])),
        ]),
        "value mismatch",
        Sensitivity::Record,
    );
    let submission = built
        .evaluate_on_submission(
            &[core_rs::DatasetEntry::new("ts.xpt")
                .with_domain("TS")
                .with_class("TRIAL DESIGN")],
            &Budget::default(),
            |_| Ok::<_, String>(Some(batches.clone())),
        )
        .unwrap();
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // Both leaves fail row 0: coverage is complete and the value
    // starts with the prefix.
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [0]
    );
}

/// A working-set cap rejects the column-operand index for the new
/// sharing operators and rolls back cleanly.
#[test]
fn shares_complement_budget_rollback() {
    let unique: Vec<String> = (0..4096).map(|index| format!("V{index:04}")).collect();
    let right: Vec<Option<&str>> = unique.iter().map(|value| Some(value.as_str())).collect();
    let left = vec![Some("A"); 4096];
    let batches = vec![batch(
        schema2(),
        vec![("TSPARMCD", utf8(&left)), ("TSVAL", utf8(&right))],
    )];
    let budget = Budget::new(Some(4 * 1024), None);
    assert!(
        Plan::shares_at_least_one_element_with_column("TSPARMCD", "TSVAL")
            .collect(Some(&batches), &budget)
            .is_err()
    );
    assert_eq!(budget.usage(), (0, 0));
}

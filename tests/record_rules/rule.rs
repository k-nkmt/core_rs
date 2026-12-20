//! Public `evaluate_rule` acceptance tests: YAML definition loading,
//! scope selection, Record findings, and failure classification.

use crate::common::*;
use arrow_array::{BooleanArray, RecordBatch};
use arrow_schema::{DataType, Field, Schema};
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, ExecutionStatus, OutputValue, Plan, ReferenceData,
    RowOrigin, Rule, Scope, Sensitivity,
};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// YAML builders
// ---------------------------------------------------------------------------

/// A complete rule in the adopted subset; `check` and `scope` are raw
/// YAML fragments inserted at a fixed indentation.
fn rule(check: &str, scope: &str, extra_outcome: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE01\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         {scope}\n\
         Outcome:\n  Message: value mismatch\n{extra_outcome}\
         Check:\n{check}"
    )
}

/// The default scope adopted by the subset.
fn scope_all() -> String {
    "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n".to_string()
}

/// A single comparison leaf under a root `all` group.
fn leaf_check(leaf_body: &str) -> String {
    format!("  all:\n{leaf_body}")
}

fn leaf(name: &str, operator: &str, value: &str) -> String {
    format!("    - name: {name}\n      operator: {operator}\n      value: {value}")
}

fn literal_rule(name: &str, value: &str) -> String {
    rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf(name, "equal_to", value)
        )),
        &scope_all(),
        "",
    )
}

fn reference_rule(name: &str, value: &str) -> String {
    rule(
        &leaf_check(&leaf(name, "equal_to", value)),
        &scope_all(),
        "",
    )
}

fn output_vars(names: &[&str]) -> String {
    format!(
        "  Output Variables: [{}]\n",
        names
            .iter()
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn eval(yaml: &str, batches: &[RecordBatch]) -> TestReport {
    evaluate_yaml(yaml, "ds-test", batches, None, None, &Budget::default())
}

// ---------------------------------------------------------------------------
// Findings and provenance
// ---------------------------------------------------------------------------

/// `[row0], [], [row1, row2]` batch layout: `equal_to` fires where the
/// value matches, so rows 0 and 1 keep their physical origins; the
/// empty batch still counts for ordinals.
#[test]
fn literal_findings_keep_origins_across_batches() {
    let schema = schema(&[("IDVAR", DataType::Utf8, true)]);
    let batches = vec![
        batch(schema.clone(), vec![("IDVAR", utf8(&[Some("VISIT")]))]),
        RecordBatch::new_empty(schema.clone()),
        batch(
            schema.clone(),
            vec![("IDVAR", utf8(&[Some("VISIT"), Some("NOPE")]))],
        ),
    ];
    let report = eval(&literal_rule("IDVAR", "VISIT"), &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.dataset_id(), "ds-test");
    assert_eq!(report.rule_id(), Some("TESTRULE01"));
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
        ]
    );
    assert!(report.record_findings().iter().all(|f| {
        f.message() == "value mismatch" && f.dataset_id() == "ds-test" && f.values().is_empty()
    }));
}

/// A string `value` without `value_is_literal` is a column reference;
/// the same comparison path as the literal case.
#[test]
fn omitted_flag_resolves_column_reference() {
    let schema = schema(&[
        ("IDVAR", DataType::Utf8, true),
        ("VISIT", DataType::Utf8, true),
    ]);
    let batches = vec![
        batch(
            schema.clone(),
            vec![
                ("IDVAR", utf8(&[Some("SCREENING")])),
                ("VISIT", utf8(&[Some("VISIT")])),
            ],
        ),
        RecordBatch::new_empty(schema.clone()),
        batch(
            schema,
            vec![
                ("IDVAR", utf8(&[Some("VISIT"), Some("VISIT")])),
                ("VISIT", utf8(&[Some("VISIT"), Some("OTHER")])),
            ],
        ),
    ];
    let report = eval(&reference_rule("IDVAR", "VISIT"), &batches);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    // Row 1 (VISIT == VISIT) fires; rows 0 and 2 differ.
    let origins: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row)
        .collect();
    assert_eq!(origins, [1]);
}

/// An unknown reference stays a column reference and reports
/// `incomplete`; it never silently becomes a literal.
#[test]
fn unknown_reference_column_is_incomplete() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("NOPE")]))],
    );
    let report = eval(&reference_rule("IDVAR", "NOPE"), &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
}

/// Typed output values: empty string stays `Text("")`, null stays
/// `Null`; `Int64` projects as a number; order follows `Output
/// Variables` order, not schema order.
#[test]
fn output_values_are_typed_and_ordered() {
    let schema = schema(&[
        ("NUM", DataType::Int64, true),
        ("IDVAR", DataType::Utf8, true),
    ]);
    let batches = table(
        schema,
        vec![
            ("NUM", int64(&[Some(7), None])),
            ("IDVAR", utf8(&[Some(""), None])),
        ],
    );
    // `not_equal_to` literal Int64 9: both rows fire (7 != 9, and
    // null with one side present fires too).
    let yaml = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("NUM", "not_equal_to", "9")
        )),
        &scope_all(),
        &output_vars(&["IDVAR", "NUM"]),
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.record_findings().len(), 2);
    let first = &report.record_findings()[0];
    assert_eq!(first.values().len(), 2);
    assert_eq!(first.values()[0].name(), "IDVAR");
    assert_eq!(first.values()[0].value(), &OutputValue::Text(String::new()));
    assert_eq!(first.values()[1].name(), "NUM");
    assert_eq!(first.values()[1].value(), &OutputValue::Int64(7));
    let second = &report.record_findings()[1];
    assert_eq!(second.values()[0].value(), &OutputValue::Null);
    assert_eq!(second.values()[1].value(), &OutputValue::Null);
}

/// Signed YAML integers bind as `Int64` literals, including zero,
/// negatives, and `i64` boundaries — no flag needed.
#[test]
fn integer_literals_cover_i64_range() {
    for (literal, values, expected_fails) in [
        // `equal_to` fires where the cell equals the literal; null
        // and mismatching cells pass.
        ("0", vec![Some(0), Some(1), None], vec![0]),
        ("-1", vec![Some(-1), Some(0)], vec![0]),
        (
            "9223372036854775807",
            vec![Some(i64::MAX), Some(i64::MIN)],
            vec![0],
        ),
        (
            "-9223372036854775808",
            vec![Some(i64::MIN), Some(0)],
            vec![0],
        ),
        ("0x10", vec![Some(16), Some(15)], vec![0]),
        ("0o17", vec![Some(15), Some(7)], vec![0]),
    ] {
        let batches = table(
            schema(&[("NUM", DataType::Int64, true)]),
            vec![("NUM", int64(&values))],
        );
        let report = eval(&reference_rule("NUM", literal), &batches);
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{literal}");
        let fails: Vec<usize> = report
            .record_findings()
            .iter()
            .map(|f| f.origin().global_row)
            .collect();
        assert_eq!(fails, expected_fails, "{literal}");
    }
}

/// Dotted text like `ABC.1` or a bare `.` is a YAML string, not a
/// float — it binds as fixed text under `value_is_literal`. Genuine
/// float spellings are numeric operands, so a text column is
/// type-incompatible rather than a definition error.
#[test]
fn dotted_text_operands_are_strings() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("AB.1"), Some("ABC.1")]))],
    );
    // Plain and quoted `ABC.1` resolve identically: one text match on
    // row 1, with `AB.1` on row 0 as a distractor.
    for value in ["ABC.1", "\"ABC.1\""] {
        let report = eval(&literal_rule("IDVAR", value), &batches);
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "value: {value}"
        );
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        let fails: Vec<usize> = report
            .record_findings()
            .iter()
            .map(|f| f.origin().global_row)
            .collect();
        assert_eq!(fails, [1], "value: {value}");
    }

    // A bare `.` is text too; no row matches it.
    let report = eval(&literal_rule("IDVAR", "."), &batches);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // Genuine float spellings bind numerically; against this text
    // column the comparison is an execution-time incompatibility.
    for value in ["3.", ".5", "-2.0e+3"] {
        assert_eq!(
            statuses(&literal_rule("IDVAR", value)),
            ExecutionStatus::Incomplete,
            "value: {value}"
        );
    }
}

#[test]
fn all_rows_passing_gives_pass() {
    // No row equals the literal, so the check never fires.
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("NOPE"), Some("OTHER")]))],
    );
    let report = eval(&literal_rule("IDVAR", "VISIT"), &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
    assert!(report.diagnostic().is_none());
}

/// Zero rows still apply definition/schema checks; with valid input
/// the outcome is `skip` with a distinct diagnostic.
#[test]
fn zero_rows_skip_but_still_validate() {
    let table_schema = schema(&[
        ("IDVAR", DataType::Utf8, true),
        ("VISIT", DataType::Utf8, true),
    ]);
    let batches = vec![RecordBatch::new_empty(table_schema.clone())];
    let report = eval(&reference_rule("IDVAR", "VISIT"), &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.diagnostic().unwrap().message.contains("no rows"));

    // A declared type the comparison cannot use is caught even with
    // no rows to scan.
    let bad = vec![RecordBatch::new_empty(schema(&[(
        "IDVAR",
        DataType::Float64,
        true,
    )]))];
    let yaml = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "x")
        )),
        &scope_all(),
        "",
    );
    let report = eval(&yaml, &bad);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);

    // A missing output column binds only to materialize a finding:
    // with no rows there is nothing to report and the scan skips.
    let yaml = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "x")
        )),
        &scope_all(),
        &output_vars(&["MISSING"]),
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    // A missing Check column is an ordinary absent-column read: the
    // rows skip and the deferred output never materializes.
    let check_missing = eval(&yaml.replace("name: IDVAR", "name: ABSENT"), &batches);
    assert_eq!(check_missing.status(), ExecutionStatus::Succeeded);
    assert_eq!(check_missing.outcome(), Some(CheckOutcome::Skip));
    assert!(check_missing.record_findings().is_empty());
}

/// A missing output column is schema evidence rather than a cell:
/// once the Check materializes a finding, the output reports the
/// shared `Not in dataset` sentinel even without a presence guard.
#[test]
fn missing_record_output_projects_the_absent_column_sentinel() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("x")]))],
    );
    let yaml = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "x")
        )),
        &scope_all(),
        &output_vars(&["MISSING"]),
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        report.record_findings()[0].values()[0].value(),
        &OutputValue::Text("Not in dataset".to_string())
    );
}

/// A Boolean column is not a record output on a raw table — the
/// dedicated metadata projections bind their own Boolean columns
/// without widening the shared resolver.
#[test]
fn boolean_output_on_record_data_rejects() {
    let batches = table(
        schema(&[
            ("IDVAR", DataType::Utf8, true),
            ("FLAG", DataType::Boolean, true),
        ]),
        vec![
            ("IDVAR", utf8(&[Some("x")])),
            ("FLAG", Arc::new(BooleanArray::from(vec![Some(true)]))),
        ],
    );
    let yaml = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "x")
        )),
        &scope_all(),
        &output_vars(&["FLAG"]),
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_output");
}

/// A column a sibling presence leaf makes unreachable never binds:
/// `all` + `exists` and `any` + `not_exists` suppress a consumer's
/// missing columns, while missing columns outside the guard still
/// report their own binding errors.
#[test]
fn missing_columns_only_bind_when_reachable_through_the_presence_guard() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("x")]))],
    );

    // `all` with `exists`: the missing `OPT` in the set check is
    // unreachable, so the rule passes — the guard applies even when
    // the `exists` leaf follows the consumer.
    let yaml = rule(
        "  all:\n    - name: OPT\n      operator: is_not_unique_set\n      value: [IDVAR]\n    - name: OPT\n      operator: exists\n",
        &scope_all(),
        &output_vars(&["IDVAR"]),
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // A missing dependency outside the guard is an ordinary
    // absent-column read: the rows skip rather than erroring.
    let report = eval(
        &yaml.replace("value: [IDVAR]", "value: [MISSING]"),
        &batches,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    // `any` with `not_exists`: the suppressed comparison reduces to
    // a constant failure, so the row reports a finding.
    let yaml = rule(
        "  any:\n    - name: OPT\n      operator: not_equal_to\n      value: x\n      value_is_literal: true\n    - name: OPT\n      operator: not_exists\n",
        &scope_all(),
        &output_vars(&["IDVAR"]),
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings()[0].origin().global_row, 0);

    // The code-built equivalent binds the same constant failure.
    let plan = Plan::any([
        Plan::not_equal_to(Column::Name("OPT".into()), scalar_utf8(Some("x"))),
        Plan::not_exists("OPT"),
    ]);
    let outcome = plan
        .collect_with_references(Some(&batches), &ReferenceData::new(), &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["fail"]);

    // Typed Float32 and Decimal128 scalar operands survive the same
    // presence-guard rewrite through the code-built rule adapter.
    for scalar in [scalar_float32(Some(0.0)), scalar_decimal128(Some(0), 2, 1)] {
        let plan = Plan::any([
            Plan::not_equal_to(Column::Name("OPT".into()), scalar),
            Plan::not_exists("OPT"),
        ]);
        let rule = Rule::record_data(plan, "value mismatch", Sensitivity::Record).with_scope(
            Scope::default()
                .with_classes_include(vec!["ALL".to_string()])
                .with_domains_include(vec!["ALL".to_string()]),
        );
        let submission = rule
            .evaluate_on_submission(
                &[DatasetEntry::new("ds-test")],
                &Budget::default(),
                |_| -> Result<Option<Vec<RecordBatch>>, String> { Ok(Some(batches.clone())) },
            )
            .unwrap();
        let report = select(submission, "ds-test");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        assert_eq!(report.record_findings()[0].origin().global_row, 0);
    }
}

// ---------------------------------------------------------------------------
// Scope
// ---------------------------------------------------------------------------

#[test]
fn scope_selection_before_data_access() {
    // An exact domain that does not match skips before Arrow access:
    // the deliberately inconsistent table is never inspected.
    let schema_a = schema(&[("IDVAR", DataType::Utf8, true)]);
    let schema_b = schema(&[("OTHER", DataType::Utf8, true)]);
    let bad_table = vec![
        batch(schema_a, vec![("IDVAR", utf8(&[Some("X")]))]),
        batch(schema_b, vec![("OTHER", utf8(&[Some("Y")]))]),
    ];
    let yaml = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "VISIT")
        )),
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [DM]\n",
        "",
    );
    let report = evaluate_yaml(&yaml, "ds-test", &bad_table, "AE", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());

    // Matching domain runs normally (no row fires the check here).
    let good = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("OTHER")]))],
    );
    let report = evaluate_yaml(&yaml, "ds-test", &good, "DM", None, &Budget::default());
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // A selected domain with no supplied domain attribute never
    // matches — a definite exclusion, decided before any data access
    // just like the mismatch.
    let report = evaluate_yaml(&yaml, "ds-test", &good, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
}

/// Scope selector validation: exact enum names, alternative choices,
/// and malformed selections.
#[test]
fn scope_selector_validation() {
    // `APRELSUB`, `POOLDEF`, and the `REL*` literals are exact names,
    // not patterns: they scope like any canonical domain.
    let literal_scope = |domain: &str| {
        rule(
            &leaf_check(&format!(
                "{}\n      value_is_literal: true",
                leaf("IDVAR", "equal_to", "X")
            )),
            &format!(
                "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [{domain}]\n"
            ),
            "",
        )
    };
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("OTHER")]))],
    );
    for domain in ["APRELSUB", "POOLDEF", "RELREC"] {
        let yaml = literal_scope(domain);
        let in_scope = evaluate_yaml(&yaml, "ds-test", &batches, domain, None, &Budget::default());
        assert_eq!(in_scope.status(), ExecutionStatus::Succeeded);
        assert_eq!(in_scope.outcome(), Some(CheckOutcome::Pass));
        let out_scope = evaluate_yaml(&yaml, "ds-test", &batches, "DM", None, &Budget::default());
        assert_eq!(out_scope.outcome(), Some(CheckOutcome::Skip));
    }

    // Exclude items follow the same name rules as Include: a bad name
    // is malformed; a valid Exclude admits everything but the named
    // domains — a missing attribute is simply nothing the exclusion
    // could match, so the evaluation proceeds.
    let bad_exclude = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Exclude: [ZZ1]\n",
        "",
    );
    assert_eq!(statuses(&bad_exclude), ExecutionStatus::Error);
    let good_exclude = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Exclude: [DM]\n",
        "",
    );
    assert_eq!(statuses(&good_exclude), ExecutionStatus::Succeeded);
    let report = evaluate_yaml(
        &good_exclude,
        "ds-test",
        &batches,
        "DM",
        None,
        &Budget::default(),
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    let report = evaluate_yaml(
        &good_exclude,
        "ds-test",
        &batches,
        "AE",
        None,
        &Budget::default(),
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // `SUPP--` selects the declared `Supplemental` kind — the
    // single-dataset path carries no kind, so the keyword simply
    // never matches and the dataset is out of scope.
    let pattern = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [SUPP--]\n",
        "",
    );
    assert_eq!(statuses(&pattern), ExecutionStatus::Succeeded);

    // `include_split_datasets` admits only the plain boolean. The
    // probe carries no kind — neither flag value excludes it.
    for (flag, expected) in [
        ("true", ExecutionStatus::Succeeded),
        ("false", ExecutionStatus::Succeeded),
        ("5", ExecutionStatus::Error),
        ("\"true\"", ExecutionStatus::Error),
    ] {
        let yaml = rule(
            &leaf_check(&format!(
                "{}\n      value_is_literal: true",
                leaf("IDVAR", "equal_to", "X")
            )),
            &format!(
                "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n    include_split_datasets: {flag}\n"
            ),
            "",
        );
        assert_eq!(statuses(&yaml), expected, "include_split_datasets: {flag}");
    }

    // An empty Scope is malformed even with an unrelated unsupported
    // root key present.
    let empty_scope = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        "Scope: {}\n",
        "",
    )
    .replace(
        "Rule Type: Record Data",
        "Rule Type: Record Data\nOperations:\n  - id: $max\n    operator: max",
    );
    assert_eq!(statuses(&empty_scope), ExecutionStatus::Error);

    // `Use Case` alone does not satisfy the pinned Scope choice.
    let only_use_case = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        "Scope:\n  Use Case: INDH\n",
        "",
    );
    assert_eq!(statuses(&only_use_case), ExecutionStatus::Error);

    // A non-string `Use Case` is malformed.
    let bad_use_case = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Use Case: 5\n",
        "",
    );
    assert_eq!(statuses(&bad_use_case), ExecutionStatus::Error);

    // `Data Structures` is adopted as a primary scope alternative;
    // `Entities` remains unsupported, not malformed.
    let data_structures = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        "Scope:\n  Data Structures:\n    Include: [ALL]\n",
        "",
    );
    assert_eq!(statuses(&data_structures), ExecutionStatus::Succeeded);
    let entities = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        "Scope:\n  Entities:\n    Include: [Dataset]\n",
        "",
    );
    assert_eq!(statuses(&entities), ExecutionStatus::Unsupported);

    // The pinned `oneOf` admits exactly one choice: Classes+Domains
    // counts as one, `Data Structures` and `Entities` as one each.
    for scope in [
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Data Structures:\n    Include: [ALL]\n",
        "Scope:\n  Data Structures:\n    Include: [ALL]\n  Entities:\n    Include: [Dataset]\n",
    ] {
        let yaml = rule(
            &leaf_check(&format!(
                "{}\n      value_is_literal: true",
                leaf("IDVAR", "equal_to", "X")
            )),
            scope,
            "",
        );
        assert_eq!(statuses(&yaml), ExecutionStatus::Error, "scope:\n{scope}");
    }
}

/// Malformed unsupported selectors are errors; well-formed ones
/// remain unsupported.
#[test]
fn unsupported_scope_selector_shape_validation() {
    let check = leaf_check(&format!(
        "{}\n      value_is_literal: true",
        leaf("IDVAR", "equal_to", "X")
    ));
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("X")]))],
    );
    let assert_error = |scope: &str, path: &str| {
        let report = eval(&rule(&check, scope, ""), &batches);
        assert_eq!(report.status(), ExecutionStatus::Error, "scope:\n{scope}");
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some(path),
            "scope:\n{scope}"
        );
    };

    for (scope, path) in [
        // An empty `Entities` mapping and an unknown key.
        ("Scope:\n  Entities: {}\n", "Scope.Entities"),
        (
            "Scope:\n  Entities:\n    Also: [Dataset]\n",
            "Scope.Entities.Also",
        ),
        // Lowercase start and consecutive capitals fail EntityName.
        (
            "Scope:\n  Entities:\n    Include: [dataset]\n",
            "Scope.Entities.Include[0]",
        ),
        (
            "Scope:\n  Entities:\n    Include: [TestDATA]\n",
            "Scope.Entities.Include[0]",
        ),
        // Entity lists must be nonempty.
        (
            "Scope:\n  Entities:\n    Include: []\n",
            "Scope.Entities.Include",
        ),
        // `Data Structures` requires at least one of Include/Exclude
        // and fixed enum items.
        ("Scope:\n  Data Structures: {}\n", "Scope.Data Structures"),
        (
            "Scope:\n  Data Structures:\n    Include: [NOPE]\n",
            "Scope.Data Structures.Include[0]",
        ),
        // A partial pair does not mask a malformed alternative.
        (
            "Scope:\n  Classes:\n    Include: [ALL]\n  Entities: {}\n",
            "Scope.Entities",
        ),
    ] {
        assert_error(scope, path);
    }
    for (adjunct, path) in [
        ("Datasets: {Include: 7}", "Scope.Datasets.Include"),
        ("Datasets: {Exclude: [ZZ1]}", "Scope.Datasets.Exclude[0]"),
        (
            "Subclasses: {Include: [FINDINGS]}",
            "Scope.Subclasses.Include[0]",
        ),
        ("Subclasses: {Other: []}", "Scope.Subclasses.Other"),
        (
            "Dataset or Domain or Item Group: {include_split_datasets: yes}",
            "Scope.Dataset or Domain or Item Group.include_split_datasets",
        ),
    ] {
        assert_error(&format!("{}  {adjunct}\n", scope_all()), path);
    }

    // `Entities` remains unsupported and admits both Include and Exclude.
    for scope in ["Scope:\n  Entities:\n    Include: [Dataset]\n    Exclude: [Other]\n"] {
        let yaml = rule(&check, scope, "");
        assert_eq!(
            statuses(&yaml),
            ExecutionStatus::Unsupported,
            "scope:\n{scope}"
        );
    }
    // An empty `Data Structures` list and a dangling `Classes`
    // fragment beside `Entities` are definition errors.
    for scope in [
        "Scope:\n  Data Structures:\n    Include: []\n",
        "Scope:\n  Classes:\n    Include: [ALL]\n  Entities:\n    Include: [Dataset]\n",
    ] {
        let yaml = rule(&check, scope, "");
        assert_eq!(statuses(&yaml), ExecutionStatus::Error, "scope:\n{scope}");
    }
    // The adopted adjunct selectors evaluate: the single-dataset
    // probe carries no matching metadata, so a named admission skips
    // while exclusions and empty-list-free shapes proceed.
    for adjunct in [
        "Datasets: {Include: [LB, SUPP--]}",
        "Subclasses: {Include: [TIME-TO-EVENT]}",
        "Dataset or Domain or Item Group: {Exclude: [RELREC], include_split_datasets: true}",
        "Dataset or Domain or Item Group: {include_split_datasets: false}",
    ] {
        let scope = format!("{}  {adjunct}\n", scope_all());
        assert_eq!(
            statuses(&rule(&check, &scope, "")),
            ExecutionStatus::Succeeded,
            "scope:\n{scope}"
        );
    }
    // An explicit empty adjunct list is a definition error.
    let scope = format!(
        "{}  Datasets: {{Include: [LB], Exclude: []}}\n",
        scope_all()
    );
    assert_eq!(statuses(&rule(&check, &scope, "")), ExecutionStatus::Error);
}

// ---------------------------------------------------------------------------
// Failure classification: error vs unsupported vs incomplete
// ---------------------------------------------------------------------------

fn statuses(yaml: &str) -> ExecutionStatus {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("X")]))],
    );
    eval(yaml, &batches).status()
}

#[test]
fn definition_error_matrix() {
    // --- malformed / shape violations: Error ---
    let unknown_root = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        &scope_all(),
        "",
    )
    .replace(
        "Description: a test rule",
        "Description: a test rule\nNonsense: 1",
    );
    assert_eq!(statuses(&unknown_root), ExecutionStatus::Error);

    // A bare leaf mapping under Check is rejected: the root must be
    // Boolean.
    let bare_leaf = rule(
        "  name: IDVAR\n  operator: equal_to\n  value: X\n",
        &scope_all(),
        "",
    );
    assert_eq!(statuses(&bare_leaf), ExecutionStatus::Error);

    let unknown_leaf_key = rule(
        &leaf_check(&format!(
            "{}\n      namez: IDVAR",
            leaf("IDVAR", "equal_to", "X")
        )),
        &scope_all(),
        "",
    );
    assert_eq!(statuses(&unknown_leaf_key), ExecutionStatus::Error);

    let unknown_operator = rule(
        &leaf_check(&leaf("IDVAR", "not_a_real_operator", "X")),
        &scope_all(),
        "",
    );
    assert_eq!(statuses(&unknown_operator), ExecutionStatus::Error);

    let false_flag = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: false",
            leaf("IDVAR", "equal_to", "X")
        )),
        &scope_all(),
        "",
    );
    assert_eq!(statuses(&false_flag), ExecutionStatus::Error);

    let null_value = rule(
        &leaf_check(&leaf("IDVAR", "equal_to", "~")),
        &scope_all(),
        "",
    );
    assert_eq!(statuses(&null_value), ExecutionStatus::Error);

    let unknown_class = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        "Scope:\n  Classes:\n    Include: [BOGUS]\n  Domains:\n    Include: [ALL]\n",
        "",
    );
    assert_eq!(statuses(&unknown_class), ExecutionStatus::Error);

    let unknown_domain = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ZZ1]\n",
        "",
    );
    assert_eq!(statuses(&unknown_domain), ExecutionStatus::Error);

    let empty_group = rule("  all: []\n", &scope_all(), "");
    assert_eq!(statuses(&empty_group), ExecutionStatus::Error);

    let missing_value = rule(
        &leaf_check("    - name: IDVAR\n      operator: equal_to"),
        &scope_all(),
        "",
    );
    assert_eq!(statuses(&missing_value), ExecutionStatus::Error);

    // A known operator missing a pinned required key is malformed.
    let missing_required = rule(
        &leaf_check("    - name: IDVAR\n      operator: date_greater_than"),
        &scope_all(),
        "",
    );
    assert_eq!(statuses(&missing_required), ExecutionStatus::Error);

    // Operand lists admit homogeneous scalars or order-spec mappings
    // only; a mapping operand is never valid.
    for bad in [
        "[]",
        "[null]",
        "[~]",
        "[1, \"a\"]",
        "[true]",
        "[[1]]",
        "{a: 1}",
        "[{order: ascending}]",
        "[{null_position: true}]",
        "[{name: 7}]",
    ] {
        let yaml = rule(
            &leaf_check(&leaf("IDVAR", "equal_to", bad)),
            &scope_all(),
            "",
        );
        assert_eq!(
            statuses(&yaml),
            ExecutionStatus::Error,
            "expected Error for operand value: {bad}"
        );
    }

    // The adopted presence leaf takes only `name`/`operator`: an
    // explicit `value` operand, its literal flag, or a missing `name`
    // is malformed, not merely unadopted.
    for fragment in [
        "    - name: IDVAR\n      operator: exists\n      value: X",
        "    - name: IDVAR\n      operator: empty\n      value_is_literal: true",
        "    - operator: exists",
    ] {
        let yaml = rule(&leaf_check(fragment), &scope_all(), "");
        assert_eq!(
            statuses(&yaml),
            ExecutionStatus::Error,
            "expected Error for presence leaf:\n{fragment}"
        );
    }

    // `const: true` keys reject any other value.
    let false_reference = rule(
        &leaf_check(&format!(
            "{}\n      value_is_reference: false",
            leaf("IDVAR", "equal_to", "X")
        )),
        &scope_all(),
        "",
    );
    assert_eq!(statuses(&false_reference), ExecutionStatus::Error);

    // An operation-result operand reference is a hard error when the
    // `$id` is undefined — the adopted subset binds only declared
    // `max` result ids.
    let undefined_id = rule(
        &leaf_check(&leaf("IDVAR", "equal_to", "$mean_value")),
        &scope_all(),
        "",
    );
    assert_eq!(statuses(&undefined_id), ExecutionStatus::Error);

    // A plain integer outside Int64 is malformed at its operand
    // scalar, consistent with the decoder's fixed-width parse.
    let int64_overflow = rule(
        &leaf_check(&leaf("IDVAR", "equal_to", "99999999999999999999")),
        &scope_all(),
        "",
    );
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("X")]))],
    );
    let report = eval(&int64_overflow, &batches);
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0].value"));

    // --- recognized but unimplemented: Unsupported ---
    for fragment in [
        // Known-but-unadopted operator.
        leaf_check(&leaf("IDVAR", "conformant_value_data_type", "1")),
        // A valid operand sequence for a known unsupported operator.
        leaf_check(&leaf("IDVAR", "conformant_value_data_type", "[A, B]")),
        // MetaVariables in name and operand positions.
        leaf_check("    - name: dataset_label\n      operator: equal_to\n      value: IDVAR"),
        leaf_check(&leaf("IDVAR", "equal_to", "dataset_label")),
        // A valid `const: true` flag outside the adopted subset.
        format!(
            "{}\n      value_is_reference: true",
            leaf_check(&leaf("IDVAR", "equal_to", "X"))
        ),
        // A pinned operand flag on an operand-less presence leaf.
        leaf_check("    - name: IDVAR\n      operator: exists\n      value_is_reference: true"),
        // List operands.
        leaf_check(&leaf("IDVAR", "equal_to", "[A, B]")),
        leaf_check(&leaf("IDVAR", "equal_to", "[1, 2.5]")),
        leaf_check(&leaf(
            "IDVAR",
            "equal_to",
            "[{name: IDVAR, order: asc, null_position: last}]",
        )),
    ] {
        let yaml = rule(&fragment, &scope_all(), "");
        let report = evaluate_yaml_loader(
            &yaml,
            "ds-test",
            None,
            None,
            &Budget::default(),
            panic_batches,
        )
        .unwrap();
        assert_eq!(
            report.status(),
            ExecutionStatus::Unsupported,
            "expected Unsupported for check fragment:\n{fragment}"
        );
        assert_eq!(
            report.diagnostic().unwrap().code,
            "unsupported_definition",
            "expected a definition diagnostic for check fragment:\n{fragment}"
        );
    }

    let other_type = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        &scope_all(),
        "",
    )
    .replace("Rule Type: Record Data", "Rule Type: Domain Presence Check");
    assert_eq!(statuses(&other_type), ExecutionStatus::Unsupported);

    // `Sensitivity: Dataset` is adopted: the literal fires, so the
    // report succeeds with a Dataset finding.
    let dataset_sensitivity = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        &scope_all(),
        "",
    )
    .replace("Sensitivity: Record", "Sensitivity: Dataset");
    assert_eq!(statuses(&dataset_sensitivity), ExecutionStatus::Succeeded);

    // A concrete class selection is adopted: no named class matches
    // the attribute-less probe dataset, so the scope exclusion
    // reports a successful skip — adoption proven by evaluation.
    let class_filter = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        "Scope:\n  Classes:\n    Include: [FINDINGS]\n  Domains:\n    Include: [ALL]\n",
        "",
    );
    assert_eq!(statuses(&class_filter), ExecutionStatus::Succeeded);

    let use_case = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Use Case: INDH\n",
        "",
    );
    assert_eq!(statuses(&use_case), ExecutionStatus::Succeeded);

    // A recognized-but-unadopted operation flags Unsupported. `max`,
    // `min`, and `mean` are adopted now; `variable_value_count` covers
    // the unadopted shape.
    let operations = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "X")
        )),
        &scope_all(),
        "",
    )
    .replace(
        "Rule Type: Record Data",
        "Rule Type: Record Data\nOperations:\n  - id: $variable_value_count\n    operator: variable_value_count\n    name: IDVAR",
    );
    for (yaml, status, code, path) in [
        (
            operations.clone(),
            ExecutionStatus::Unsupported,
            "unsupported_definition",
            "Operations[0].operator",
        ),
        (
            operations.replace(
                "value: X\n      value_is_literal: true",
                "value: $variable_value_count",
            ),
            ExecutionStatus::Unsupported,
            "unsupported_definition",
            "Operations[0].operator",
        ),
        (
            operations.replace("value: X\n      value_is_literal: true", "value: $missing"),
            ExecutionStatus::Error,
            "invalid_definition",
            "Check.all[0].value",
        ),
        (
            operations.replace("    name: IDVAR\nSensitivity:", "\nSensitivity:"),
            ExecutionStatus::Error,
            "invalid_definition",
            "Operations[0]",
        ),
        (
            operations.replace(
                "    name: IDVAR\nSensitivity:",
                "    name: IDVAR\n  - id: $variable_value_count\n    operator: variable_value_count\n    name: IDVAR\nSensitivity:",
            ),
            ExecutionStatus::Error,
            "invalid_definition",
            "Operations[1].id",
        ),
    ] {
        let report = evaluate_yaml_loader(
            &yaml,
            "ds-test",
            None,
            None,
            &Budget::default(),
            panic_batches,
        )
        .unwrap();
        assert_eq!(report.status(), status, "{yaml}");
        let diagnostic = report.diagnostic().unwrap();
        assert_eq!(diagnostic.code, code);
        assert_eq!(diagnostic.path.as_deref(), Some(path));
    }
}

/// A present `name` is validated as a canonical variable even under
/// an unsupported operator: malformed names are errors at
/// `Check.all[0].name`; a valid name keeps the operator's
/// recognized-but-unadopted flag.
#[test]
fn unsupported_operator_still_validates_name() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("X")]))],
    );
    for (name, expected) in [
        ("123", ExecutionStatus::Error),
        ("'not canonical'", ExecutionStatus::Error),
        ("GOOD", ExecutionStatus::Unsupported),
    ] {
        let yaml = rule(
            &leaf_check(&leaf(name, "conformant_value_data_type", "1")),
            &scope_all(),
            "",
        );
        let report = eval(&yaml, &batches);
        assert_eq!(report.status(), expected, "name: {name}");
        if expected == ExecutionStatus::Error {
            assert_eq!(
                report.diagnostic().unwrap().path.as_deref(),
                Some("Check.all[0].name"),
                "name: {name}"
            );
        }
    }
}

/// `Core.Id` is kept once `Core` decoded: `Unsupported` and `Error`
/// outcomes later in the definition still report it. Rejections
/// inside or before `Core`, and Draft rules without `Id`, carry none.
#[test]
fn rule_id_survives_late_rejection() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("X")]))],
    );

    // A recognized-but-unsupported operator after a valid Core.
    let unsupported = rule(
        &leaf_check(&leaf("IDVAR", "conformant_value_data_type", "1")),
        &scope_all(),
        "",
    );
    let report = eval(&unsupported, &batches);
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(report.rule_id(), Some("TESTRULE01"));

    // A malformed required section after Core keeps it too.
    let malformed = rule(
        &leaf_check(&leaf("IDVAR", "equal_to", "X")),
        &scope_all(),
        "",
    )
    .replace("Outcome:\n  Message: value mismatch\n", "");
    let report = eval(&malformed, &batches);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(report.rule_id(), Some("TESTRULE01"));

    // A malformed value inside `Outcome` — the section is present —
    // errors the same way, keeps the id, and publishes neither an
    // outcome nor findings.
    let bad_message = rule(
        &leaf_check(&leaf("IDVAR", "equal_to", "X")),
        &scope_all(),
        "",
    )
    .replace("Message: value mismatch", "Message: null");
    let report = eval(&bad_message, &batches);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(report.rule_id(), Some("TESTRULE01"));
    assert_eq!(report.outcome(), None);
    assert!(report.record_findings().is_empty());

    // Rejections inside `Core` carry no identifier.
    let bad_core = rule(
        &leaf_check(&leaf("IDVAR", "equal_to", "X")),
        &scope_all(),
        "",
    )
    .replace("Version: \"1\"", "Version: \"2\"");
    let report = eval(&bad_core, &batches);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(report.rule_id(), None);

    // Neither do YAML syntax errors or Draft rules without `Id`.
    let report = eval("Core: [", &batches);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(report.rule_id(), None);
    let no_id = rule(
        &leaf_check(&leaf("IDVAR", "equal_to", "X")),
        &scope_all(),
        "",
    )
    .replace("  Id: TESTRULE01\n", "");
    let report = eval(&no_id, &batches);
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(report.rule_id(), None);
}

/// A malformed sibling inside an `all` group that is unsupported wins
/// as `error`, not `unsupported` — shape errors take precedence.
#[test]
fn malformed_sibling_in_unsupported_group_is_error() {
    let yaml = rule(
        &format!(
            "  all:\n{}\n{}",
            leaf("IDVAR", "conformant_value_data_type", "1"),
            leaf("IDVAR", "bogus_operator", "X")
        ),
        &scope_all(),
        "",
    );
    assert_eq!(statuses(&yaml), ExecutionStatus::Error);
    let report = {
        let batches = table(
            schema(&[("IDVAR", DataType::Utf8, true)]),
            vec![("IDVAR", utf8(&[Some("X")]))],
        );
        eval(&yaml, &batches)
    };
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[1].operator")
    );
}

// ---------------------------------------------------------------------------
// Table consistency
// ---------------------------------------------------------------------------

#[test]
fn inconsistent_and_duplicate_schemas_are_errors() {
    let yaml = literal_rule("IDVAR", "VISIT");

    // Different ordered field lists across batches.
    let schema_a = schema(&[("IDVAR", DataType::Utf8, true)]);
    let schema_b = schema(&[("IDVAR", DataType::Int64, true)]);
    let batches = vec![
        batch(schema_a, vec![("IDVAR", utf8(&[Some("X")]))]),
        batch(schema_b, vec![("IDVAR", int64(&[Some(1)]))]),
    ];
    assert_eq!(eval(&yaml, &batches).status(), ExecutionStatus::Error);

    // No batches at all.
    assert_eq!(eval(&yaml, &[]).status(), ExecutionStatus::Error);

    // Duplicate field names in one schema.
    let dup_schema = Arc::new(Schema::new(vec![
        Field::new("IDVAR", DataType::Utf8, true),
        Field::new("IDVAR", DataType::Utf8, true),
    ]));
    let batches = vec![batch(
        dup_schema,
        vec![("IDVAR", utf8(&[Some("X")])), ("IDVAR", utf8(&[Some("Y")]))],
    )];
    assert_eq!(eval(&yaml, &batches).status(), ExecutionStatus::Error);
}

// ---------------------------------------------------------------------------
// YAML structure limits and syntax
// ---------------------------------------------------------------------------

#[test]
fn structural_limits_and_syntax_features() {
    let good = literal_rule("IDVAR", "VISIT");
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("X")]))],
    );
    let status = |yaml: &str| eval(yaml, &batches).status();

    // Source size limit: 256 KiB.
    let oversized = format!("# {}\n{}", "x".repeat(300_000), good);
    assert_eq!(status(&oversized), ExecutionStatus::Error);

    // Nesting depth: deeply nested containers under `value`.
    let deep = format!("value: {}", "[".repeat(200));
    let yaml = rule(
        &leaf_check(&format!(
            "    - name: IDVAR\n      operator: equal_to\n      {deep}"
        )),
        &scope_all(),
        "",
    );
    assert_eq!(status(&yaml), ExecutionStatus::Error);
    // Moderately deep stays parseable; nested lists are not valid
    // operand items, so the shape check rejects it as an error
    // rather than a structural limit.
    let nested = "[".repeat(40) + &"]".repeat(40);
    let yaml = rule(
        &leaf_check(&leaf("IDVAR", "equal_to", &nested)),
        &scope_all(),
        "",
    );
    assert_eq!(status(&yaml), ExecutionStatus::Error);

    // Malformed YAML.
    assert_eq!(status("Core: [unclosed"), ExecutionStatus::Error);
    assert_eq!(status(""), ExecutionStatus::Error);

    // Duplicate mapping key.
    let dup = good.replacen("Status: Draft", "Status: Draft\n  Status: Published", 1);
    assert_eq!(status(&dup), ExecutionStatus::Error);

    // Multi-document input.
    let multi = format!("---\n{good}\n---\n{good}");
    assert_eq!(status(&multi), ExecutionStatus::Error);

    // Anchors and aliases.
    let anchor = good.replacen("Check:", "Check: &c", 1);
    assert_eq!(status(&anchor), ExecutionStatus::Error);
    let alias = good.replacen("value: VISIT", "value: *v", 1);
    assert_eq!(status(&alias), ExecutionStatus::Error);

    // Merge key.
    let merge = good.replacen("all:", "<<: *m\n  all:", 1);
    assert_eq!(status(&merge), ExecutionStatus::Error);

    // Explicit tags on scalars and containers.
    let scalar_tag = good.replacen("value: VISIT", "value: !!str VISIT", 1);
    assert_eq!(status(&scalar_tag), ExecutionStatus::Error);
    let container_tag = good.replacen("Check:", "Check: !!map", 1);
    assert_eq!(status(&container_tag), ExecutionStatus::Error);
}

/// Diagnostics carry definition paths and 1-based source positions.
#[test]
fn diagnostics_carry_path_and_position() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("X")]))],
    );

    let yaml = literal_rule("IDVAR", "VISIT").replacen(
        "Status: Draft",
        "Status: Draft\n  Status: Published",
        1,
    );
    let report = eval(&yaml, &batches);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.line, Some(5));
    assert_eq!(diagnostic.column, Some(3));

    let yaml = rule(
        &leaf_check(&leaf("IDVAR", "not_a_real_operator", "X")),
        &scope_all(),
        "",
    );
    let report = eval(&yaml, &batches);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0].operator"));
    assert!(diagnostic.line.is_some());

    // Nested group diagnostics keep their real path — the inner
    // `all` is reported at its own depth.
    let yaml = rule(
        "  all:\n    - all:\n      - name: IDVAR\n        operator: not_a_real_operator\n        value: X",
        &scope_all(),
        "",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].all[0].operator")
    );
}

// ---------------------------------------------------------------------------
// Resource accounting and rollback
// ---------------------------------------------------------------------------

/// Result reservations are held while the report lives and released
/// when it drops; a failure partway leaves no findings and restores
/// the prior live baseline.
#[test]
fn result_reservation_lifecycle_and_rollback() {
    let table_schema = schema(&[("IDVAR", DataType::Utf8, true)]);
    let batches = vec![
        batch(
            table_schema.clone(),
            vec![("IDVAR", utf8(&[Some("VISIT")]))],
        ),
        batch(table_schema, vec![("IDVAR", utf8(&[Some("VISIT")]))]),
    ];
    // Output values give each finding a nonzero payload so the second
    // span's finding also costs result bytes.
    let yaml = rule(
        &leaf_check(&format!(
            "{}\n      value_is_literal: true",
            leaf("IDVAR", "equal_to", "VISIT")
        )),
        &scope_all(),
        &output_vars(&["IDVAR"]),
    );

    // Derive the true result requirement from observed usage.
    let probe = Budget::default();
    let report = evaluate_yaml(&yaml, "ds-test", &batches, None, None, &probe);
    assert_eq!(report.record_findings().len(), 2);
    let full = probe.usage().1;
    assert!(full > 0);
    drop(report);
    assert_eq!(probe.usage(), (0, 0));

    // One byte short of the full requirement fails when the second
    // span's finding outgrows the reservation: status is Error, no
    // findings escape, and the budget returns to zero afterward.
    let tight = Budget::new(None, Some(full - 1));
    let report = evaluate_yaml(&yaml, "ds-test", &batches, None, None, &tight);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.record_findings().is_empty());
    assert_eq!(report.outcome(), None);
    drop(report);
    assert_eq!(tight.usage(), (0, 0));

    // At the observed limit the evaluation succeeds again.
    let exact = Budget::new(None, Some(full));
    let report = evaluate_yaml(&yaml, "ds-test", &batches, None, None, &exact);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.record_findings().len(), 2);

    // A zero result limit cannot even retain the first finding's
    // shared strings.
    let zero = Budget::new(None, Some(0));
    let report = evaluate_yaml(&yaml, "ds-test", &batches, None, None, &zero);
    assert_eq!(report.status(), ExecutionStatus::Error);

    // Result capacity is charged only when findings exist: a clean
    // pass needs none, and a wrong operand type is Incomplete before
    // any result byte is touched.
    let pass_batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("OTHER")]))],
    );
    let report = evaluate_yaml(&yaml, "ds-test", &pass_batches, None, None, &zero);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    let wrong_type = vec![RecordBatch::new_empty(schema(&[(
        "IDVAR",
        DataType::Float64,
        true,
    )]))];
    let zero = Budget::new(Some(0), Some(0));
    let empty = [RecordBatch::new_empty(pass_batches[0].schema())];
    let report = evaluate_yaml(&yaml, "ds-test", &empty, None, None, &zero);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    let report = evaluate_yaml(&yaml, "ds-test", &wrong_type, None, None, &zero);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(
        report.diagnostic().unwrap().message.contains("IDVAR"),
        "type diagnostics name the operand column"
    );
}

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, ExecutionStatus, OutputValue, Plan, Rule, Sensitivity,
    evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;

fn rule(check: &str, outputs: &[&str]) -> String {
    let outputs_yaml = if outputs.is_empty() {
        String::new()
    } else {
        format!("  Output Variables: [{}]\n", outputs.join(", "))
    };
    format!(
        "Core:\n  Id: TESTRULE11\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: value mismatch\n{outputs_yaml}\
         Check:\n{check}",
    )
}

fn se_schema() -> std::sync::Arc<arrow_schema::Schema> {
    schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("SESTDTC", DataType::LargeUtf8, true),
        ("SEENDTC", DataType::Utf8, true),
    ])
}

fn se_batch(
    usubjid: &[Option<&str>],
    sestdtc: &[Option<&str>],
    seendtc: &[Option<&str>],
) -> RecordBatch {
    batch(
        se_schema(),
        vec![
            ("USUBJID", utf8(usubjid)),
            ("SESTDTC", large_utf8(sestdtc)),
            ("SEENDTC", utf8(seendtc)),
        ],
    )
}

fn se_batches() -> Vec<RecordBatch> {
    vec![
        se_batch(
            &[Some("A"), Some("B"), Some("A"), Some("C")],
            &[
                Some("2012-11-30"),
                Some("2013-01-01"),
                Some("2012-11-23"),
                Some("2012-01-01"),
            ],
            &[None, Some("2013-01-02"), Some("2012-11-29"), Some("")],
        ),
        se_batch(&[], &[], &[]),
        se_batch(
            &[Some("B"), Some("D"), Some("D"), Some("E"), Some("E")],
            &[
                Some("2012-12-31"),
                None,
                Some("2014-01-01"),
                Some("2015-01-01"),
                Some("2015-01-01"),
            ],
            &[Some(""), None, Some("2014-01-01"), None, Some("2015-01-01")],
        ),
    ]
}

fn eval_se(yaml: &str, batches: &[RecordBatch]) -> TestReport {
    evaluate_yaml(yaml, "se.xpt", batches, "SE", "EVENTS", &Budget::default())
}

fn origins(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row)
        .collect()
}

fn values<'a>(finding: &'a core_rs::RecordFinding) -> Vec<(&'a str, &'a OutputValue)> {
    finding
        .values()
        .iter()
        .map(|v| (v.name(), v.value()))
        .collect()
}

const NEXT_LEAF: &str = "    - name: SEENDTC\n      operator: does_not_have_next_corresponding_record\n      ordering: SESTDTC\n      value: SESTDTC\n      within: USUBJID";
const EMPTY_LEAF: &str = "    - name: SEENDTC\n      operator: empty_within_except_last_row\n      ordering: SESTDTC\n      value: USUBJID";

#[test]
fn next_corresponding_finds_spec_rows_across_batches() {
    let yaml = rule(&format!("  all:\n{NEXT_LEAF}"), &["SEENDTC"]);
    let report = eval_se(&yaml, &se_batches());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [2, 4, 6, 7]);
    let findings = report.record_findings();
    assert_eq!(findings[0].origin().batch_ordinal, 0);
    assert_eq!(findings[0].origin().row_in_batch, 2);
    assert_eq!(findings[1].origin().batch_ordinal, 2);
    assert_eq!(findings[1].origin().row_in_batch, 0);
    assert_eq!(
        values(&findings[0]),
        vec![("SEENDTC", &OutputValue::Text("2012-11-29".to_string()))]
    );
    assert_eq!(
        values(&findings[1]),
        vec![("SEENDTC", &OutputValue::Text("".to_string()))]
    );
}

#[test]
fn empty_within_ordered_finds_spec_rows() {
    let yaml = rule(&format!("  all:\n{EMPTY_LEAF}"), &["SEENDTC"]);
    let report = eval_se(&yaml, &se_batches());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [4, 7]);
}

#[test]
fn empty_within_without_ordering_uses_input_order() {
    let yaml = rule(
        "  all:\n    - name: SEENDTC\n      operator: empty_within_except_last_row\n      value: USUBJID",
        &["SEENDTC"],
    );
    let report = eval_se(&yaml, &se_batches());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 5, 7]);
}

#[test]
fn input_order_tracks_pending_rows_under_a_working_limit() {
    let yaml = rule(
        "  all:\n    - name: SEENDTC\n      operator: empty_within_except_last_row\n      value: USUBJID",
        &["SEENDTC"],
    );
    let ids = [Some("CDISC001"); 100];
    let dates = [Some("2012-11-23"); 100];
    let full = se_batch(&ids, &dates, &dates);
    let mut batches = vec![full; 1_000];
    let mut end_dates = dates;
    end_dates[99] = None;
    batches[0] = se_batch(&ids, &dates, &end_dates);
    batches[999] = se_batch(&ids, &dates, &end_dates);
    let budget = Budget::new(Some(256 * 1024), None);
    let report = evaluate_yaml(&yaml, "se.xpt", &batches, None, None, &budget);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [99]);
    drop(report);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn nested_boolean_mixes_adjacent_uniqueness_and_row_leaves() {
    let yaml = rule(
        "  any:\n    - all:\n        - name: USUBJID\n          operator: is_not_unique_set\n          value: SESTDTC\n        - name: SEENDTC\n          operator: non_empty\n    - name: SEENDTC\n      operator: does_not_have_next_corresponding_record\n      ordering: SESTDTC\n      value: SESTDTC\n      within: USUBJID\n    - name: SEENDTC\n      operator: empty_within_except_last_row\n      value: USUBJID",
        &["USUBJID", "SEENDTC"],
    );
    let batches = se_batches();
    let report = eval_se(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 2, 4, 5, 6, 7, 8]);

    let built = Rule::record_data(
        Plan::any([
            Plan::all([
                Plan::is_not_unique_set("USUBJID", vec!["SESTDTC".to_string()]),
                Plan::non_empty("SEENDTC"),
            ]),
            Plan::does_not_have_next_corresponding_record(
                "SEENDTC", "SESTDTC", "USUBJID", "SESTDTC",
            ),
            Plan::empty_within_except_last_row("SEENDTC", "USUBJID", None),
        ]),
        "value mismatch",
        Sensitivity::Record,
    )
    .with_id("TESTRULE11")
    .with_output_variables(vec!["USUBJID".to_string(), "SEENDTC".to_string()])
    .evaluate_on_submission(
        &[DatasetEntry::new("se.xpt")
            .with_domain("SE")
            .with_class("EVENTS")],
        &Budget::default(),
        |_| Ok::<_, String>(Some(batches.clone())),
    )
    .unwrap();
    assert_eq!(built.status(), ExecutionStatus::Succeeded);
    assert_eq!(built.reports().len(), 1);
    let built = &built.reports()[0];
    assert_eq!(built.dataset_id(), "se.xpt");
    assert_eq!(built.outcome(), Some(CheckOutcome::Fail));
    let yaml_findings = report.record_findings();
    let built_findings = built.record_findings();
    assert_eq!(built_findings.len(), yaml_findings.len());
    for (built_finding, yaml_finding) in built_findings.iter().zip(yaml_findings) {
        assert_eq!(built_finding.origin(), yaml_finding.origin());
        assert_eq!(values(built_finding), values(yaml_finding));
        assert_eq!(built_finding.message(), yaml_finding.message());
    }
}

#[test]
fn prefixed_names_expand_against_the_domain() {
    let yaml = rule(
        "  all:\n    - name: --ENDTC\n      operator: empty_within_except_last_row\n      ordering: --STDTC\n      value: USUBJID",
        &["SEENDTC"],
    );
    let report = eval_se(&yaml, &se_batches());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [4, 7]);
}

#[test]
fn typed_empty_target_succeeds_and_skips() {
    let yaml = rule(&format!("  all:\n{NEXT_LEAF}"), &[]);
    let report = eval_se(&yaml, &[se_batch(&[], &[], &[])]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

// An absent value or grouping column is not an error: the rows skip.
#[test]
fn missing_column_rows_skip() {
    let yaml = rule(
        "  all:\n    - name: SEENDTC\n      operator: does_not_have_next_corresponding_record\n      ordering: SESTDTC\n      value: SESTDTC\n      within: OTHER",
        &[],
    );
    let report = eval_se(&yaml, &[se_batch(&[], &[], &[])]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
    let yaml = rule(
        "  all:\n    - name: SEENDTC\n      operator: empty_within_except_last_row\n      value: OTHER",
        &[],
    );
    let report = eval_se(&yaml, &[se_batch(&[], &[], &[])]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
}

#[test]
fn incompatible_column_types_are_incomplete() {
    let schema = schema(&[
        ("G", DataType::Utf8, true),
        ("O", DataType::Utf8, true),
        ("N", DataType::Int64, true),
        ("V", DataType::Float64, true),
    ]);
    let batches = table(
        schema,
        vec![
            ("G", utf8(&[])),
            ("O", utf8(&[])),
            ("N", int64(&[])),
            ("V", float64(&[])),
        ],
    );
    let yaml = rule(
        "  all:\n    - name: N\n      operator: does_not_have_next_corresponding_record\n      ordering: O\n      value: V\n      within: G",
        &[],
    );
    let report = eval_se(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

#[test]
fn unsupported_column_type_is_incomplete_on_zero_rows() {
    let schema = schema(&[
        ("G", DataType::Utf8, true),
        ("O", DataType::Utf8, true),
        ("N", DataType::Utf8, true),
        ("V", DataType::Boolean, true),
    ]);
    let batches = table(
        schema,
        vec![
            ("G", utf8(&[])),
            ("O", utf8(&[])),
            ("N", utf8(&[])),
            (
                "V",
                std::sync::Arc::new(arrow_array::BooleanArray::from(Vec::<Option<bool>>::new()))
                    as arrow_array::ArrayRef,
            ),
        ],
    );
    let yaml = rule(
        "  all:\n    - name: N\n      operator: does_not_have_next_corresponding_record\n      ordering: O\n      value: V\n      within: G",
        &[],
    );
    let report = eval_se(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

#[test]
fn two_submission_tables_evaluate_independently() {
    let yaml = rule(&format!("  all:\n{EMPTY_LEAF}"), &[]);
    let entries = [
        DatasetEntry::new("se1.xpt")
            .with_domain("SE")
            .with_class("EVENTS"),
        DatasetEntry::new("se2.xpt")
            .with_domain("SE")
            .with_class("EVENTS"),
    ];
    let mut tables = HashMap::new();
    tables.insert("se1.xpt".to_string(), se_batches());
    tables.insert(
        "se2.xpt".to_string(),
        vec![se_batch(
            &[Some("A"), Some("A")],
            &[Some("2020-01-01"), Some("2020-01-02")],
            &[None, Some("x")],
        )],
    );
    let calls = RefCell::new(Vec::new());
    let submission = evaluate_rule_on_submission(&yaml, &entries, &Budget::default(), |id| {
        calls.borrow_mut().push(id.to_string());
        Ok::<_, String>(tables.get(id).cloned())
    })
    .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    let reports = submission.reports();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].dataset_id(), "se1.xpt");
    assert_eq!(origins(&reports[0]), [4, 7]);
    assert_eq!(origins(&reports[1]), [0]);
    let mut loaded = calls.borrow().clone();
    loaded.sort();
    assert_eq!(loaded, vec!["se1.xpt".to_string(), "se2.xpt".to_string()]);
}

#[test]
fn missing_required_keys_are_errors() {
    for leaf in [
        "    - name: SEENDTC\n      operator: does_not_have_next_corresponding_record\n      ordering: SESTDTC\n      value: SESTDTC",
        "    - name: SEENDTC\n      operator: does_not_have_next_corresponding_record\n      value: SESTDTC\n      within: USUBJID",
        "    - name: SEENDTC\n      operator: empty_within_except_last_row",
    ] {
        let yaml = rule(&format!("  all:\n{leaf}"), &[]);
        let report = eval_se(&yaml, &se_batches());
        assert_eq!(report.status(), ExecutionStatus::Error, "leaf: {leaf}");
    }
}

#[test]
fn malformed_operands_error_alongside_unsupported_keys() {
    let yaml = rule(
        "  all:\n    - name: SEENDTC\n      operator: empty_within_except_last_row\n      value: USUBJID\n      within:\n        - A\n      order: asc",
        &[],
    );
    let report = eval_se(&yaml, &se_batches());
    assert_eq!(report.status(), ExecutionStatus::Error);
}

#[test]
fn unsupported_forms_flag_without_loading() {
    let cases = [
        "  all:\n    - name: SEENDTC\n      operator: empty_within_except_last_row\n      value: USUBJID\n      within: USUBJID",
        "  all:\n    - name: SEENDTC\n      operator: empty_within_except_last_row\n      value: USUBJID\n      order: asc",
        "  all:\n    - name: SEENDTC\n      operator: empty_within_except_last_row\n      value: $count",
        "  all:\n    - name: SEENDTC\n      operator: empty_within_except_last_row\n      value: USUBJID\n      value_is_literal: true",
    ];
    let calls = RefCell::new(Vec::new());
    for check in cases {
        let yaml = rule(check, &[]);
        let entries = [DatasetEntry::new("se.xpt")
            .with_domain("SE")
            .with_class("EVENTS")];
        let submission = evaluate_rule_on_submission(&yaml, &entries, &Budget::default(), |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, String>(None)
        })
        .unwrap();
        assert_eq!(
            submission.status(),
            ExecutionStatus::Unsupported,
            "check: {check}"
        );
        assert!(submission.reports().is_empty());
    }
    assert!(calls.borrow().is_empty());
}

/// An independent operation composes with an adjacent-row leaf. The
/// operation does not add scan rows or change the source-row outcome;
/// its typed set can be projected on the same two findings.
#[test]
fn adjacent_rows_compose_with_independent_operation() {
    let yaml = rule(&format!("  all:\n{EMPTY_LEAF}"), &["SEENDTC", "$d"]).replacen(
        "Check:",
        "Operations:\n  - id: $d\n    operator: distinct\n    name: SESTDTC\nCheck:",
        1,
    );
    let report = eval_se(&yaml, &se_batches());
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [4, 7]);
    for (finding, end) in report
        .record_findings()
        .iter()
        .zip([OutputValue::Text(String::new()), OutputValue::Null])
    {
        let [end_value, distinct] = finding.values() else {
            panic!("expected SEENDTC and the distinct set");
        };
        assert_eq!(end_value.name(), "SEENDTC");
        assert_eq!(end_value.value(), &end);
        let OutputValue::StringList(list) = distinct.value() else {
            panic!("expected a typed distinct string list");
        };
        assert_eq!(
            list.values(),
            [
                "2012-01-01",
                "2012-11-23",
                "2012-11-30",
                "2012-12-31",
                "2013-01-01",
                "2014-01-01",
                "2015-01-01",
            ]
        );
    }
}

/// Match fan-out does not re-evaluate the adjacent-row leaf as though
/// joined duplicates were extra source rows. The source-table outcomes
/// for global rows 4 and 7 are addressed through `RowOrigin`; each
/// duplicate DM key only determines the joined pair and its output.
#[test]
fn adjacent_rows_match_uses_source_row_outcomes() {
    let yaml = rule(&format!("  all:\n{EMPTY_LEAF}"), &["SEENDTC", "DM.AGE"]).replacen(
        "Check:",
        "Match Datasets:\n  - Name: DM\n    Keys: [USUBJID]\nCheck:",
        1,
    );
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("AGE", DataType::Utf8, true),
    ]);
    let dm = table(
        dm_schema,
        vec![
            (
                "USUBJID",
                utf8(&[Some("B"), Some("B"), Some("E"), Some("E")]),
            ),
            (
                "AGE",
                utf8(&[Some("20"), Some("21"), Some("30"), Some("31")]),
            ),
        ],
    );
    let tables = HashMap::from([
        ("se.xpt".to_string(), se_batches()),
        ("dm-id".to_string(), dm),
    ]);
    let entries = [
        DatasetEntry::new("se.xpt").with_domain("SE"),
        DatasetEntry::new("dm-id").with_domain("DM").with_name("DM"),
    ];
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(&yaml, &entries, &Budget::default(), |id: &str| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, String>(tables.get(id).cloned())
        })
        .unwrap(),
        "se.xpt",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let pairs: Vec<(usize, Option<usize>, &OutputValue)> = report
        .record_findings()
        .iter()
        .map(|finding| {
            (
                finding.origin().global_row,
                finding
                    .matched_origin()
                    .map(|(_, origin)| origin.global_row),
                finding.values()[1].value(),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        [
            (4, Some(0), &OutputValue::Text("20".to_string())),
            (4, Some(1), &OutputValue::Text("21".to_string())),
            (7, Some(2), &OutputValue::Text("30".to_string())),
            (7, Some(3), &OutputValue::Text("31".to_string())),
        ]
    );
    assert_eq!(calls.borrow().as_slice(), ["se.xpt", "dm-id"]);
}

#[test]
fn malformed_literal_flag_is_an_error() {
    let yaml = rule(
        "  all:\n    - name: SEENDTC\n      operator: empty_within_except_last_row\n      value: USUBJID\n      value_is_literal: bogus",
        &[],
    );
    let report = eval_se(&yaml, &se_batches());
    assert_eq!(report.status(), ExecutionStatus::Error);
}

#[test]
fn working_budget_failure_resets() {
    let yaml = rule(&format!("  all:\n{NEXT_LEAF}"), &[]);
    let budget = Budget::new(Some(64), None);
    let report = evaluate_yaml(&yaml, "se.xpt", &se_batches(), "SE", None, &budget);
    assert_ne!(report.status(), ExecutionStatus::Succeeded);
    assert!(report.record_findings().is_empty());
    assert_eq!(budget.usage(), (0, 0));
    let report = evaluate_yaml(
        &yaml,
        "se.xpt",
        &[se_batch(&[], &[], &[])],
        "SE",
        None,
        &budget,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

#[test]
fn result_budget_failure_discards_partial_findings() {
    let yaml = rule(&format!("  all:\n{NEXT_LEAF}"), &["SEENDTC"]);
    let one = se_batches();
    let budget = Budget::default();
    let report = evaluate_yaml(&yaml, "se.xpt", &one[..1].to_vec(), "SE", None, &budget);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let one_finding = budget.usage().1;
    assert!(one_finding > 0);
    drop(report);
    assert_eq!(budget.usage(), (0, 0));

    let budget = Budget::new(None, Some(one_finding));
    let report = evaluate_yaml(&yaml, "se.xpt", &se_batches(), "SE", None, &budget);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.record_findings().is_empty());
    assert_eq!(budget.usage(), (0, 0));

    let report = evaluate_yaml(
        &yaml,
        "se.xpt",
        &se_batches()[..1].to_vec(),
        "SE",
        None,
        &budget,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [2]);
}

#[test]
fn operand_diagnostics_carry_exact_paths() {
    let cases: &[(&str, ExecutionStatus, &str)] = &[
        (
            "    - name: SEENDTC\n      operator: empty_within_except_last_row\n      value:\n        - USUBJID\n      ordering: SESTDTC",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - name: SEENDTC\n      operator: does_not_have_next_corresponding_record\n      ordering: SESTDTC\n      value: SESTDTC\n      within:\n        - USUBJID",
            ExecutionStatus::Error,
            "Check.all[0].within",
        ),
        (
            "    - name: SEENDTC\n      operator: empty_within_except_last_row\n      value: USUBJID\n      ordering:\n        - SESTDTC",
            ExecutionStatus::Error,
            "Check.all[0].ordering",
        ),
        (
            "    - name: SEENDTC\n      operator: empty_within_except_last_row\n      value: USUBJID\n      ordering: $d",
            ExecutionStatus::Unsupported,
            "Check.all[0].ordering",
        ),
        (
            "    - name: SEENDTC\n      operator: empty_within_except_last_row\n      value: USUBJID\n      value_is_literal: false",
            ExecutionStatus::Error,
            "Check.all[0].value_is_literal",
        ),
    ];
    let calls = RefCell::new(Vec::new());
    for (leaf, status, path) in cases {
        let yaml = rule(&format!("  all:\n{leaf}"), &[]);
        let entries = [DatasetEntry::new("se.xpt")
            .with_domain("SE")
            .with_class("EVENTS")];
        let submission = evaluate_rule_on_submission(&yaml, &entries, &Budget::default(), |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, String>(None)
        })
        .unwrap();
        assert_eq!(submission.status(), *status, "leaf: {leaf}");
        assert_eq!(
            submission.diagnostic().and_then(|d| d.path.as_deref()),
            Some(*path),
            "leaf: {leaf}"
        );
    }
    assert!(calls.borrow().is_empty());
}

#[test]
fn dataset_sensitivity_reports_a_finding_without_origin() {
    let yaml = rule(&format!("  all:\n{EMPTY_LEAF}"), &[]).replacen(
        "Sensitivity: Record",
        "Sensitivity: Dataset",
        1,
    );
    let report = eval_se(&yaml, &se_batches());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(report.record_findings().is_empty());
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(
        finding
            .failing_rows()
            .iter()
            .map(|origin| (origin.batch_ordinal, origin.row_in_batch, origin.global_row))
            .collect::<Vec<_>>(),
        [(2, 0, 4), (2, 3, 7)]
    );

    let passing = se_batch(
        &[Some("A"), Some("A")],
        &[Some("2020-01-01"), Some("2020-01-02")],
        &[Some("x"), Some("y")],
    );
    let report = eval_se(&yaml, &[passing]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());
}

#[test]
fn next_corresponding_decimal_scales_and_zero() {
    let schema = schema(&[
        ("G", DataType::Utf8, true),
        ("O", DataType::Decimal128(10, 0), true),
        ("END", DataType::Decimal128(10, 2), true),
        ("START", DataType::Decimal128(10, 1), true),
    ]);
    let build = |end: &[Option<i128>], start: &[Option<i128>]| {
        batch(
            schema.clone(),
            vec![
                ("G", utf8(&vec![Some("A"); end.len()])),
                ("O", decimal128(&vec![Some(1); end.len()], 10, 0)),
                ("END", decimal128(end, 10, 2)),
                ("START", decimal128(start, 10, 1)),
            ],
        )
    };
    // Current END 1.20 (scale 2) corresponds to next START 1.2
    // (scale 1). Decimal zero is present, so the zero row also
    // corresponds to the following zero rather than being missing.
    let batches = vec![
        build(&[Some(120), Some(0)], &[Some(99), Some(12)]),
        build(&[Some(12)], &[Some(0)]),
    ];
    let plan = Plan::does_not_have_next_corresponding_record("END", "START", "G", "O");
    assert_eq!(
        tags(&plan.collect(Some(&batches), &Budget::default()).unwrap()),
        ["pass", "pass", "pass"]
    );
}

#[test]
fn next_corresponding_float32_float64_exact_widening() {
    let schema = schema(&[
        ("G", DataType::Utf8, true),
        ("O", DataType::Int64, true),
        ("END", DataType::Float32, true),
        ("START", DataType::Float64, true),
    ]);
    let batch = batch(
        schema,
        vec![
            ("G", utf8(&[Some("A"), Some("A"), Some("A")])),
            ("O", int64(&[Some(1), Some(2), Some(3)])),
            ("END", float32(&[Some(0.5), Some(0.1), Some(0.25)])),
            ("START", float64(&[Some(9.0), Some(0.5), Some(0.1)])),
        ],
    );
    let plan = Plan::does_not_have_next_corresponding_record("END", "START", "G", "O");
    // 0.5 widens exactly to Float64 0.5; Float32 0.1 does not equal
    // Float64 0.1. The last row has no next row and passes.
    assert_eq!(
        tags(&plan.collect(Some(&[batch]), &Budget::default()).unwrap()),
        ["pass", "fail", "pass"]
    );
}

// ---------------------------------------------------------------------------
// Positive complements: `has_next_corresponding_record` and
// `non_empty_within_except_last_row`.
// ---------------------------------------------------------------------------

fn tags_of(plan: &Plan, batches: &[RecordBatch]) -> Vec<String> {
    tags(&plan.collect(Some(batches), &Budget::default()).unwrap())
}

fn positive_schema() -> std::sync::Arc<arrow_schema::Schema> {
    schema(&[
        ("G", DataType::Utf8, true),
        ("O", DataType::Int64, true),
        ("N", DataType::Utf8, true),
        ("V", DataType::Utf8, true),
    ])
}

fn positive_batch(
    groups: &[Option<&str>],
    ordering: &[Option<i64>],
    names: &[Option<&str>],
    values: &[Option<&str>],
) -> RecordBatch {
    batch(
        positive_schema(),
        vec![
            ("G", utf8(groups)),
            ("O", int64(ordering)),
            ("N", utf8(names)),
            ("V", utf8(values)),
        ],
    )
}

#[test]
fn has_next_corresponding_sorted_yaml_and_direct() {
    // Group `g` rows sort by `O` ascending: pair (0, 1) corresponds
    // (`N0 == V1`), pair (1, 2) does not, and row 2 is group-final.
    let batches = vec![positive_batch(
        &[Some("g"), Some("g"), Some("g"), Some("h")],
        &[Some(1), Some(2), Some(3), Some(1)],
        &[Some("b"), Some("y"), Some("z"), Some("w")],
        &[Some("x"), Some("b"), Some("b"), Some("w")],
    )];
    let yaml = rule(
        "  all:\n    - name: N\n      operator: has_next_corresponding_record\n      ordering: O\n      value: V\n      within: G",
        &["N"],
    );
    let report = evaluate_yaml(
        &yaml,
        "ds.xpt",
        &batches,
        "DS",
        "EVENTS",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);

    let negative = evaluate_yaml(
        &rule(
            "  all:\n    - name: N\n      operator: does_not_have_next_corresponding_record\n      ordering: O\n      value: V\n      within: G",
            &["N"],
        ),
        "ds.xpt",
        &batches,
        "DS",
        "EVENTS",
        &Budget::default(),
    );
    assert_eq!(origins(&negative), [1]);

    let plan = Plan::has_next_corresponding_record("N", "V", "G", "O");
    let tagged = tags_of(&plan, &batches);
    assert_eq!(tagged, vec!["fail", "pass", "pass", "pass"]);
}

#[test]
fn has_next_corresponding_nulls_and_multi_batch() {
    // A null name or next operand never corresponds, so both
    // polarities leave those rows alone; groups span the batch split.
    let batches = vec![
        positive_batch(
            &[Some("g"), Some("g")],
            &[Some(1), Some(2)],
            &[Some("b"), None],
            &[Some("x"), Some("b")],
        ),
        positive_batch(
            &[Some("g"), Some("h")],
            &[Some(3), Some(1)],
            &[Some("z"), Some("q")],
            &[Some("b"), Some("q")],
        ),
    ];
    let plan = Plan::has_next_corresponding_record("N", "V", "G", "O");
    let tagged = tags_of(&plan, &batches);
    // Pair (0, 1) compares `N0` with `V1` — both "b", so row 0
    // fails. Pair (1, 2) has a null `N1` and never corresponds; row 2
    // is group-final and row 3 is the only row of group `h`.
    assert_eq!(tagged, vec!["fail", "pass", "pass", "pass"]);
}

#[test]
fn non_empty_within_except_last_row_input_order_and_sorted() {
    // Input order (`ordering` absent): non-last rows fail when the
    // name cell is present and non-empty.
    let batches = vec![positive_batch(
        &[Some("g"), Some("g"), Some("g")],
        &[None, None, None],
        &[Some("a"), Some(""), Some("b")],
        &[None, None, None],
    )];
    let yaml = rule(
        "  all:\n    - name: N\n      operator: non_empty_within_except_last_row\n      value: G",
        &["N"],
    );
    let report = evaluate_yaml(
        &yaml,
        "ds.xpt",
        &batches,
        "DS",
        "EVENTS",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);

    let empty = evaluate_yaml(
        &rule(
            "  all:\n    - name: N\n      operator: empty_within_except_last_row\n      value: G",
            &["N"],
        ),
        "ds.xpt",
        &batches,
        "DS",
        "EVENTS",
        &Budget::default(),
    );
    assert_eq!(origins(&empty), [1]);

    // Sorted path with an ordering column: same polarity contract.
    let batches = vec![positive_batch(
        &[Some("g"), Some("g"), Some("g")],
        &[Some(3), Some(1), Some(2)],
        &[Some("a"), Some(""), Some("b")],
        &[None, None, None],
    )];
    let plan = Plan::non_empty_within_except_last_row("N", "G", Some("O".to_string()));
    // Sorted order: row 1 (O=1), row 2 (O=2), row 0 (O=3). Row 1 is
    // empty and passes; row 2 is non-empty non-final and fails; row 0
    // is group-final and passes.
    assert_eq!(tags_of(&plan, &batches), vec!["pass", "pass", "fail"]);
}

#[test]
fn positive_adjacent_boolean_composition_and_rollback() {
    let batches = vec![positive_batch(
        &[Some("g"), Some("g"), Some("g")],
        &[Some(1), Some(2), Some(3)],
        &[Some("a"), Some(""), Some("b")],
        &[None, None, None],
    )];
    let built = Rule::record_data(
        Plan::any([
            Plan::non_empty_within_except_last_row("N", "G", Some("O".to_string())),
            Plan::has_next_corresponding_record("N", "V", "G", "O"),
        ]),
        "value mismatch",
        Sensitivity::Record,
    )
    .evaluate_on_submission(
        &[DatasetEntry::new("ds.xpt")
            .with_domain("DS")
            .with_class("EVENTS")],
        &Budget::default(),
        |_| Ok::<_, String>(Some(batches.clone())),
    )
    .unwrap();
    let report = built.reports().iter().next().expect("one report");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // Row 0 fails `non_empty_within` (non-empty, non-final); row 1
    // fails `has_next` — `N1` is ""... no: "" versus `V2` null never
    // corresponds, so only row 0 fails across the `any`.
    assert_eq!(origins(report), [0]);

    // A capacity failure leaves no working reservation behind.
    let budget = Budget::new(Some(1), None);
    let plan = Plan::has_next_corresponding_record("N", "V", "G", "O");
    assert!(plan.collect(Some(&batches), &budget).is_err());
    assert_eq!(budget.usage(), (0, 0));
}

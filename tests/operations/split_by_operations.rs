//! The upstream `split_by` operation: a per-original-row typed text
//! list for Match-less Record Data — literal nonempty delimiters,
//! Rust `str::split` empty-element semantics, outer nulls for input
//! nulls, same-row case-sensitive membership consumption, and
//! batch-level `List<Utf8>` projection shared by Check evaluation
//! and Output Variables.

use crate::common::*;
use arrow_schema::DataType;
use core_rs::{Budget, CheckOutcome, ExecutionStatus, operations};

fn eval_ds(yaml: &str, batches: &[arrow_array::RecordBatch]) -> TestReport {
    evaluate_yaml(yaml, "ds.xpt", batches, "DS", None, &Budget::default())
}

fn input_batch(rows: &[Option<&str>]) -> arrow_array::RecordBatch {
    batch(
        schema(&[("PPSPEC", DataType::Utf8, true)]),
        vec![("PPSPEC", utf8(rows))],
    )
}

fn pair_batch(rows: &[(Option<&str>, Option<&str>)]) -> Vec<arrow_array::RecordBatch> {
    table(
        schema(&[
            ("PPSPEC", DataType::Utf8, true),
            ("CELL", DataType::Utf8, true),
        ]),
        vec![
            (
                "PPSPEC",
                utf8(&rows.iter().map(|row| row.0).collect::<Vec<_>>()),
            ),
            (
                "CELL",
                utf8(&rows.iter().map(|row| row.1).collect::<Vec<_>>()),
            ),
        ],
    )
}

fn rule(operations: &str, check: &str, outputs: &str) -> String {
    format!(
        "Core:\n  Id: TESTSPLIT\n  Version: \"1\"\n  Status: Draft\n\
         Description: a split_by test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [DS]\n\
         Outcome:\n  Message: value mismatch\n{outputs}\
         Operations:\n{operations}\
         Check:\n{check}",
        operations = operations,
        check = check,
        outputs = outputs,
    )
}

const SPLIT_OPS: &str = concat!(
    "  - id: $parts\n",
    "    operator: split_by\n",
    "    name: PPSPEC\n",
    "    delimiter: \";\"\n",
);
const MEMBERSHIP_CHECK: &str =
    "  all:\n    - name: CELL\n      operator: is_not_contained_by\n      value: $parts\n";

// ---------------------------------------------------------------------------
// Standalone scan
// ---------------------------------------------------------------------------

#[test]
fn standalone_split_preserves_order_duplicates_and_empty_elements() {
    let batches = vec![input_batch(&[
        Some("A;;A"),
        Some(""),
        None,
        Some(";A;"),
        Some("A;A"),
    ])];
    let column = operations::split_by(&batches, "PPSPEC", ";", &Budget::default()).unwrap();
    assert_eq!(
        column.values(),
        &[
            Some(vec!["A".to_string(), String::new(), "A".to_string()]),
            Some(vec![String::new()]),
            None,
            Some(vec![String::new(), "A".to_string(), String::new()]),
            Some(vec!["A".to_string(), "A".to_string()]),
        ]
    );
}

#[test]
fn standalone_split_uses_literal_multicharacter_unicode_delimiters() {
    let batches = vec![input_batch(&[Some("α🦀μβ🦀μ🦀μγ"), Some("x🦀y")])];
    let column = operations::split_by(&batches, "PPSPEC", "🦀μ", &Budget::default()).unwrap();
    assert_eq!(
        column.values(),
        &[
            Some(vec![
                "α".to_string(),
                "β".to_string(),
                String::new(),
                "γ".to_string()
            ]),
            Some(vec!["x🦀y".to_string()]),
        ]
    );
}

#[test]
fn standalone_split_accepts_large_utf8_and_treats_dot_as_literal() {
    let batches = table(
        schema(&[("PPSPEC", DataType::LargeUtf8, true)]),
        vec![("PPSPEC", large_utf8(&[Some("axb"), Some("a.b")]))],
    );
    let column = operations::split_by(&batches, "PPSPEC", ".", &Budget::default()).unwrap();
    assert_eq!(
        column.values(),
        &[
            Some(vec!["axb".to_string()]),
            Some(vec!["a".to_string(), "b".to_string()]),
        ]
    );
}

#[test]
fn standalone_split_concatenates_batches_in_row_order() {
    let batches = vec![
        input_batch(&[Some("a;x"), None]),
        input_batch(&[Some("b;x"), Some("")]),
    ];
    let column = operations::split_by(&batches, "PPSPEC", ";", &Budget::default()).unwrap();
    let firsts: Vec<Option<&str>> = column
        .values()
        .iter()
        .map(|value| {
            value
                .as_ref()
                .and_then(|parts| parts.first().map(String::as_str))
        })
        .collect();
    assert_eq!(firsts, [Some("a"), None, Some("b"), Some("")]);
}

#[test]
fn empty_delimiter_is_a_definition_error() {
    let batches = vec![input_batch(&[Some("a")])];
    let error = match operations::split_by(&batches, "PPSPEC", "", &Budget::default()) {
        Ok(_) => panic!("an empty delimiter must not evaluate"),
        Err(error) => error,
    };
    assert!(format!("{error:?}").contains("delimiter"), "{error:?}");
}

#[test]
fn standalone_zero_rows_still_binds_schema() {
    let empty = vec![input_batch(&[])];
    let column = operations::split_by(&empty, "PPSPEC", ";", &Budget::default()).unwrap();
    assert!(column.values().is_empty());
    assert!(operations::split_by(&empty, "ABSENT", ";", &Budget::default()).is_err());
}

#[test]
fn standalone_missing_and_nontext_columns_are_errors() {
    let batches = vec![input_batch(&[Some("a")])];
    assert!(operations::split_by(&batches, "ABSENT", ";", &Budget::default()).is_err());
    let numeric = table(
        schema(&[("N", DataType::Int64, true)]),
        vec![("N", int64(&[Some(1)]))],
    );
    assert!(operations::split_by(&numeric, "N", ";", &Budget::default()).is_err());
}

// ---------------------------------------------------------------------------
// Rule evaluation: same-row membership over original rows
// ---------------------------------------------------------------------------

fn membership_rule(outputs: &str) -> String {
    rule(SPLIT_OPS, MEMBERSHIP_CHECK, outputs)
}

#[test]
fn membership_compares_the_scalar_with_the_same_original_rows_list() {
    let yaml = membership_rule("");
    let batches = pair_batch(&[
        (Some("A;B"), Some("A")),   // pass: exact member
        (Some("A;B"), Some("C")),   // fail: absent member
        (Some("A;;A"), Some("")),   // fail: empty is not a member under negative membership
        (Some("A;B"), Some("A;B")), // fail: the unsplit whole is not a member
        (None, Some("A")),          // skip: outer null list
        (Some("A;B"), None),        // fail: a null scalar is not contained
    ]);
    let report = eval_ds(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![1, 2, 3, 5]);
}

#[test]
fn membership_is_case_and_whitespace_exact() {
    let yaml = membership_rule("");
    let batches = pair_batch(&[
        (Some("Alpha;beta"), Some("alpha")),
        (Some("A; B"), Some("B")),
        (Some("A; B"), Some(" B")),
    ]);
    let report = eval_ds(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    // Case and leading whitespace are significant; only row 2 matches.
    assert_eq!(rows, vec![0, 1]);
}

#[test]
fn membership_projects_each_batch_in_original_order() {
    let yaml = membership_rule("");
    let first = pair_batch(&[(Some("A;B"), Some("C")), (Some("A;B"), Some("A"))]);
    let second = pair_batch(&[(None, Some("C")), (Some("X;Y"), Some("Z"))]);
    let batches = vec![first[0].clone(), second[0].clone()];
    let report = eval_ds(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![0, 3]);
}

#[test]
fn a_missing_input_column_makes_membership_rows_skip() {
    let yaml = membership_rule("");
    let batches = table(
        schema(&[("CELL", DataType::Utf8, true)]),
        vec![("CELL", utf8(&[Some("A")]))],
    );
    let report = eval_ds(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
}

#[test]
fn a_nontext_input_column_is_an_evaluation_error() {
    let yaml = membership_rule("");
    let batches = table(
        schema(&[
            ("PPSPEC", DataType::Int64, true),
            ("CELL", DataType::Utf8, true),
        ]),
        vec![("PPSPEC", int64(&[Some(1)])), ("CELL", utf8(&[Some("A")]))],
    );
    let report = eval_ds(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(
        report
            .diagnostic()
            .expect("an evaluation diagnostic")
            .message
            .contains("unsupported type")
    );
}

// ---------------------------------------------------------------------------
// Output Variables
// ---------------------------------------------------------------------------

fn output_rule() -> String {
    rule(
        SPLIT_OPS,
        "  all:\n    - name: CELL\n      operator: equal_to\n      value: bad\n      value_is_literal: true\n",
        "  Output Variables:\n    - CELL\n    - $parts\n",
    )
}

#[test]
fn output_variables_distinguish_outer_nulls_from_lists() {
    let yaml = output_rule();
    let batches = pair_batch(&[
        (Some("A;;A"), Some("bad")),
        (None, Some("bad")),
        (Some(""), Some("bad")),
    ]);
    let report = eval_ds(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.record_findings().len(), 3);
    let value = |row: usize| {
        report.record_findings()[row]
            .values()
            .iter()
            .find(|value| value.name() == "$parts")
            .expect("the $parts output")
            .value()
    };
    let core_rs::OutputValue::StringList(first) = value(0) else {
        panic!("row 0 must carry a list output");
    };
    assert_eq!(
        first.values(),
        &["A".to_string(), String::new(), "A".to_string()]
    );
    assert_eq!(value(1), &core_rs::OutputValue::Null);
    let core_rs::OutputValue::StringList(empty) = value(2) else {
        panic!("row 2 must carry a list output");
    };
    assert_eq!(empty.values(), &[String::new()]);
}

#[test]
fn output_variables_project_multiple_batches_positionally() {
    let yaml = output_rule();
    let first = pair_batch(&[(Some("A;B"), Some("bad"))]);
    let second = pair_batch(&[(Some("C;D"), Some("bad"))]);
    let batches = vec![first[0].clone(), second[0].clone()];
    let report = eval_ds(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.record_findings().len(), 2);
    let second_value = report.record_findings()[1]
        .values()
        .iter()
        .find(|value| value.name() == "$parts")
        .expect("the $parts output")
        .value();
    let core_rs::OutputValue::StringList(list) = second_value else {
        panic!("row 1 must carry a list output");
    };
    assert_eq!(list.values(), &["C".to_string(), "D".to_string()]);
}

#[test]
fn dataset_sensitivity_projects_split_elements_with_their_rows() {
    let yaml = rule(
        SPLIT_OPS,
        MEMBERSHIP_CHECK,
        "  Output Variables:\n    - $parts\n",
    )
    .replace("Sensitivity: Record", "Sensitivity: Dataset");
    let batches = pair_batch(&[(Some("A;B"), Some("C")), (Some("A"), Some("A"))]);
    let report = eval_ds(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.failing_rows().len(), 1);
    let parts = finding
        .values()
        .iter()
        .find(|value| value.name() == "$parts")
        .expect("the $parts output");
    assert_eq!(parts.value(), "A, B");
    assert_eq!(parts.contributions().len(), 2);
    assert!(
        parts
            .contributions()
            .iter()
            .all(|contribution| contribution.rows()[0].global_row == 0)
    );
}

#[test]
fn dataset_output_orders_first_occurrence_by_element_position_and_deduplicates_rows() {
    let yaml = rule(
        SPLIT_OPS,
        MEMBERSHIP_CHECK,
        "  Output Variables:\n    - $parts\n",
    )
    .replace("Sensitivity: Record", "Sensitivity: Dataset");
    let batches = pair_batch(&[(Some("B;A;B"), Some("C"))]);
    let report = eval_ds(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let finding = report.dataset_finding().expect("a dataset finding");
    let parts = finding
        .values()
        .iter()
        .find(|value| value.name() == "$parts")
        .expect("the $parts output");
    assert_eq!(parts.value(), "B, A");
    assert_eq!(parts.contributions()[0].value(), "B");
    assert_eq!(parts.contributions()[0].rows().len(), 1);
    assert_eq!(parts.contributions()[1].value(), "A");
}

#[test]
fn dataset_output_reserves_list_cells_by_element_count() {
    let yaml = rule(
        SPLIT_OPS,
        MEMBERSHIP_CHECK,
        "  Output Variables:\n    - $parts\n",
    )
    .replace("Sensitivity: Record", "Sensitivity: Dataset");
    let input = std::iter::repeat_n("x", 20_000)
        .collect::<Vec<_>>()
        .join(";");
    let batches = pair_batch(&[(Some(input.as_str()), Some("C"))]);
    let budget = Budget::new(Some(1024 * 1024), None);
    let report = evaluate_yaml(&yaml, "ds.xpt", &batches, "DS", None, &budget);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.dataset_finding().is_none());
}

#[test]
fn output_for_a_missing_input_column_uses_the_absence_sentinel() {
    let yaml = output_rule();
    let batches = table(
        schema(&[("CELL", DataType::Utf8, true)]),
        vec![("CELL", utf8(&[Some("bad")]))],
    );
    let report = eval_ds(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let output = report.record_findings()[0]
        .values()
        .iter()
        .find(|value| value.name() == "$parts")
        .expect("the $parts output")
        .value();
    assert_eq!(
        output,
        &core_rs::OutputValue::Text("Not in dataset".to_string())
    );
}

// ---------------------------------------------------------------------------
// Definition admission and YAML/code-built equivalence
// ---------------------------------------------------------------------------

#[test]
fn an_empty_delimiter_is_a_rule_definition_error() {
    let yaml = rule(
        "  - id: $parts\n    operator: split_by\n    name: PPSPEC\n    delimiter: \"\"\n",
        MEMBERSHIP_CHECK,
        "",
    );
    let report = eval_ds(&yaml, &pair_batch(&[(Some("A"), Some("A"))]));
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(
        report
            .diagnostic()
            .expect("a definition diagnostic")
            .message
            .contains("delimiter")
    );
}

#[test]
fn a_split_by_with_matches_is_unsupported() {
    let yaml = rule(SPLIT_OPS, MEMBERSHIP_CHECK, "").replace(
        "Operations:\n",
        "Match Datasets:\n  - Name: DM\n    Keys:\n      - USUBJID\nOperations:\n",
    );
    let report = eval_ds(&yaml, &pair_batch(&[(Some("A"), Some("A"))]));
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert!(
        report
            .diagnostic()
            .expect("a definition diagnostic")
            .message
            .contains("Match Datasets")
    );
}

#[test]
fn yaml_and_code_built_declarations_evaluate_equivalently() {
    use core_rs::{DatasetEntry, Plan, Rule, RuleOperation, Sensitivity};
    let batches = pair_batch(&[
        (Some("A;B"), Some("C")),
        (Some("A;B"), Some("A")),
        (None, Some("C")),
    ]);
    let entries = [DatasetEntry::new("ds.xpt").with_domain("DS")];
    let built = Rule::record_data(
        Plan::all([Plan::is_not_contained_by_operation("CELL", "$parts", false)]),
        "value mismatch",
        Sensitivity::Record,
    )
    .with_operations(vec![RuleOperation::split_by("$parts", "PPSPEC", ";")]);
    let load = |_: &str| Ok::<_, String>(Some(batches.clone()));
    let submission = built
        .evaluate_on_submission(&entries, &Budget::default(), load)
        .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    let rows: Vec<usize> = submission.reports()[0]
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![0]);

    let yaml = membership_rule("");
    let yaml_report = eval_ds(&yaml, &batches);
    let yaml_rows: Vec<usize> = yaml_report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(yaml_rows, rows);
}

#[test]
fn a_noncanonical_input_name_is_a_definition_error() {
    let yaml = rule(
        "  - id: $parts\n    operator: split_by\n    name: parent_rel.Code\n    delimiter: \";\"\n",
        MEMBERSHIP_CHECK,
        "",
    );
    let report = eval_ds(&yaml, &pair_batch(&[(Some("A"), Some("A"))]));
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(
        report
            .diagnostic()
            .expect("a definition diagnostic")
            .message
            .contains("canonical")
    );
}

#[test]
fn prefixed_input_names_expand_against_the_target_domain() {
    let yaml = rule(
        "  - id: $parts\n    operator: split_by\n    name: --PART\n    delimiter: \";\"\n",
        "  all:\n    - name: CELL\n      operator: is_not_contained_by\n      value: $parts\n",
        "",
    );
    let batches = table(
        schema(&[
            ("DSPART", DataType::Utf8, true),
            ("CELL", DataType::Utf8, true),
        ]),
        vec![
            ("DSPART", utf8(&[Some("A;B")])),
            ("CELL", utf8(&[Some("C")])),
        ],
    );
    let report = eval_ds(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.record_findings().len(), 1);
}

// ---------------------------------------------------------------------------
// Reservation lifetime
// ---------------------------------------------------------------------------

#[test]
fn projection_reservation_is_charged_and_released() {
    let yaml = membership_rule("  Output Variables:\n    - $parts\n");
    let probe = Budget::default();
    let batches = pair_batch(&[(Some("A;;A"), Some("C")), (None, Some("C"))]);
    let report = evaluate_yaml(&yaml, "ds.xpt", &batches, "DS", None, &probe);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    drop(report);
    assert_eq!(probe.usage(), (0, 0));

    let zero = Budget::new(Some(1), None);
    let report = evaluate_yaml(&yaml, "ds.xpt", &batches, "DS", None, &zero);
    assert_eq!(report.status(), ExecutionStatus::Error);
    drop(report);
    assert_eq!(zero.usage(), (0, 0));
}

// ---------------------------------------------------------------------------
// T06: generalized same-row list membership and literal containment
// ---------------------------------------------------------------------------

fn generalized_rows() -> Vec<arrow_array::RecordBatch> {
    table(
        schema(&[
            ("PPSPEC", DataType::Utf8, true),
            ("CELL", DataType::Utf8, true),
        ]),
        vec![
            (
                "PPSPEC",
                utf8(&[
                    Some("A;B"),
                    Some(""),
                    None,
                    Some("A;A"),
                    Some("A;"),
                    Some("B"),
                ]),
            ),
            (
                "CELL",
                utf8(&[
                    Some("A"),
                    Some(""),
                    Some("A"),
                    Some("B"),
                    Some(""),
                    Some("C"),
                ]),
            ),
        ],
    )
}

fn rows_of(report: &TestReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect()
}

fn eval_generalized(check: &str) -> TestReport {
    eval_ds(&rule(SPLIT_OPS, check, ""), &generalized_rows())
}

#[test]
fn positive_same_row_membership_follows_the_split_truth_table() {
    let report = eval_generalized(
        "  all:\n    - name: CELL\n      operator: is_contained_by\n      value: $parts\n",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    // Only row 0's non-empty `A` is a byte-exact member. Empty needles
    // are non-members even when the list contains an empty element,
    // and the outer-null row skips.
    assert_eq!(rows_of(&report), [0]);
}

#[test]
fn negative_same_row_membership_keeps_the_existing_truth_table() {
    let report = eval_generalized(MEMBERSHIP_CHECK);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // Rows 1, 3, 4, and 5 have no non-empty member equal to their
    // needle; row 2 skips on its outer-null list.
    assert_eq!(rows_of(&report), [1, 3, 4, 5]);
}

#[test]
fn split_contains_literal_is_byte_exact_and_empty_aware() {
    let contains_a = eval_generalized(
        "  all:\n    - name: $parts\n      operator: contains\n      value: A\n      value_is_literal: true\n",
    );
    assert_eq!(
        contains_a.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        contains_a.diagnostic()
    );
    assert_eq!(rows_of(&contains_a), [0, 3, 4]);

    let contains_empty = eval_generalized(
        "  all:\n    - name: $parts\n      operator: contains\n      value: \"\"\n      value_is_literal: true\n",
    );
    assert_eq!(rows_of(&contains_empty), [1, 4]);

    let does_not_contain_a = eval_generalized(
        "  all:\n    - name: $parts\n      operator: does_not_contain\n      value: A\n      value_is_literal: true\n",
    );
    assert_eq!(rows_of(&does_not_contain_a), [1, 5]);

    let does_not_contain_empty = eval_generalized(
        "  all:\n    - name: $parts\n      operator: does_not_contain\n      value: \"\"\n      value_is_literal: true\n",
    );
    assert_eq!(rows_of(&does_not_contain_empty), [0, 3, 5]);
}

#[test]
fn yaml_and_code_built_generalized_split_checks_evaluate_equivalently() {
    use core_rs::{DatasetEntry, Plan, Rule, RuleOperation, Sensitivity};
    let batches = generalized_rows();
    let entries = [DatasetEntry::new("ds.xpt").with_domain("DS")];
    let cases = [
        (
            "  all:\n    - name: CELL\n      operator: is_contained_by\n      value: $parts\n",
            Plan::is_contained_by_operation("CELL", "$parts", false),
        ),
        (
            "  all:\n    - name: CELL\n      operator: is_not_contained_by\n      value: $parts\n",
            Plan::is_not_contained_by_operation("CELL", "$parts", false),
        ),
        (
            "  all:\n    - name: $parts\n      operator: contains\n      value: A\n      value_is_literal: true\n",
            Plan::contains_grouped_operation("$parts", "A"),
        ),
        (
            "  all:\n    - name: $parts\n      operator: does_not_contain\n      value: \"\"\n      value_is_literal: true\n",
            Plan::does_not_contain_grouped_operation("$parts", ""),
        ),
    ];
    for (check, plan) in cases {
        let yaml_report = eval_generalized(check);
        let built = Rule::record_data(Plan::all([plan]), "value mismatch", Sensitivity::Record)
            .with_operations(vec![RuleOperation::split_by("$parts", "PPSPEC", ";")]);
        let load = |_: &str| Ok::<_, String>(Some(batches.clone()));
        let submission = built
            .evaluate_on_submission(&entries, &Budget::default(), load)
            .unwrap();
        assert_eq!(submission.status(), ExecutionStatus::Succeeded);
        let built_rows: Vec<usize> = submission.reports()[0]
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect();
        assert_eq!(rows_of(&yaml_report), built_rows, "{check}");
    }
}

#[test]
fn yaml_and_code_built_split_truth_tables_cover_every_constructible_cell() {
    use core_rs::{DatasetEntry, Plan, Rule, RuleOperation, Sensitivity};
    let inputs = [None, Some(""), Some("A;"), Some("A")];
    let needles = [None, Some(""), Some("A"), Some("B")];
    let mut input_cells = Vec::new();
    let mut needle_cells = Vec::new();
    let mut memberships = Vec::new();
    for input in inputs {
        let members: &[&str] = match input {
            None => &[],
            Some("") => &[""],
            Some("A;") => &["A", ""],
            Some("A") => &["A"],
            _ => unreachable!(),
        };
        for needle in needles {
            input_cells.push(input);
            needle_cells.push(needle);
            memberships
                .push(input.is_some() && matches!(needle, Some("A")) && members.contains(&"A"));
        }
    }
    let batches = table(
        schema(&[
            ("PPSPEC", DataType::Utf8, true),
            ("CELL", DataType::Utf8, true),
        ]),
        vec![
            ("PPSPEC", utf8(&input_cells)),
            ("CELL", utf8(&needle_cells)),
        ],
    );
    let entries = [DatasetEntry::new("ds.xpt").with_domain("DS")];
    let evaluate_built = |plan: Plan| {
        let built = Rule::record_data(Plan::all([plan]), "value mismatch", Sensitivity::Record)
            .with_operations(vec![RuleOperation::split_by("$parts", "PPSPEC", ";")]);
        let load = |_: &str| Ok::<_, String>(Some(batches.clone()));
        let submission = built
            .evaluate_on_submission(&entries, &Budget::default(), load)
            .unwrap();
        assert_eq!(submission.status(), ExecutionStatus::Succeeded);
        submission.reports()[0]
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>()
    };
    let yaml_rows = |check: String| {
        let report = eval_ds(&rule(SPLIT_OPS, &check, ""), &batches);
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{check}: {:?}",
            report.diagnostic()
        );
        rows_of(&report)
    };
    let row_count = input_cells.len();
    for (operator, positive) in [("is_contained_by", true), ("is_not_contained_by", false)] {
        let check =
            format!("  all:\n    - name: CELL\n      operator: {operator}\n      value: $parts\n");
        let expected = (0..row_count)
            .filter(|row| input_cells[*row].is_some() && memberships[*row] == positive)
            .collect::<Vec<_>>();
        let plan = if positive {
            Plan::is_contained_by_operation("CELL", "$parts", false)
        } else {
            Plan::is_not_contained_by_operation("CELL", "$parts", false)
        };
        assert_eq!(yaml_rows(check.clone()), expected, "yaml {operator}");
        assert_eq!(evaluate_built(plan), expected, "built {operator}");
    }
    for literal in ["", "A", "B"] {
        for (operator, negated) in [("contains", false), ("does_not_contain", true)] {
            let check = format!(
                "  all:\n    - name: $parts\n      operator: {operator}\n      value: {literal:?}\n      value_is_literal: true\n"
            );
            let expected = (0..row_count)
                .filter(|row| {
                    let members: &[&str] = match input_cells[*row] {
                        None => return false,
                        Some("") => &[""],
                        Some("A;") => &["A", ""],
                        Some("A") => &["A"],
                        _ => unreachable!(),
                    };
                    members.contains(&literal) != negated
                })
                .collect::<Vec<_>>();
            let plan = if negated {
                Plan::does_not_contain_grouped_operation("$parts", literal)
            } else {
                Plan::contains_grouped_operation("$parts", literal)
            };
            assert_eq!(
                yaml_rows(check.clone()),
                expected,
                "yaml {operator} {literal:?}"
            );
            assert_eq!(
                evaluate_built(plan),
                expected,
                "built {operator} {literal:?}"
            );
        }
    }
}

//! The upstream `map` operation: a per-original-row typed text result
//! for Match-less Record Data — exact key-cell matching, a keyless
//! constant assignment, typed nulls for unmatched tuples and null key
//! cells, definition errors for malformed lookups, indeterminacy for
//! physically absent key columns, and batch-level projection shared
//! by Check evaluation and Output Variables.

use crate::common::*;
use arrow_schema::DataType;
use core_rs::{Budget, CheckOutcome, ExecutionStatus, operations};

fn eval_ds(yaml: &str, batches: &[arrow_array::RecordBatch]) -> TestReport {
    evaluate_yaml(yaml, "ds.xpt", batches, "DS", None, &Budget::default())
}

fn usubjid_batch(rows: &[Option<&str>]) -> arrow_array::RecordBatch {
    batch(
        schema(&[("USUBJID", DataType::Utf8, true)]),
        vec![("USUBJID", utf8(rows))],
    )
}

const MAP_OPS: &str = concat!(
    "  - id: $mapped\n",
    "    operator: map\n",
    "    map:\n",
    "      - USUBJID: s1\n",
    "        output: one\n",
    "      - USUBJID: s2\n",
    "        output: two\n",
);

fn rule(check: &str, outputs: &str) -> String {
    format!(
        "Core:\n  Id: TESTMAP\n  Version: \"1\"\n  Status: Draft\n\
         Description: a map test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [DS]\n\
         Outcome:\n  Message: value mismatch\n  Output Variables:\n{outputs}\
         Operations:\n{ops}\
         Check:\n{check}",
        ops = MAP_OPS,
        check = check,
        outputs = outputs,
    )
}

const ROW_CHECK: &str = "  any:\n    - name: $mapped\n      operator: equal_to\n      value: one\n      value_is_literal: true\n    - name: $mapped\n      operator: equal_to\n      value: two\n      value_is_literal: true\n";
const ROW_OUTPUTS: &str = "    - $mapped\n";

// ---------------------------------------------------------------------------
// Standalone scan
// ---------------------------------------------------------------------------

#[test]
fn standalone_map_matches_exactly_and_orders_by_row() {
    let batches = vec![usubjid_batch(&[Some("s2"), Some("s1"), Some("s9"), None])];
    let entries = vec![
        operations::MapEntry::new(
            vec![("USUBJID".to_string(), "s1".to_string())],
            "one".to_string(),
        ),
        operations::MapEntry::new(
            vec![("USUBJID".to_string(), "s2".to_string())],
            "two".to_string(),
        ),
    ];
    let column = operations::map(&batches, &entries, &Budget::default()).unwrap();
    assert_eq!(
        column.values(),
        &[Some("two".to_string()), Some("one".to_string()), None, None]
    );
}

#[test]
fn standalone_map_constant_assignment_covers_every_row() {
    let batches = vec![usubjid_batch(&[Some("s1"), None])];
    let entries = vec![operations::MapEntry::new(vec![], "fixed".to_string())];
    let column = operations::map(&batches, &entries, &Budget::default()).unwrap();
    assert_eq!(
        column.values(),
        &[Some("fixed".to_string()), Some("fixed".to_string())]
    );
}

#[test]
fn standalone_map_matches_multiple_keys_exactly() {
    let batches = vec![batch(
        schema(&[
            ("parent_entity", DataType::Utf8, true),
            ("parent_rel.Code", DataType::Utf8, true),
        ]),
        vec![
            (
                "parent_entity",
                utf8(&[Some("Timing"), Some("Timing"), Some("timing")]),
            ),
            (
                "parent_rel.Code",
                utf8(&[Some("type"), Some("relativeToFrom"), Some("type")]),
            ),
        ],
    )];
    let entries = vec![
        operations::MapEntry::new(
            vec![
                ("parent_entity".to_string(), "Timing".to_string()),
                ("parent_rel.Code".to_string(), "type".to_string()),
            ],
            "C201264".to_string(),
        ),
        operations::MapEntry::new(
            vec![
                ("parent_entity".to_string(), "Timing".to_string()),
                ("parent_rel.Code".to_string(), "relativeToFrom".to_string()),
            ],
            "C201265".to_string(),
        ),
    ];
    let column = operations::map(&batches, &entries, &Budget::default()).unwrap();
    assert_eq!(
        column.values(),
        &[
            Some("C201264".to_string()),
            Some("C201265".to_string()),
            None,
        ]
    );
}

#[test]
fn multiple_keyless_items_are_a_definition_error() {
    let batches = vec![usubjid_batch(&[Some("s1")])];
    let entries = vec![
        operations::MapEntry::new(vec![], "one".to_string()),
        operations::MapEntry::new(vec![], "two".to_string()),
    ];
    let error = match operations::map(&batches, &entries, &Budget::default()) {
        Ok(_) => panic!("multiple keyless items must not evaluate"),
        Err(error) => error,
    };
    assert!(
        format!("{error:?}").contains("shared key column set"),
        "{error:?}"
    );
}

#[test]
fn repeated_key_columns_are_a_definition_error() {
    let batches = vec![usubjid_batch(&[Some("s1")])];
    let entries = vec![operations::MapEntry::new(
        vec![
            ("USUBJID".to_string(), "s1".to_string()),
            ("USUBJID".to_string(), "s2".to_string()),
        ],
        "one".to_string(),
    )];
    let error = match operations::map(&batches, &entries, &Budget::default()) {
        Ok(_) => panic!("repeated key columns must not evaluate"),
        Err(error) => error,
    };
    assert!(
        format!("{error:?}").contains("repeats key column"),
        "{error:?}"
    );
}

#[test]
fn duplicate_conditions_ignore_key_declaration_order() {
    let batches = vec![usubjid_batch(&[Some("s1")])];
    let entries = vec![
        operations::MapEntry::new(
            vec![
                ("A".to_string(), "x".to_string()),
                ("B".to_string(), "y".to_string()),
            ],
            "one".to_string(),
        ),
        operations::MapEntry::new(
            vec![
                ("B".to_string(), "y".to_string()),
                ("A".to_string(), "x".to_string()),
            ],
            "two".to_string(),
        ),
    ];
    let error = match operations::map(&batches, &entries, &Budget::default()) {
        Ok(_) => panic!("reordered duplicate conditions must not evaluate"),
        Err(error) => error,
    };
    assert!(
        format!("{error:?}").contains("same key conditions"),
        "{error:?}"
    );
}

#[test]
fn standalone_map_binds_zero_row_schema_before_scanning() {
    let empty = vec![usubjid_batch(&[])];
    let entries = vec![operations::MapEntry::new(
        vec![("USUBJID".to_string(), "s1".to_string())],
        "one".to_string(),
    )];
    let column = operations::map(&empty, &entries, &Budget::default()).unwrap();
    assert!(column.values().is_empty());

    let missing = vec![operations::MapEntry::new(
        vec![("ABSENT".to_string(), "s1".to_string())],
        "one".to_string(),
    )];
    assert!(operations::map(&empty, &missing, &Budget::default()).is_err());
}

#[test]
fn standalone_map_requires_text_key_columns() {
    let batches = vec![batch(
        schema(&[("N", DataType::Int64, true)]),
        vec![("N", int64(&[Some(1)]))],
    )];
    let entries = vec![operations::MapEntry::new(
        vec![("N".to_string(), "1".to_string())],
        "x".to_string(),
    )];
    assert!(operations::map(&batches, &entries, &Budget::default()).is_err());
}

// ---------------------------------------------------------------------------
// Rule evaluation: Check consumption over original rows
// ---------------------------------------------------------------------------

#[test]
fn check_evaluates_per_original_row_in_row_order() {
    // The comparisons fire exactly on the rows mapping to "one" or
    // "two" — the s1 and s2 rows at positions 0 and 2; the unmatched
    // s9 row and the null-key row compare null and never fire.
    let yaml = rule(ROW_CHECK, ROW_OUTPUTS);
    let report = eval_ds(
        &yaml,
        &[usubjid_batch(&[Some("s1"), Some("s9"), Some("s2"), None])],
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![0, 2]);
}

#[test]
fn rule_evaluation_reads_exact_physical_key_names() {
    let yaml = simple_rule(
        concat!(
            "  - id: $mapped\n",
            "    operator: map\n",
            "    map:\n",
            "      - output: C201264\n",
            "        parent_entity: Timing\n",
            "        parent_rel.Code: type\n",
            "      - parent_entity: Timing\n",
            "        parent_rel.Code: relativeToFrom\n",
            "        output: C201265\n",
        ),
        "",
    )
    .replace(
        "operator: empty",
        "operator: equal_to\n      value: C201264\n      value_is_literal: true",
    );
    let input = batch(
        schema(&[
            ("parent_entity", DataType::Utf8, true),
            ("parent_rel.Code", DataType::Utf8, true),
        ]),
        vec![
            (
                "parent_entity",
                utf8(&[Some("Timing"), Some("Timing"), Some("timing")]),
            ),
            (
                "parent_rel.Code",
                utf8(&[Some("type"), Some("relativeToFrom"), Some("type")]),
            ),
        ],
    );
    let report = eval_ds(&yaml, &[input]);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![0]);
}

#[test]
fn prefixed_keys_expand_against_the_target_domain() {
    let yaml = simple_rule(
        concat!(
            "  - id: $mapped\n",
            "    operator: map\n",
            "    map:\n",
            "      - --SEQ: \"1\"\n",
            "        output: first\n",
        ),
        "",
    )
    .replace(
        "operator: empty",
        "operator: equal_to\n      value: first\n      value_is_literal: true",
    );
    let input = batch(
        schema(&[("DSSEQ", DataType::Utf8, true)]),
        vec![("DSSEQ", utf8(&[Some("1"), Some("2")]))],
    );
    let report = eval_ds(&yaml, &[input]);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![0]);
}

#[test]
fn constant_assignment_maps_every_row() {
    let yaml = simple_rule(
        "  - id: $mapped\n    operator: map\n    map:\n      - output: yes\n",
        "",
    )
    .replace(
        "operator: empty",
        "operator: equal_to\n      value: yes\n      value_is_literal: true",
    );
    let report = eval_ds(&yaml, &[usubjid_batch(&[Some("s1"), None])]);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    // Both rows — including the null-key one — carry the constant.
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![0, 1]);
}

#[test]
fn multi_batch_scan_projects_each_batch_in_order() {
    let yaml = rule(ROW_CHECK, ROW_OUTPUTS);
    let first = usubjid_batch(&[Some("s1"), Some("s9")]);
    let second = usubjid_batch(&[None, Some("s2")]);
    let report = eval_ds(&yaml, &[first, second]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    // Matched rows keep their original global row positions across
    // the batch boundary — no synthetic rows appear.
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![0, 3]);
}

#[test]
fn output_variables_carry_the_mapped_column_per_batch() {
    // The comparison fails the row whose mapped value is "two", so
    // that finding's output values include the projected `$mapped`
    // cell read positionally from its own batch.
    let yaml = rule(
        "  any:\n    - name: $mapped\n      operator: equal_to\n      value: two\n      value_is_literal: true\n",
        ROW_OUTPUTS,
    );
    let report = eval_ds(&yaml, &[usubjid_batch(&[Some("s2"), Some("s9")])]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 0);
    let mapped = findings[0]
        .values()
        .iter()
        .find(|value| value.name() == "$mapped")
        .expect("the $mapped output");
    assert_eq!(
        mapped.value(),
        &core_rs::OutputValue::Text("two".to_string())
    );
}

#[test]
fn dataset_sensitivity_projects_the_mapped_output_column() {
    let yaml = rule(
        "  any:\n    - name: $mapped\n      operator: equal_to\n      value: two\n      value_is_literal: true\n",
        ROW_OUTPUTS,
    )
    .replace("Sensitivity: Record", "Sensitivity: Dataset");
    let report = eval_ds(&yaml, &[usubjid_batch(&[Some("s2"), Some("s9")])]);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.failing_rows().len(), 1);
    let mapped = finding
        .values()
        .iter()
        .find(|value| value.name() == "$mapped")
        .expect("the $mapped output");
    assert_eq!(mapped.value(), "two");
    assert_eq!(mapped.contributions().len(), 1);
    assert_eq!(mapped.contributions()[0].rows()[0].global_row, 0);
}

#[test]
fn table_scalar_dataset_violation_projects_a_row_aligned_output() {
    let operations_yaml = concat!(
        "  - id: $null\n",
        "    operator: variable_is_null\n",
        "    name: A\n",
        "  - id: $mapped\n",
        "    operator: map\n",
        "    map:\n",
        "      - USUBJID: s1\n",
        "        output: one\n",
    );
    let yaml = simple_rule(operations_yaml, "  Output Variables:\n    - $mapped\n")
        .replace("Sensitivity: Record", "Sensitivity: Dataset")
        .replace(
            "  any:\n    - name: $mapped\n      operator: empty\n",
            "  all:\n    - name: $null\n      operator: equal_to\n      value: true\n",
        );
    let batches = vec![batch(
        schema(&[
            ("A", DataType::Utf8, true),
            ("USUBJID", DataType::Utf8, true),
        ]),
        vec![("A", utf8(&[None])), ("USUBJID", utf8(&[Some("s1")]))],
    )];
    let report = eval_ds(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    let mapped = finding
        .values()
        .iter()
        .find(|value| value.name() == "$mapped")
        .expect("the $mapped output");
    assert_eq!(mapped.value(), "one");
}

#[test]
fn table_scalar_dataset_output_does_not_project_check_only_scalars() {
    let operations_yaml = concat!(
        "  - id: $mean\n",
        "    operator: mean\n",
        "    name: V\n",
        "  - id: $mapped\n",
        "    operator: map\n",
        "    map:\n",
        "      - USUBJID: match\n",
        "        output: one\n",
    );
    let yaml = simple_rule(operations_yaml, "  Output Variables:\n    - $mapped\n")
        .replace("Sensitivity: Record", "Sensitivity: Dataset")
        .replace(
            "  any:\n    - name: $mapped\n      operator: empty\n",
            "  all:\n    - name: $mean\n      operator: equal_to\n      value: 0\n",
        );
    let rows = 10_000;
    let batches = vec![batch(
        schema(&[
            ("V", DataType::Float64, true),
            ("USUBJID", DataType::Utf8, true),
        ]),
        vec![
            (
                "V",
                std::sync::Arc::new(arrow_array::Float64Array::from(vec![0.0; rows])),
            ),
            ("USUBJID", utf8(&vec![Some("other"); rows])),
        ],
    )];
    let budget = Budget::new(Some(140_000), None);
    let report = evaluate_yaml(&yaml, "ds.xpt", &batches, "DS", None, &budget);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
}

#[test]
fn table_scalar_dataset_violation_marks_an_indeterminate_row_output_absent() {
    let operations_yaml = concat!(
        "  - id: $null\n",
        "    operator: variable_is_null\n",
        "    name: A\n",
        "  - id: $mapped\n",
        "    operator: map\n",
        "    map:\n",
        "      - MISSING: s1\n",
        "        output: one\n",
    );
    let yaml = simple_rule(operations_yaml, "  Output Variables:\n    - $mapped\n")
        .replace("Sensitivity: Record", "Sensitivity: Dataset")
        .replace(
            "  any:\n    - name: $mapped\n      operator: empty\n",
            "  all:\n    - name: $null\n      operator: equal_to\n      value: true\n",
        );
    let batches = vec![batch(
        schema(&[("A", DataType::Utf8, true)]),
        vec![("A", utf8(&[None]))],
    )];
    let report = eval_ds(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    let finding = report.dataset_finding().expect("a dataset finding");
    let mapped = finding
        .values()
        .iter()
        .find(|value| value.name() == "$mapped")
        .expect("the $mapped output");
    assert_eq!(mapped.value(), "Not in dataset");
}

#[test]
fn output_variables_preserve_typed_nulls_for_unmatched_rows() {
    let yaml = rule(
        "  any:\n    - name: USUBJID\n      operator: equal_to\n      value: s9\n      value_is_literal: true\n",
        ROW_OUTPUTS,
    );
    let report = eval_ds(&yaml, &[usubjid_batch(&[Some("s1"), Some("s9")])]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 1);
    let mapped = findings[0]
        .values()
        .iter()
        .find(|value| value.name() == "$mapped")
        .expect("the $mapped output");
    assert_eq!(mapped.value(), &core_rs::OutputValue::Null);
}

// ---------------------------------------------------------------------------
// Definition errors
// ---------------------------------------------------------------------------

fn malformed_rule(map_yaml: &str) -> String {
    format!(
        "Core:\n  Id: TESTMAP\n  Version: \"1\"\n  Status: Draft\n\
         Description: a map test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [DS]\n\
         Outcome:\n  Message: value mismatch\n\
         Operations:\n  - id: $mapped\n    operator: map\n    map:\n{map_yaml}\
         Check:\n  any:\n    - name: $mapped\n      operator: empty\n",
        map_yaml = map_yaml,
    )
}

fn simple_rule(operations: &str, extra: &str) -> String {
    format!(
        "Core:\n  Id: TESTMAP\n  Version: \"1\"\n  Status: Draft\n\
         Description: a map test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [DS]\n\
         Outcome:\n  Message: value mismatch\n{extra}\
         Operations:\n{operations}\
         Check:\n  any:\n    - name: $mapped\n      operator: empty\n",
        operations = operations,
        extra = extra,
    )
}

#[test]
fn empty_map_is_a_definition_error() {
    let yaml = simple_rule("  - id: $mapped\n    operator: map\n    map: []\n", "");
    let report = eval_ds(&yaml, &[usubjid_batch(&[Some("s1")])]);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(
        report
            .diagnostic()
            .expect("a definition diagnostic")
            .message
            .contains("non-empty")
    );
}

#[test]
fn multiple_keyless_items_are_a_rule_definition_error() {
    let yaml = malformed_rule(concat!("      - output: one\n", "      - output: two\n",));
    let report = eval_ds(&yaml, &[usubjid_batch(&[Some("s1")])]);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(
        report
            .diagnostic()
            .expect("a definition diagnostic")
            .message
            .contains("shared key column set")
    );
}

#[test]
fn duplicate_key_conditions_are_a_definition_error() {
    let yaml = malformed_rule(concat!(
        "      - USUBJID: s1\n",
        "        output: one\n",
        "      - USUBJID: s1\n",
        "        output: two\n",
    ));
    let report = eval_ds(&yaml, &[usubjid_batch(&[Some("s1")])]);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(
        report
            .diagnostic()
            .expect("a definition diagnostic")
            .message
            .contains("same key conditions")
    );
}

#[test]
fn inconsistent_key_columns_are_a_definition_error() {
    let yaml = malformed_rule(concat!(
        "      - USUBJID: s1\n",
        "        output: one\n",
        "      - OTHER: s1\n",
        "        output: two\n",
    ));
    let report = eval_ds(&yaml, &[usubjid_batch(&[Some("s1")])]);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(
        report
            .diagnostic()
            .expect("a definition diagnostic")
            .message
            .contains("shared key column set")
    );
}

#[test]
fn a_declared_operation_id_is_an_unsupported_map_key() {
    let yaml = simple_rule(
        concat!(
            "  - id: $prior
",
            "    operator: map
",
            "    map:
",
            "      - USUBJID: s1
",
            "        output: one
",
            "  - id: $mapped
",
            "    operator: map
",
            "    map:
",
            "      - $prior: one
",
            "        output: two
",
        ),
        "",
    );
    let report = eval_ds(&yaml, &[usubjid_batch(&[Some("s1")])]);
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    let diagnostic = report.diagnostic().expect("a definition diagnostic");
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(
        diagnostic.path.as_deref(),
        Some("Operations[1].map[0].$prior")
    );
}

#[test]
fn a_map_with_matches_is_unsupported() {
    let yaml = format!(
        "Core:\n  Id: TESTMAP\n  Version: \"1\"\n  Status: Draft\n\
         Description: a map test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [DS]\n\
         Outcome:\n  Message: value mismatch\n\
         Match Datasets:\n  - Name: DM\n    Keys:\n      - USUBJID\n\
         Operations:\n  - id: $mapped\n    operator: map\n    map:\n\
         \x20\x20\x20\x20\x20\x20- USUBJID: s1\n        output: one\n\
         Check:\n  any:\n    - name: $mapped\n      operator: empty\n"
    );
    let report = eval_ds(&yaml, &[usubjid_batch(&[Some("s1")])]);
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert!(
        report
            .diagnostic()
            .expect("a definition diagnostic")
            .message
            .contains("Match Datasets")
    );
}

// ---------------------------------------------------------------------------
// Indeterminacy
// ---------------------------------------------------------------------------

#[test]
fn a_missing_key_column_skips_the_rows() {
    let yaml = simple_rule(
        "  - id: $mapped\n    operator: map\n    map:\n      - MISSING: s1\n        output: one\n",
        "",
    )
    .replace(
        "operator: empty",
        "operator: equal_to\n      value: one\n      value_is_literal: true",
    );
    let report = eval_ds(&yaml, &[usubjid_batch(&[Some("s1")])]);
    // The missing column makes the operation indeterminate; the
    // consuming leaf skips every row rather than fabricating nulls.
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
}

// ---------------------------------------------------------------------------
// Reservation lifetime
// ---------------------------------------------------------------------------

#[test]
fn unmatched_rows_do_not_reserve_the_largest_output_per_row() {
    let output = "x".repeat(64 * 1024);
    let entries = vec![operations::MapEntry::new(
        vec![("USUBJID".to_string(), "match".to_string())],
        output.clone(),
    )];
    let batches = vec![usubjid_batch(&vec![Some("other"); 10_000])];
    let budget = Budget::new(Some(1024 * 1024), None);
    let column = operations::map(&batches, &entries, &budget).unwrap();
    assert_eq!(column.values().len(), 10_000);
    drop(column);
    assert_eq!(budget.usage(), (0, 0));

    let operations_yaml = format!(
        "  - id: $mapped\n    operator: map\n    map:\n      - USUBJID: match\n        output: {output}\n"
    );
    let yaml = simple_rule(&operations_yaml, "").replace(
        "operator: empty",
        "operator: equal_to\n      value: unmatched\n      value_is_literal: true",
    );
    let budget = Budget::new(Some(1024 * 1024), None);
    let report = evaluate_yaml(&yaml, "ds.xpt", &batches, "DS", None, &budget);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    drop(report);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn projection_reservation_is_charged_and_released() {
    // The projected mapped column reserves before allocation: a
    // working budget too tight for the batch fails the evaluation
    // rather than over-allocating, and every reservation releases
    // when the report drops.
    let yaml = rule(
        "  any:\n    - name: $mapped\n      operator: equal_to\n      value: two\n      value_is_literal: true\n",
        ROW_OUTPUTS,
    );
    let probe = Budget::default();
    let batches = vec![
        usubjid_batch(&[Some("s2"), Some("s9")]),
        usubjid_batch(&[Some("s1"), Some("s2")]),
    ];
    let report = evaluate_yaml(&yaml, "ds.xpt", &batches, "DS", None, &probe);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.record_findings().len(), 2);
    drop(report);
    assert_eq!(probe.usage(), (0, 0));

    let zero = Budget::new(Some(1), None);
    let report = evaluate_yaml(&yaml, "ds.xpt", &batches, "DS", None, &zero);
    assert_eq!(report.status(), ExecutionStatus::Error);
    drop(report);
    assert_eq!(zero.usage(), (0, 0));
}

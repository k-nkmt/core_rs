//! Row-aligned `map`/`split_by` results consumed by presence,
//! membership, string, date, and regex leaves.

use crate::common::*;
use arrow_schema::DataType;
use core_rs::{Budget, CheckOutcome, ExecutionStatus};

fn eval_ds(yaml: &str, batches: &[arrow_array::RecordBatch]) -> TestReport {
    evaluate_yaml(yaml, "ds.xpt", batches, "DS", None, &Budget::default())
}

fn rule(operations: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: TESTROWALIGN\n  Version: \"1\"\n  Status: Draft\n\
         Description: a row-aligned consumption test\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [DS]\n\
         Outcome:\n  Message: value mismatch\n\
         Operations:\n{operations}\
         Check:\n{check}"
    )
}

fn map_ops(first: &str, second: &str) -> String {
    format!(
        "  - id: $mapped\n    operator: map\n    map:\n      - USUBJID: s1\n        output: {first}\n      - USUBJID: s2\n        output: {second}\n"
    )
}

const SPLIT_OPS: &str = concat!(
    "  - id: $parts\n",
    "    operator: split_by\n",
    "    name: PPSPEC\n",
    "    delimiter: \";\"\n",
);

fn row_batch(
    subjects: &[Option<&str>],
    cell: &[Option<&str>],
    dtc: &[Option<&str>],
    parts: &[Option<&str>],
) -> Vec<arrow_array::RecordBatch> {
    table(
        schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("CELL", DataType::Utf8, true),
            ("DTC", DataType::Utf8, true),
            ("PPSPEC", DataType::Utf8, true),
        ]),
        vec![
            ("USUBJID", utf8(subjects)),
            ("CELL", utf8(cell)),
            ("DTC", utf8(dtc)),
            ("PPSPEC", utf8(parts)),
        ],
    )
}

fn base_rows() -> Vec<arrow_array::RecordBatch> {
    row_batch(
        &[Some("s1"), Some("s2"), Some("s3"), None],
        &[Some("ONE"), Some("tw"), Some("xx"), Some("xxone")],
        &[
            Some("2024-01-02"),
            Some("2024-01-02"),
            Some("2024-01-02"),
            Some("2024-01-02"),
        ],
        &[Some("A;B"), Some(""), None, Some("A;A")],
    )
}

fn failing_rows(report: &TestReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect()
}

fn eval_rows(yaml: &str, batches: &[arrow_array::RecordBatch]) -> Vec<usize> {
    let report = eval_ds(yaml, batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    failing_rows(&report)
}

#[test]
fn presence_consumes_mapped_and_split_rows() {
    let batches = base_rows();
    let empty_map = rule(
        &map_ops("one", "two"),
        "  all:\n    - name: $mapped\n      operator: empty\n",
    );
    assert_eq!(eval_rows(&empty_map, &batches), [2, 3]);
    let non_empty_map = rule(
        &map_ops("one", "two"),
        "  all:\n    - name: $mapped\n      operator: non_empty\n",
    );
    assert_eq!(eval_rows(&non_empty_map, &batches), [0, 1]);

    let empty_split = rule(
        SPLIT_OPS,
        "  all:\n    - name: $parts\n      operator: empty\n",
    );
    assert_eq!(eval_rows(&empty_split, &batches), [2]);
    let non_empty_split = rule(
        SPLIT_OPS,
        "  all:\n    - name: $parts\n      operator: non_empty\n",
    );
    assert_eq!(eval_rows(&non_empty_split, &batches), [0, 1, 3]);
}

#[test]
fn membership_consumes_left_mapped_and_split_operations() {
    let batches = base_rows();
    let positive = rule(
        &map_ops("one", "two"),
        "  all:\n    - name: $mapped\n      operator: is_contained_by\n      value: [one]\n",
    );
    assert_eq!(eval_rows(&positive, &batches), [0]);
    let negative = rule(
        &map_ops("one", "two"),
        "  all:\n    - name: $mapped\n      operator: is_not_contained_by\n      value: [one]\n",
    );
    assert_eq!(eval_rows(&negative, &batches), [1, 2, 3]);

    // List-valued `$parts` uses T02's element-wise membership: positive
    // fails when any real member belongs, negative when any real member
    // does not. Empty members and an outer null contribute no failure.
    let split_positive = rule(
        SPLIT_OPS,
        "  all:\n    - name: $parts\n      operator: is_contained_by\n      value: [A]\n",
    );
    assert_eq!(eval_rows(&split_positive, &batches), [0, 3]);
    let split_negative = rule(
        SPLIT_OPS,
        "  all:\n    - name: $parts\n      operator: is_not_contained_by\n      value: [A]\n",
    );
    assert_eq!(eval_rows(&split_negative, &batches), [0]);
}

#[test]
fn scalar_metadata_operations_feed_membership_even_on_zero_rows() {
    let operations = concat!(
        "  - id: $dataset_name\n",
        "    operator: extract_metadata\n",
        "    name: dataset_name\n",
    );
    let yaml = rule(
        operations,
        "  all:\n    - name: $dataset_name\n      operator: is_contained_by\n      value: [DS]\n",
    );
    let evaluate_named = |batches: &[arrow_array::RecordBatch]| {
        evaluate_yaml_entry_with_references(
            &yaml,
            core_rs::DatasetEntry::new("ds.xpt")
                .with_domain("DS")
                .with_name("ds"),
            batches,
            &core_rs::ReferenceData::default(),
            &Budget::default(),
        )
    };
    let report = evaluate_named(&base_rows());
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));

    let empty = row_batch(&[], &[], &[], &[]);
    let report = evaluate_named(&empty);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(report.record_findings().is_empty());
}

#[test]
fn undefined_or_wrong_grained_left_membership_operations_are_invalid() {
    let yaml = rule(
        &map_ops("one", "two"),
        "  all:\n    - name: $missing\n      operator: is_contained_by\n      value: [one]\n",
    );
    let report = eval_ds(&yaml, &base_rows());
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().expect("a definition diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert!(
        diagnostic
            .path
            .as_deref()
            .is_some_and(|path| path.ends_with(".name")),
        "{diagnostic:?}"
    );

    let yaml = rule(
        concat!(
            "  - id: $set\n    operator: distinct\n    name: CELL\n",
            "  - id: $mapped\n    operator: map\n    map:\n      - USUBJID: s1\n        output: one\n",
        ),
        "  all:\n    - name: $set\n      operator: is_contained_by\n      value: [one]\n",
    );
    let report = eval_ds(&yaml, &base_rows());
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().expect("a definition diagnostic").code,
        "invalid_definition"
    );
}

#[test]
fn mapped_text_feeds_string_checks_on_both_sides() {
    let batches = row_batch(
        &[Some("s1"), Some("s2"), Some("s1"), Some("s2")],
        &[Some("on"), Some("xx"), Some("xxon"), Some("tw")],
        &[Some(""), Some(""), Some(""), Some("")],
        &[Some(""), Some(""), Some(""), Some("")],
    );
    let cases: &[(&str, &[usize])] = &[
        (
            "  all:
    - name: CELL
      operator: equal_to_case_insensitive
      value: $mapped
",
            &[0, 3],
        ),
        (
            "  all:
    - name: CELL
      operator: prefix_not_equal_to
      prefix: 2
      value: $mapped
",
            &[1, 2],
        ),
        (
            "  all:
    - name: CELL
      operator: suffix_equal_to
      suffix: 2
      value: $mapped
",
            &[0, 2, 3],
        ),
        (
            "  all:
    - name: CELL
      operator: does_not_equal_string_part
      regex: (.*)
      value: $mapped
",
            &[1, 2],
        ),
        (
            "  all:
    - name: $mapped
      operator: starts_with
      value: on
      value_is_literal: true
",
            &[0, 2],
        ),
    ];
    for (check, expected) in cases {
        let yaml = rule(&map_ops("on", "tw"), check);
        assert_eq!(eval_rows(&yaml, &batches), *expected, "{check}");
    }
}

#[test]
fn mapped_text_feeds_date_checks_in_both_directions() {
    let batches = base_rows();
    let left = rule(
        &map_ops("2024-01-01", "2024-01-03"),
        "  all:\n    - name: $mapped\n      operator: date_less_than\n      value: DTC\n",
    );
    assert_eq!(eval_rows(&left, &batches), [0]);
    let right = rule(
        &map_ops("2024-01-01", "2024-01-03"),
        "  all:\n    - name: DTC\n      operator: date_greater_than\n      value: $mapped\n",
    );
    assert_eq!(eval_rows(&right, &batches), [0]);
}

#[test]
fn mapped_text_feeds_regex_positively_and_negatively() {
    let batches = base_rows();
    let positive = rule(
        &map_ops("one", "two"),
        "  all:\n    - name: $mapped\n      operator: matches_regex\n      value: ^one$\n",
    );
    assert_eq!(eval_rows(&positive, &batches), [0]);
    let negative = rule(
        &map_ops("one", "two"),
        "  all:\n    - name: $mapped\n      operator: not_matches_regex\n      value: ^one$\n",
    );
    assert_eq!(eval_rows(&negative, &batches), [1]);
}

#[test]
fn mapped_text_consumes_a_ct_list_membership_operation() {
    let ct = core_rs::CtMetadata::from_json(
        "sdtmct-2024-09-27",
        r#"{
            "version": "2024-09-27",
            "codelists": [{
                "conceptId": "C1",
                "submissionValue": "UNIT",
                "extensible": "false",
                "terms": [
                    {"conceptId": "T1", "submissionValue": "mg"},
                    {"conceptId": "T2", "submissionValue": "g"}
                ]
            }]
        }"#,
        &Budget::default(),
    )
    .expect("the CT fixture parses");
    let references = core_rs::ReferenceData::new()
        .with_ct_package(std::sync::Arc::new(ct))
        .expect("one CT package");
    let operations = concat!(
        "  - id: $mapped\n",
        "    operator: map\n",
        "    map:\n",
        "      - USUBJID: s1\n",
        "        output: mg\n",
        "      - USUBJID: s2\n",
        "        output: furlong\n",
        "  - id: $units\n",
        "    operator: codelist_terms\n",
        "    codelists: [UNIT]\n",
        "    level: term\n",
        "    returntype: value\n",
    );
    let yaml = rule(
        operations,
        "  all:\n    - name: $mapped\n      operator: is_not_contained_by\n      value: $units\n",
    );
    let batches = row_batch(
        &[Some("s1"), Some("s2"), Some("s3"), None],
        &[Some(""), Some(""), Some(""), Some("")],
        &[Some(""), Some(""), Some(""), Some("")],
        &[Some(""), Some(""), Some(""), Some("")],
    );
    let report = evaluate_yaml_with_references(
        &yaml,
        "ds.xpt",
        &batches,
        "DS",
        None,
        &references,
        &Budget::default(),
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    // s2 maps outside the CT list; null/unmatched map cells are not
    // members and violate negative membership as ordinary empty cells.
    assert_eq!(failing_rows(&report), [1, 2, 3]);
}

#[test]
fn yaml_and_code_built_rowaligned_consumers_evaluate_equivalently() {
    use core_rs::{
        DatasetEntry, DateComponent, DateOperand, Plan, Rule, RuleOperation, Sensitivity,
        StringOperand,
    };
    let batches = row_batch(
        &[Some("s1"), Some("s2"), Some("s1"), Some("s2")],
        &[Some("on"), Some("xx"), Some("xxon"), Some("tw")],
        &[
            Some("2024-01-02"),
            Some("2024-01-02"),
            Some("2024-01-02"),
            Some("2024-01-02"),
        ],
        &[Some(""), Some(""), Some(""), Some("")],
    );
    let entries = [DatasetEntry::new("ds.xpt").with_domain("DS")];
    let map_entries = vec![
        core_rs::operations::MapEntry::new(
            vec![("USUBJID".to_string(), "s1".to_string())],
            "on".to_string(),
        ),
        core_rs::operations::MapEntry::new(
            vec![("USUBJID".to_string(), "s2".to_string())],
            "tw".to_string(),
        ),
    ];
    let cases: Vec<(&str, Plan)> = vec![
        (
            "  all:\n    - name: $mapped\n      operator: non_empty\n",
            Plan::all([Plan::non_empty("$mapped")]),
        ),
        (
            "  all:\n    - name: $mapped\n      operator: is_contained_by\n      value: [on]\n",
            Plan::all([Plan::is_contained_by("$mapped", vec!["on".to_string()])]),
        ),
        (
            "  all:\n    - name: CELL\n      operator: equal_to_case_insensitive\n      value: $mapped\n",
            Plan::all([Plan::equal_to_case_insensitive(
                "CELL",
                StringOperand::Metadata("$mapped".to_string()),
            )]),
        ),
        (
            "  all:\n    - name: CELL\n      operator: prefix_not_equal_to\n      prefix: 2\n      value: $mapped\n",
            Plan::all([Plan::prefix_not_equal_to(
                "CELL",
                2,
                StringOperand::Metadata("$mapped".to_string()),
            )
            .unwrap()]),
        ),
        (
            "  all:\n    - name: CELL\n      operator: suffix_equal_to\n      suffix: 2\n      value: $mapped\n",
            Plan::all([Plan::suffix_equal_to(
                "CELL",
                2,
                StringOperand::Metadata("$mapped".to_string()),
            )
            .unwrap()]),
        ),
        (
            "  all:\n    - name: CELL\n      operator: does_not_equal_string_part\n      regex: (.*)\n      value: $mapped\n",
            Plan::all([Plan::does_not_equal_string_part(
                "CELL",
                "(.*)",
                StringOperand::Metadata("$mapped".to_string()),
            )
            .unwrap()]),
        ),
        (
            "  all:\n    - name: $mapped\n      operator: starts_with\n      value: on\n      value_is_literal: true\n",
            Plan::all([Plan::starts_with("$mapped", "on")]),
        ),
        (
            "  all:\n    - name: DTC\n      operator: date_greater_than\n      value: $mapped\n",
            Plan::all([Plan::date_greater_than(
                "DTC",
                DateOperand::Column("$mapped".to_string()),
                DateComponent::Auto,
            )
            .unwrap()]),
        ),
        (
            "  all:\n    - name: $mapped\n      operator: matches_regex\n      value: ^on$\n",
            Plan::all([Plan::matches_regex("$mapped", "^on$").unwrap()]),
        ),
        (
            "  all:\n    - name: $mapped\n      operator: not_matches_regex\n      value: ^on$\n",
            Plan::all([Plan::not_matches_regex("$mapped", "^on$").unwrap()]),
        ),
    ];
    for (check, plan) in cases {
        let yaml = rule(&map_ops("on", "tw"), check);
        let yaml_rows = eval_rows(&yaml, &batches);
        let built = Rule::record_data(plan, "value mismatch", Sensitivity::Record)
            .with_operations(vec![RuleOperation::map("$mapped", map_entries.clone())]);
        let load = |_: &str| Ok::<_, String>(Some(batches.clone()));
        let submission = built
            .evaluate_on_submission(&entries, &Budget::default(), load)
            .unwrap();
        assert_eq!(submission.status(), ExecutionStatus::Succeeded, "{check}");
        let built_rows: Vec<usize> = submission.reports()[0]
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect();
        assert_eq!(yaml_rows, built_rows, "{check}");
    }
}

#[test]
fn scalar_metadata_operations_feed_regex_even_on_zero_rows() {
    let yaml = rule(
        "  - id: $dataset_name\n    operator: extract_metadata\n    name: dataset_name\n",
        "  all:\n    - name: $dataset_name\n      operator: matches_regex\n      value: ^DS$\n",
    );
    let empty = row_batch(&[], &[], &[], &[]);
    let report = evaluate_yaml_entry_with_references(
        &yaml,
        core_rs::DatasetEntry::new("ds.xpt")
            .with_domain("DS")
            .with_name("ds"),
        &empty,
        &core_rs::ReferenceData::default(),
        &Budget::default(),
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
}

#[test]
fn row_mapped_text_does_not_feed_constant_dictionary_operands() {
    let yaml = rule(
        &map_ops("LLT", "PT"),
        concat!(
            "  all:\n",
            "    - name: CELL\n",
            "      operator: is_valid_loinc_code_reference\n",
            "      filter_attribute: version\n",
            "      filter_value: $mapped\n",
        ),
    );
    let report = eval_ds(&yaml, &base_rows());
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().expect("a definition diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert!(
        diagnostic
            .message
            .contains("which a text operand cannot consume"),
        "{diagnostic:?}"
    );
}

#[test]
fn contains_accepts_mapped_text_on_left_and_right() {
    let batches = base_rows();
    for (check, expected) in [
        (
            "  all:\n    - name: $mapped\n      operator: contains\n      value: on\n      value_is_literal: true\n",
            vec![0],
        ),
        (
            "  all:\n    - name: $mapped\n      operator: does_not_contain\n      value: on\n      value_is_literal: true\n",
            vec![1, 2, 3],
        ),
        (
            "  all:\n    - name: CELL\n      operator: contains\n      value: $mapped\n",
            vec![1],
        ),
        (
            "  all:\n    - name: CELL\n      operator: does_not_contain\n      value: $mapped\n",
            vec![0, 2, 3],
        ),
    ] {
        let yaml = rule(&map_ops("on", "tw"), check);
        assert_eq!(eval_rows(&yaml, &batches), expected, "{check}");
    }

    let entries = vec![
        core_rs::operations::MapEntry::new(
            vec![("USUBJID".to_string(), "s1".to_string())],
            "on".to_string(),
        ),
        core_rs::operations::MapEntry::new(
            vec![("USUBJID".to_string(), "s2".to_string())],
            "tw".to_string(),
        ),
    ];
    for plan in [
        core_rs::Plan::contains("$mapped", core_rs::StringOperand::Literal("on".to_string())),
        core_rs::Plan::contains(
            "CELL",
            core_rs::StringOperand::Metadata("$mapped".to_string()),
        ),
    ] {
        let built = core_rs::Rule::record_data(
            core_rs::Plan::all([plan]),
            "value mismatch",
            core_rs::Sensitivity::Record,
        )
        .with_operations(vec![core_rs::RuleOperation::map(
            "$mapped",
            entries.clone(),
        )]);
        let load = |_: &str| Ok::<_, String>(Some(batches.clone()));
        let submission = built
            .evaluate_on_submission(
                &[core_rs::DatasetEntry::new("ds.xpt").with_domain("DS")],
                &Budget::default(),
                load,
            )
            .unwrap();
        assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    }
}

#[test]
fn mapped_text_feeds_contains_on_both_sides_simultaneously() {
    let operations = concat!(
        "  - id: $mapped1\n    operator: map\n    map:\n      - USUBJID: s1\n        output: xonx\n      - USUBJID: s2\n        output: tw\n",
        "  - id: $mapped2\n    operator: map\n    map:\n      - USUBJID: s1\n        output: on\n      - USUBJID: s2\n        output: zz\n",
    );
    let yaml = rule(
        operations,
        "  all:\n    - name: $mapped1\n      operator: contains\n      value: $mapped2\n",
    );
    assert_eq!(eval_rows(&yaml, &base_rows()), [0]);

    let entries = |id_output: &[(&str, &str)]| {
        id_output
            .iter()
            .map(|(key, output)| {
                core_rs::operations::MapEntry::new(
                    vec![("USUBJID".to_string(), (*key).to_string())],
                    (*output).to_string(),
                )
            })
            .collect::<Vec<_>>()
    };
    let built = core_rs::Rule::record_data(
        core_rs::Plan::all([core_rs::Plan::contains(
            "$mapped1",
            core_rs::StringOperand::Metadata("$mapped2".to_string()),
        )]),
        "value mismatch",
        core_rs::Sensitivity::Record,
    )
    .with_operations(vec![
        core_rs::RuleOperation::map("$mapped1", entries(&[("s1", "xonx"), ("s2", "tw")])),
        core_rs::RuleOperation::map("$mapped2", entries(&[("s1", "on"), ("s2", "zz")])),
    ]);
    let batches = base_rows();
    let load = |_: &str| Ok::<_, String>(Some(batches.clone()));
    let submission = built
        .evaluate_on_submission(
            &[core_rs::DatasetEntry::new("ds.xpt").with_domain("DS")],
            &Budget::default(),
            load,
        )
        .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        submission.reports()[0]
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [0]
    );
}

#[test]
fn scalar_text_feeds_contains_right_operand() {
    let operations =
        "  - id: $dataset_name\n    operator: extract_metadata\n    name: dataset_name\n";
    let yaml = rule(
        operations,
        "  all:\n    - name: CELL\n      operator: contains\n      value: $dataset_name\n",
    );
    let batches = row_batch(
        &[Some("s1"), Some("s2")],
        &[Some("xDSx"), Some("plain")],
        &[Some("2024-01-02"), Some("2024-01-02")],
        &[Some(""), Some("")],
    );
    let report = evaluate_yaml_entry_with_references(
        &yaml,
        core_rs::DatasetEntry::new("ds.xpt")
            .with_domain("DS")
            .with_name("ds"),
        &batches,
        &core_rs::ReferenceData::default(),
        &Budget::default(),
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(failing_rows(&report), [0]);
}

#[test]
fn contains_rejects_a_set_right_operand_at_definition_time() {
    let yaml = rule(
        concat!(
            "  - id: $mapped\n    operator: map\n    map:\n      - USUBJID: s1\n        output: on\n",
            "  - id: $set\n    operator: distinct\n    name: CELL\n",
        ),
        "  all:\n    - name: $mapped\n      operator: contains\n      value: $set\n",
    );
    let report = eval_ds(&yaml, &base_rows());
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().expect("a definition diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert!(
        diagnostic
            .path
            .as_deref()
            .is_some_and(|path| path.ends_with(".value")),
        "{diagnostic:?}"
    );
}

#[test]
fn scalar_contains_needle_enforces_the_dynamic_like_length_limit() {
    let needle = "%".repeat(1_000_001);
    let batches = table(
        schema(&[
            ("CELL", DataType::Utf8, true),
            ("NEEDLE", DataType::Utf8, true),
        ]),
        vec![
            ("CELL", utf8(&[Some("abc")])),
            (
                "NEEDLE",
                std::sync::Arc::new(arrow_array::StringArray::from(vec![Some(needle.as_str())])),
            ),
        ],
    );
    let yaml = rule(
        "  - id: $needle\n    operator: max\n    name: NEEDLE\n",
        "  all:\n    - name: CELL\n      operator: contains\n      value: $needle\n",
    );
    let report = eval_ds(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().expect("an evaluation diagnostic");
    assert!(
        diagnostic.message.contains("1000000 step limit"),
        "{diagnostic:?}"
    );
}

#[test]
fn scalar_contains_needle_skips_compilation_when_left_cells_are_null_or_empty() {
    let needle = "%".repeat(1_000_001);
    let batches = table(
        schema(&[
            ("CELL", DataType::Utf8, true),
            ("NEEDLE", DataType::Utf8, true),
        ]),
        vec![
            ("CELL", utf8(&[None, Some("")])),
            (
                "NEEDLE",
                std::sync::Arc::new(arrow_array::StringArray::from(vec![
                    Some(needle.as_str()),
                    Some(needle.as_str()),
                ])),
            ),
        ],
    );
    let operations = "  - id: $needle\n    operator: max\n    name: NEEDLE\n";

    let contains = rule(
        operations,
        "  all:\n    - name: CELL\n      operator: contains\n      value: $needle\n",
    );
    let report = eval_ds(&contains, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert_eq!(failing_rows(&report), Vec::<usize>::new());

    let does_not_contain = rule(
        operations,
        "  all:\n    - name: CELL\n      operator: does_not_contain\n      value: $needle\n",
    );
    let report = eval_ds(&does_not_contain, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(failing_rows(&report), [0, 1]);
}

#[test]
fn scalar_contains_needle_shares_the_operation_result_allocation() {
    let needle = "a".repeat(1_000_000);
    let build_batches = |cell: Option<&str>| {
        table(
            schema(&[
                ("CELL", DataType::Utf8, true),
                ("NEEDLE", DataType::Utf8, true),
            ]),
            vec![
                ("CELL", utf8(&[cell])),
                (
                    "NEEDLE",
                    std::sync::Arc::new(arrow_array::StringArray::from(vec![Some(
                        needle.as_str(),
                    )])),
                ),
            ],
        )
    };
    let yaml = rule(
        "  - id: $needle\n    operator: max\n    name: NEEDLE\n",
        "  all:\n    - name: CELL\n      operator: contains\n      value: $needle\n",
    );

    let null_batches = build_batches(None);
    let budget = Budget::new(Some(1_024 * 1_024), None);
    let report = evaluate_yaml(&yaml, "ds.xpt", &null_batches, "DS", None, &budget);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    drop(report);
    assert_eq!(budget.usage(), (0, 0));

    let non_empty_batches = build_batches(Some("a"));
    let budget = Budget::new(Some(1_024 * 1_024), None);
    let report = evaluate_yaml(&yaml, "ds.xpt", &non_empty_batches, "DS", None, &budget);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(
        report
            .diagnostic()
            .is_some_and(|diagnostic| diagnostic.message.contains("working set capacity exceeded")),
        "{:?}",
        report.diagnostic()
    );
    drop(report);
    assert_eq!(budget.usage(), (0, 0));
}

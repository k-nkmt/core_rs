//! Standalone direct-column evaluation: chunk-boundary alignment,
//! sliced and nullable inputs, and scalar broadcast.

use crate::common::*;
use arrow_array::{Array, ArrayRef, RecordBatch};
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, DateComponent, DateOperand, EvaluationError,
    ExecutionStatus, LengthOperand, Operand, Plan, Rule, Sensitivity, StringOperand,
};
use std::collections::HashMap;
use std::sync::Arc;

fn collect(plan: &Plan) -> Vec<String> {
    tags(&plan.collect(None, &Budget::default()).unwrap())
}

fn outcome_chunks(plan: &Plan) -> Vec<arrow_array::StringArray> {
    plan.collect(None, &Budget::default())
        .unwrap()
        .chunks()
        .to_vec()
}

/// Sides may chunk at different boundaries — here two slices of one
/// buffer versus three of another. Alignment is by logical row
/// position, so spans split at either side's boundaries without
/// concatenation.
#[test]
fn direct_columns_align_across_unequal_chunk_boundaries() {
    // left: slices (0..2) and (2..4); right: slices (0..1), (1..3), (3..4).
    let left_base = utf8(&[Some("a"), Some("b"), Some("c"), Some("d"), Some("pad")]);
    let right_base = utf8(&[Some("a"), Some("x"), Some("c"), Some("y"), Some("pad")]);
    let left = Column::Chunks(vec![left_base.slice(0, 2), left_base.slice(2, 2)]);
    let right = Column::Chunks(vec![
        right_base.slice(0, 1),
        right_base.slice(1, 2),
        right_base.slice(3, 1),
    ]);
    let plan = Plan::equal_to(left, Operand::Column(right));
    let chunks = outcome_chunks(&plan);
    assert_eq!(
        chunks
            .iter()
            .flat_map(|chunk| chunk.iter().map(|v| v.unwrap().to_string()))
            .collect::<Vec<_>>(),
        ["fail", "pass", "fail", "pass"]
    );
    // Spans split at both sides' boundaries: (l0,r0), (l0,r1),
    // (l1,r1), (l1,r2) — four one-row outcome chunks.
    assert_eq!(chunks.len(), 4);
}

/// Empty chunks are skipped and chunk-boundary positions still align.
#[test]
fn direct_columns_skip_empty_chunks() {
    let left = Column::Chunks(vec![
        utf8(&[]),
        utf8(&[Some("a"), Some("b")]),
        utf8(&[]),
        utf8(&[Some("c")]),
    ]);
    let right = Column::Chunks(vec![
        utf8(&[Some("a")]),
        utf8(&[]),
        utf8(&[Some("y"), Some("c")]),
    ]);
    let plan = Plan::equal_to(left, Operand::Column(right));
    assert_eq!(collect(&plan), ["fail", "pass", "fail"]);
}

/// A scalar broadcasts across every non-empty left chunk; each chunk
/// produces its own outcome chunk.
#[test]
fn scalar_broadcasts_across_chunks() {
    let left = Column::Chunks(vec![
        utf8(&[]),
        utf8(&[Some("a"), Some("b")]),
        utf8(&[Some("a")]),
    ]);
    let plan = Plan::equal_to(left, scalar_utf8(Some("a")));
    let chunks = outcome_chunks(&plan);
    assert_eq!(chunks.len(), 2);
    assert_eq!(
        chunks
            .iter()
            .flat_map(|chunk| chunk.iter().map(|v| v.unwrap().to_string()))
            .collect::<Vec<_>>(),
        ["fail", "pass", "fail"]
    );
}

/// Sliced and nullable arrays keep their offsets and nulls; the engine
/// sees only the sliced windows.
#[test]
fn sliced_nullable_direct_arrays() {
    let left_base: ArrayRef = Arc::new(arrow_array::StringArray::from(vec![
        Some("pad"),
        Some("a"),
        None,
        Some("c"),
        Some("pad"),
    ]));
    let right_base: ArrayRef = Arc::new(arrow_array::StringArray::from(vec![
        Some("pad"),
        Some("a"),
        Some("b"),
        None,
        Some("pad"),
        Some("pad"),
    ]));
    // Windows of 3 rows with different leading offsets and nulls inside.
    let left = Column::Chunks(vec![left_base.slice(1, 3)]);
    let right = Column::Chunks(vec![right_base.slice(1, 3)]);
    let plan = Plan::equal_to(left, Operand::Column(right));
    // a vs a → fail; null vs b → one missing → pass; c vs null → pass.
    assert_eq!(collect(&plan), ["fail", "pass", "pass"]);
}

/// All-empty chunk lists produce a single empty, correctly typed
/// chunk; no scalar or conversion working bytes are reserved.
#[test]
fn empty_typed_direct_columns_yield_empty_outcome() {
    let left = Column::Chunks(vec![utf8(&[]), utf8(&[])]);
    let plan = Plan::equal_to(left, scalar_utf8(Some("a")));
    let outcome = plan.collect(None, &Budget::default()).unwrap();
    assert_eq!(outcome.chunks().len(), 1);
    assert_eq!(outcome.chunks()[0].len(), 0);
    assert_eq!(
        outcome.chunks()[0].data_type(),
        &arrow_schema::DataType::Utf8
    );

    // A zero-row evaluation never compiles scalar literals, so a
    // working limit of zero still succeeds with a non-empty scalar.
    let outcome = plan.collect(None, &Budget::new(Some(0), None)).unwrap();
    assert_eq!(outcome.chunks()[0].len(), 0);
}

/// All-null typed columns still compare: every row is absent.
#[test]
fn all_null_direct_columns() {
    let left = Column::Chunks(vec![utf8(&[None, None])]);
    let right = Column::Chunks(vec![utf8(&[None, Some("x")])]);
    let plan = Plan::not_equal_to(left, Operand::Column(right));
    // both absent → pass; left absent + right present → fail.
    assert_eq!(collect(&plan), ["pass", "fail"]);
}

fn collect_named(plan: &Plan, batches: &[RecordBatch]) -> Vec<String> {
    tags(&plan.collect(Some(batches), &Budget::default()).unwrap())
}

#[test]
fn value_presence_scans_named_columns_across_batches() {
    let fields = schema(&[("TXT", arrow_schema::DataType::Utf8, true)]);
    let batches = vec![
        batch(fields.clone(), vec![("TXT", utf8(&[Some("a"), None]))]),
        batch(fields.clone(), vec![("TXT", utf8(&[]))]),
        batch(fields.clone(), vec![("TXT", utf8(&[Some(""), Some("b")]))]),
    ];
    assert_eq!(
        collect_named(&Plan::empty("TXT"), &batches),
        ["pass", "fail", "fail", "pass"]
    );
    assert_eq!(
        collect_named(&Plan::non_empty("TXT"), &batches),
        ["fail", "pass", "pass", "fail"]
    );
}

#[test]
fn decimal_presence_distinguishes_null_from_zero() {
    let fields = schema(&[("NUM", arrow_schema::DataType::Decimal128(10, 2), true)]);
    let batches = table(
        fields,
        vec![(
            "NUM",
            Arc::new(
                arrow_array::Decimal128Array::from_iter([Some(0), Some(120), None])
                    .with_precision_and_scale(10, 2)
                    .unwrap(),
            ) as ArrayRef,
        )],
    );
    assert_eq!(
        collect_named(&Plan::empty("NUM"), &batches),
        ["pass", "pass", "fail"]
    );
    assert_eq!(
        collect_named(&Plan::non_empty("NUM"), &batches),
        ["fail", "fail", "pass"]
    );
}

#[test]
fn decimal_presence_rejects_negative_scale_before_scanning() {
    let fields = schema(&[("NUM", arrow_schema::DataType::Decimal128(2, -1), true)]);
    let batches = table(fields, vec![("NUM", decimal128(&[], 2, -1))]);
    let result = Plan::empty("NUM").collect(Some(&batches), &core_rs::Budget::default());
    assert!(matches!(
        result,
        Err(EvaluationError::IncompatibleTypes { .. } | EvaluationError::UnsupportedType { .. })
    ));
}

#[test]
fn presence_binds_a_missing_named_column() {
    let fields = schema(&[("TXT", arrow_schema::DataType::Utf8, true)]);
    let batches = table(fields, vec![("TXT", utf8(&[Some("a"), None]))]);
    assert_eq!(
        collect_named(&Plan::empty("MISSING"), &batches),
        ["skip", "skip"]
    );
    assert_eq!(
        collect_named(&Plan::non_empty("MISSING"), &batches),
        ["skip", "skip"]
    );
    assert_eq!(
        collect_named(&Plan::exists("MISSING"), &batches),
        ["pass", "pass"]
    );
    assert_eq!(
        collect_named(&Plan::not_exists("MISSING"), &batches),
        ["fail", "fail"]
    );
}

#[test]
fn schema_presence_ignores_null_cells() {
    let fields = schema(&[("TXT", arrow_schema::DataType::Utf8, true)]);
    let batches = table(fields, vec![("TXT", utf8(&[None, None]))]);
    assert_eq!(
        collect_named(&Plan::exists("TXT"), &batches),
        ["fail", "fail"]
    );
    assert_eq!(
        collect_named(&Plan::not_exists("TXT"), &batches),
        ["pass", "pass"]
    );
}

#[test]
fn presence_leaves_compose_in_boolean_groups() {
    let fields = schema(&[
        ("PCTPTREF", arrow_schema::DataType::Utf8, true),
        ("PCELTM", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = table(
        fields,
        vec![
            (
                "PCTPTREF",
                utf8(&[Some(""), Some("x"), Some("x"), Some("")]),
            ),
            ("PCELTM", utf8(&[Some(""), Some(""), Some("x"), Some("x")])),
        ],
    );
    let plan = Plan::all([Plan::empty("PCTPTREF"), Plan::non_empty("PCELTM")]);
    assert_eq!(
        collect_named(&plan, &batches),
        ["pass", "pass", "pass", "fail"]
    );
}

#[test]
fn presence_over_typed_zero_rows() {
    let fields = schema(&[("TXT", arrow_schema::DataType::Utf8, true)]);
    let batches = vec![batch(fields, vec![("TXT", utf8(&[]))])];
    for plan in [
        Plan::empty("TXT"),
        Plan::non_empty("TXT"),
        Plan::exists("TXT"),
        Plan::not_exists("TXT"),
        Plan::empty("MISSING"),
    ] {
        let outcome = plan.collect(Some(&batches), &Budget::default()).unwrap();
        assert_eq!(outcome.chunks().len(), 1);
        assert_eq!(outcome.chunks()[0].len(), 0);
        assert_eq!(
            outcome.chunks()[0].data_type(),
            &arrow_schema::DataType::Utf8
        );
    }
}

#[test]
fn zero_row_unsupported_type_rejects_value_presence_only() {
    let fields = schema(&[("DAY", arrow_schema::DataType::Date32, true)]);
    let days: ArrayRef = Arc::new(arrow_array::Date32Array::from(Vec::<i32>::new()));
    let batches = vec![batch(fields, vec![("DAY", days)])];
    let result = Plan::empty("DAY").collect(Some(&batches), &Budget::default());
    assert!(matches!(
        result,
        Err(EvaluationError::IncompatibleTypes { .. })
    ));
    let outcome = Plan::exists("DAY")
        .collect(Some(&batches), &Budget::default())
        .unwrap();
    assert_eq!(outcome.chunks()[0].len(), 0);
}

#[test]
fn regex_prefix_and_suffix_count_characters() {
    let fields = schema(&[("TXT", arrow_schema::DataType::Utf8, true)]);
    let batches = table(
        fields,
        vec![("TXT", utf8(&[Some("éxAB"), Some("é"), Some("xxAB"), None]))],
    );
    assert_eq!(
        collect_named(
            &Plan::prefix_matches_regex("TXT", "éx", 2).unwrap(),
            &batches
        ),
        ["fail", "pass", "pass", "pass"]
    );
    assert_eq!(
        collect_named(
            &Plan::suffix_matches_regex("TXT", "AB", 2).unwrap(),
            &batches
        ),
        ["fail", "pass", "fail", "pass"]
    );
}

#[test]
fn regex_pattern_and_width_reject_at_construction() {
    for result in [
        Plan::matches_regex("TXT", "("),
        Plan::prefix_matches_regex("TXT", "AB", 0),
        Plan::suffix_matches_regex("TXT", "AB", 0),
        Plan::matches_regex("TXT", r"(?x)a b"),
        Plan::matches_regex_case_insensitive("TXT", r"\012"),
        Plan::not_prefix_matches_regex_case_insensitive("TXT", "(a)(?(1)b|c)", 2),
    ] {
        assert!(matches!(
            result,
            Err(EvaluationError::InvalidDefinition { .. })
        ));
    }
}

#[test]
fn membership_fixed_list_semantics() {
    let fields = schema(&[("ARM", arrow_schema::DataType::Utf8, true)]);
    let batches = table(
        fields,
        vec![(
            "ARM",
            utf8(&[Some("Ab"), Some("AB"), Some("Ab "), Some(""), None]),
        )],
    );
    assert_eq!(
        collect_named(
            &Plan::is_contained_by("ARM", vec!["Ab".to_string()]),
            &batches
        ),
        ["fail", "pass", "pass", "pass", "pass"]
    );
    assert_eq!(
        collect_named(
            &Plan::is_not_contained_by_case_insensitive("ARM", vec!["ab".to_string()]),
            &batches
        ),
        ["pass", "pass", "fail", "fail", "fail"]
    );
    assert_eq!(
        collect_named(&Plan::is_contained_by("ARM", vec![]), &batches),
        ["pass", "pass", "pass", "pass", "pass"]
    );
    assert_eq!(
        collect_named(&Plan::is_not_contained_by("ARM", vec![]), &batches),
        ["fail", "fail", "fail", "fail", "fail"]
    );
}

#[test]
fn code_built_rule_rejects_empty_fixed_list() {
    let rule = Rule::record_data(
        Plan::all([Plan::is_contained_by("ARM", vec![])]),
        "m",
        Sensitivity::Record,
    );
    let report = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("lb")],
            &Budget::default(),
            |_| -> Result<Option<Vec<RecordBatch>>, String> {
                panic!("a rejected definition never loads a table")
            },
        )
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report
        .diagnostic()
        .expect("a rejection carries a diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0].value"));
}

#[test]
fn prefixed_regex_and_membership_expand_per_domain() {
    let rule = Rule::record_data(
        Plan::any([
            Plan::matches_regex("--FLAG", "AB").unwrap(),
            Plan::is_contained_by("--ARM", vec!["T".to_string()]),
        ]),
        "m",
        Sensitivity::Record,
    );
    let fields = schema(&[
        ("LBFLAG", arrow_schema::DataType::Utf8, true),
        ("LBARM", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = table(
        fields,
        vec![
            ("LBFLAG", utf8(&[Some("ABx"), Some("xx")])),
            ("LBARM", utf8(&[Some("X"), Some("T")])),
        ],
    );
    let report = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("lb").with_domain("LB")],
            &Budget::default(),
            move |_| Ok::<_, String>(Some(batches.clone())),
        )
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let report = &report.reports()[0];
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [0, 1]);
}

#[test]
fn case_insensitive_comparison_literal_and_column() {
    let fields = schema(&[
        ("LBSCAT", arrow_schema::DataType::Utf8, true),
        ("LBDECOD", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = table(
        fields,
        vec![
            (
                "LBSCAT",
                utf8(&[Some("INFECTIONS"), Some("OTHER"), None, Some("OTHER ")]),
            ),
            (
                "LBDECOD",
                utf8(&[
                    Some("infections"),
                    Some("INFECTIONS"),
                    Some(""),
                    Some("other"),
                ]),
            ),
        ],
    );
    assert_eq!(
        collect_named(
            &Plan::equal_to_case_insensitive(
                "LBSCAT",
                StringOperand::Column("LBDECOD".to_string()),
            ),
            &batches
        ),
        ["fail", "pass", "pass", "pass"]
    );
    assert_eq!(
        collect_named(
            &Plan::equal_to_case_insensitive("LBSCAT", StringOperand::Literal("OTHER".to_string()),),
            &batches
        ),
        ["pass", "fail", "pass", "pass"]
    );
    assert_eq!(
        collect_named(
            &Plan::not_equal_to_case_insensitive(
                "LBSCAT",
                StringOperand::Literal("NO GROWTH".to_string()),
            ),
            &batches
        ),
        ["fail", "fail", "fail", "fail"]
    );
}

#[test]
fn string_lengths_count_unicode_scalar_values() {
    let fields = schema(&[("TXT", arrow_schema::DataType::Utf8, true)]);
    let batches = table(
        fields,
        vec![(
            "TXT",
            utf8(&[Some("é😀"), Some("ab"), Some(""), None, Some("abcde")]),
        )],
    );
    assert_eq!(
        collect_named(&Plan::longer_than("TXT", 1).unwrap(), &batches),
        ["fail", "fail", "pass", "pass", "fail"]
    );
    assert_eq!(
        collect_named(&Plan::longer_than("TXT", 2).unwrap(), &batches),
        ["pass", "pass", "pass", "pass", "fail"]
    );
    assert_eq!(
        collect_named(&Plan::shorter_than("TXT", 1).unwrap(), &batches),
        ["pass", "pass", "fail", "pass", "pass"]
    );
    assert_eq!(
        collect_named(&Plan::shorter_than_or_equal_to("TXT", 4).unwrap(), &batches),
        ["fail", "fail", "fail", "pass", "pass"]
    );
}

#[test]
fn not_equal_length_threshold_and_column() {
    let fields = schema(&[
        ("LEFT", arrow_schema::DataType::Utf8, true),
        ("RIGHT", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = table(
        fields,
        vec![
            (
                "LEFT",
                utf8(&[Some("ab"), Some("ab"), Some("ab"), Some(""), None]),
            ),
            (
                "RIGHT",
                utf8(&[Some("ab"), Some("abc"), None, Some("ab"), Some("x")]),
            ),
        ],
    );
    assert_eq!(
        collect_named(
            &Plan::has_not_equal_length("LEFT", LengthOperand::Threshold(2)).unwrap(),
            &batches
        ),
        ["pass", "pass", "pass", "pass", "pass"]
    );
    assert_eq!(
        collect_named(
            &Plan::has_not_equal_length("LEFT", LengthOperand::Threshold(3)).unwrap(),
            &batches
        ),
        ["fail", "fail", "fail", "pass", "pass"]
    );
    assert_eq!(
        collect_named(
            &Plan::has_not_equal_length("LEFT", LengthOperand::Column("RIGHT".to_string()),)
                .unwrap(),
            &batches
        ),
        ["pass", "fail", "pass", "pass", "pass"]
    );
}

#[test]
fn affixes_and_length_reject_out_of_range_arguments() {
    assert!(matches!(
        Plan::longer_than("TXT", -1),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    assert!(matches!(
        Plan::shorter_than("TXT", -1),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    assert!(matches!(
        Plan::shorter_than_or_equal_to("TXT", -1),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    assert!(matches!(
        Plan::has_not_equal_length("TXT", LengthOperand::Threshold(i64::MAX as u64 + 1)),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    assert!(Plan::has_not_equal_length("TXT", LengthOperand::Threshold(i64::MAX as u64)).is_ok());
}

#[test]
fn date_comparisons_use_component_and_utc_instant() {
    let fields = schema(&[
        ("LEFT", arrow_schema::DataType::Utf8, true),
        ("RIGHT", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = table(
        fields,
        vec![
            (
                "LEFT",
                utf8(&[
                    Some("2023-02-25"),
                    Some("2023-02"),
                    Some("2023-02-25T10:00+02:00"),
                    Some("2024"),
                    None,
                    Some("bad"),
                    Some("bogus"),
                    None,
                ]),
            ),
            (
                "RIGHT",
                utf8(&[
                    Some("2023-02-25"),
                    Some("2023-02-10"),
                    Some("2023-02-25T08:00Z"),
                    Some("2023-12"),
                    Some("2023"),
                    None,
                    Some("also-bad"),
                    None,
                ]),
            ),
        ],
    );
    let right = DateOperand::Column("RIGHT".to_string());
    assert_eq!(
        collect_named(
            &Plan::date_equal_to("LEFT", right.clone(), DateComponent::Auto).unwrap(),
            &batches
        ),
        [
            "fail", "fail", "fail", "pass", "pass", "pass", "pass", "pass"
        ]
    );
    assert_eq!(
        collect_named(
            &Plan::date_not_equal_to("LEFT", right, DateComponent::Auto).unwrap(),
            &batches
        ),
        [
            "pass", "pass", "pass", "fail", "fail", "fail", "fail", "pass"
        ]
    );
    assert_eq!(
        collect_named(
            &Plan::date_greater_than(
                "LEFT",
                DateOperand::Literal("2021".to_string()),
                DateComponent::Year,
            )
            .unwrap(),
            &batches
        ),
        [
            "fail", "fail", "fail", "fail", "pass", "pass", "pass", "pass"
        ]
    );
    assert_eq!(
        collect_named(
            &Plan::date_less_than_or_equal_to(
                "LEFT",
                DateOperand::Literal("2023".to_string()),
                DateComponent::default(),
            )
            .unwrap(),
            &batches
        ),
        [
            "fail", "fail", "fail", "pass", "pass", "pass", "pass", "pass"
        ]
    );
}

#[test]
fn date_literal_rejects_before_collection() {
    for result in [
        Plan::date_equal_to(
            "LEFT",
            DateOperand::Literal("not a date".to_string()),
            DateComponent::Auto,
        ),
        Plan::date_less_than(
            "LEFT",
            DateOperand::Literal("".to_string()),
            DateComponent::Day,
        ),
        Plan::date_greater_than_or_equal_to(
            "LEFT",
            DateOperand::Literal("2023-02-30".to_string()),
            DateComponent::Auto,
        ),
    ] {
        assert!(matches!(
            result,
            Err(EvaluationError::InvalidDefinition { .. })
        ));
    }
    assert!(
        Plan::date_equal_to(
            "LEFT",
            DateOperand::Literal("2023".to_string()),
            DateComponent::Auto,
        )
        .is_ok()
    );
}

#[test]
fn date_validity_operators_cover_durations_and_intervals() {
    let fields = schema(&[("V", arrow_schema::DataType::Utf8, true)]);
    let durations = table(
        fields.clone(),
        vec![(
            "V",
            utf8(&[Some("P40Y"), Some("-P18Y"), Some("PT"), Some(""), None]),
        )],
    );
    assert_eq!(
        collect_named(&Plan::invalid_duration("V", false), &durations),
        ["pass", "fail", "fail", "fail", "pass"]
    );
    assert_eq!(
        collect_named(&Plan::invalid_duration("V", true), &durations),
        ["pass", "pass", "fail", "fail", "pass"]
    );
    let intervals = table(
        fields.clone(),
        vec![(
            "V",
            utf8(&[
                Some("2023-01/2023-02"),
                Some("P1D/2023-02-25"),
                Some("-P2"),
                Some(""),
                None,
            ]),
        )],
    );
    assert_eq!(
        collect_named(&Plan::invalid_date_interval("V"), &intervals),
        ["pass", "pass", "fail", "fail", "fail"]
    );
    let dates = table(
        fields,
        vec![(
            "V",
            utf8(&[
                Some("2023-02-25"),
                Some("2023-02"),
                Some("2023-02-30"),
                Some("2003-12/2004-01"),
                Some(""),
                None,
            ]),
        )],
    );
    assert_eq!(
        collect_named(&Plan::invalid_date("V"), &dates),
        ["pass", "pass", "fail", "pass", "fail", "fail"]
    );
    assert_eq!(
        collect_named(&Plan::is_complete_date("V"), &dates),
        ["fail", "pass", "pass", "pass", "pass", "pass"]
    );
    assert_eq!(
        collect_named(&Plan::is_incomplete_date("V"), &dates),
        ["pass", "fail", "fail", "fail", "fail", "fail"]
    );
}

#[test]
fn date_operators_reject_non_string_schema_on_typed_zero_rows() {
    let fields = schema(&[("N", arrow_schema::DataType::Int64, true)]);
    let batches = table(fields, vec![("N", int64(&[]))]);
    for plan in [
        Plan::invalid_date("N"),
        Plan::date_equal_to(
            "N",
            DateOperand::Literal("2023".to_string()),
            DateComponent::Auto,
        )
        .unwrap(),
    ] {
        assert!(plan.collect(Some(&batches), &Budget::default()).is_err());
    }
}

#[test]
fn prefixed_date_operands_expand_per_domain() {
    let rule = Rule::record_data(
        Plan::any([
            Plan::date_equal_to(
                "--A",
                DateOperand::Column("--B".to_string()),
                DateComponent::Auto,
            )
            .unwrap(),
            Plan::invalid_date("--C"),
        ]),
        "m",
        Sensitivity::Record,
    );
    let fields = schema(&[
        ("LBA", arrow_schema::DataType::Utf8, true),
        ("LBB", arrow_schema::DataType::Utf8, true),
        ("LBC", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = table(
        fields,
        vec![
            ("LBA", utf8(&[Some("2023-02-25"), Some("2020")])),
            ("LBB", utf8(&[Some("2023-02-25"), Some("2023")])),
            ("LBC", utf8(&[Some("ok"), Some("not a date")])),
        ],
    );
    let report = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("lb").with_domain("LB")],
            &Budget::default(),
            move |_| Ok::<_, String>(Some(batches.clone())),
        )
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let report = &report.reports()[0];
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [0, 1]);
}

#[test]
fn prefixed_string_operands_expand_per_domain() {
    let rule = Rule::record_data(
        Plan::any([
            Plan::equal_to_case_insensitive("--A", StringOperand::Column("--B".to_string())),
            Plan::has_not_equal_length("--X", LengthOperand::Column("--Y".to_string())).unwrap(),
        ]),
        "m",
        Sensitivity::Record,
    );
    let fields = schema(&[
        ("LBA", arrow_schema::DataType::Utf8, true),
        ("LBB", arrow_schema::DataType::Utf8, true),
        ("LBX", arrow_schema::DataType::Utf8, true),
        ("LBY", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = table(
        fields,
        vec![
            ("LBA", utf8(&[Some("Yes"), Some("no")])),
            ("LBB", utf8(&[Some("YES"), Some("yes")])),
            ("LBX", utf8(&[Some("ab"), Some("ab")])),
            ("LBY", utf8(&[Some("abc"), Some("abc")])),
        ],
    );
    let report = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("lb").with_domain("LB")],
            &Budget::default(),
            move |_| Ok::<_, String>(Some(batches.clone())),
        )
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let report = &report.reports()[0];
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [0, 1]);
}

#[test]
fn enumerated_series_orders_numeric_suffixes_not_schema() {
    let fields = schema(&[
        ("TSVAL10", arrow_schema::DataType::Utf8, true),
        ("TSVAL", arrow_schema::DataType::Utf8, true),
        ("TSVAL2", arrow_schema::DataType::Utf8, true),
        ("TSVALNF", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = table(
        fields,
        vec![
            ("TSVAL10", utf8(&[Some("x"), Some("x")])),
            ("TSVAL", utf8(&[Some("x"), Some("x")])),
            ("TSVAL2", utf8(&[None, Some("y")])),
            ("TSVALNF", utf8(&[Some("z"), Some("z")])),
        ],
    );
    assert_eq!(
        collect_named(&Plan::inconsistent_enumerated_columns("TSVAL"), &batches),
        ["fail", "pass"]
    );
}

#[test]
fn enumerated_series_ignores_unselected_types_and_rejects_selected() {
    let fields = schema(&[
        ("TSVAL", arrow_schema::DataType::Utf8, true),
        ("TSVAL1", arrow_schema::DataType::Utf8, true),
        ("TSVALNF", arrow_schema::DataType::Boolean, true),
    ]);
    let batches = table(
        fields,
        vec![
            ("TSVAL", utf8(&[Some("a"), None])),
            ("TSVAL1", utf8(&[Some("b"), Some("c")])),
            (
                "TSVALNF",
                Arc::new(arrow_array::BooleanArray::from(vec![
                    Some(true),
                    Some(false),
                ])),
            ),
        ],
    );
    assert_eq!(
        collect_named(&Plan::inconsistent_enumerated_columns("TSVAL"), &batches),
        ["pass", "fail"]
    );
    let int_fields = schema(&[
        ("RACE", arrow_schema::DataType::Utf8, true),
        ("RACE1", arrow_schema::DataType::Int64, true),
    ]);
    let int_batches = table(int_fields, vec![("RACE", utf8(&[])), ("RACE1", int64(&[]))]);
    assert!(
        Plan::inconsistent_enumerated_columns("RACE")
            .collect(Some(&int_batches), &Budget::default())
            .is_ok()
    );
    assert!(matches!(
        Plan::not_in_enumerated_columns("RACE", "X")
            .collect(Some(&int_batches), &Budget::default()),
        Err(EvaluationError::IncompatibleTypes { .. })
    ));
    let bad_fields = schema(&[
        ("TSVAL", arrow_schema::DataType::Utf8, true),
        ("TSVAL1", arrow_schema::DataType::Boolean, true),
    ]);
    let bad_batches = table(
        bad_fields,
        vec![
            ("TSVAL", utf8(&[])),
            (
                "TSVAL1",
                Arc::new(arrow_array::BooleanArray::from(Vec::<bool>::new())),
            ),
        ],
    );
    assert!(matches!(
        Plan::inconsistent_enumerated_columns("TSVAL")
            .collect(Some(&bad_batches), &Budget::default()),
        Err(EvaluationError::IncompatibleTypes { .. })
    ));
}

#[test]
fn enumerated_no_match_defaults_and_literal_matching() {
    let fields = schema(&[("OTHER", arrow_schema::DataType::Utf8, true)]);
    let batches = table(fields, vec![("OTHER", utf8(&[Some("x"), None]))]);
    assert_eq!(
        collect_named(&Plan::inconsistent_enumerated_columns("ZZZ"), &batches),
        ["pass", "pass"]
    );
    assert_eq!(
        collect_named(&Plan::not_in_enumerated_columns("ZZZ", "x"), &batches),
        ["fail", "fail"]
    );
    let fields = schema(&[
        ("RACE", arrow_schema::DataType::Utf8, true),
        ("RACE1", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = table(
        fields,
        vec![
            ("RACE", utf8(&[Some("black"), Some("BLACK"), None])),
            ("RACE1", utf8(&[None, None, Some("black")])),
        ],
    );
    assert_eq!(
        collect_named(&Plan::not_in_enumerated_columns("RACE", "BLACK"), &batches),
        ["fail", "pass", "fail"]
    );
    assert_eq!(
        collect_named(&Plan::not_in_enumerated_columns("RACE", ""), &batches),
        ["fail", "fail", "fail"]
    );
}

#[test]
fn prefixed_enumerated_names_expand_and_validate() {
    let rule = Rule::record_data(
        Plan::all([Plan::inconsistent_enumerated_columns("--TSVAL")]),
        "m",
        Sensitivity::Record,
    );
    let fields = schema(&[
        ("LBTSVAL", arrow_schema::DataType::Utf8, true),
        ("LBTSVAL1", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = table(
        fields,
        vec![
            ("LBTSVAL", utf8(&[None, Some("a")])),
            ("LBTSVAL1", utf8(&[Some("b"), Some("c")])),
        ],
    );
    let report = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("lb").with_domain("LB")],
            &Budget::default(),
            move |_| Ok::<_, String>(Some(batches.clone())),
        )
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let report = &report.reports()[0];
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [0]);
    for name in ["$op", "dataset_name", "bad name"] {
        let rule = Rule::record_data(
            Plan::all([Plan::inconsistent_enumerated_columns(name)]),
            "m",
            Sensitivity::Record,
        );
        let report = rule
            .evaluate_on_submission(
                &[DatasetEntry::new("lb")],
                &Budget::default(),
                |_| -> Result<Option<Vec<RecordBatch>>, String> {
                    panic!("a rejected definition never loads a table")
                },
            )
            .unwrap();
        assert_eq!(report.status(), ExecutionStatus::Error);
        let diagnostic = report
            .diagnostic()
            .expect("a rejection carries a diagnostic");
        assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0].name"));
    }
}

#[test]
fn table_checks_span_batches_and_compose_with_row_leaves() {
    let fields = schema(&[
        ("IETESTCD", arrow_schema::DataType::Utf8, true),
        ("TIVERS", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = vec![
        batch(
            fields.clone(),
            vec![
                ("IETESTCD", utf8(&[Some("EXCL09"), None])),
                ("TIVERS", utf8(&[Some("ORIGINAL"), Some("X")])),
            ],
        ),
        batch(
            fields.clone(),
            vec![("IETESTCD", utf8(&[])), ("TIVERS", utf8(&[]))],
        ),
        batch(
            fields.clone(),
            vec![
                ("IETESTCD", utf8(&[Some("EXCL09"), None])),
                ("TIVERS", utf8(&[Some("ORIGINAL"), Some("X")])),
            ],
        ),
    ];
    let unique = Plan::is_not_unique_set("IETESTCD", vec!["TIVERS".to_string()]);
    assert_eq!(
        collect_named(&unique, &batches),
        ["fail", "fail", "fail", "fail"]
    );
    let plan = Plan::all([unique, Plan::empty("IETESTCD")]);
    assert_eq!(
        collect_named(&plan, &batches),
        ["pass", "fail", "pass", "fail"]
    );
}

#[test]
fn code_built_table_checks_expand_prefixed_names() {
    let fields = schema(&[
        ("DOMAIN", arrow_schema::DataType::Utf8, true),
        ("TISEQ", arrow_schema::DataType::Utf8, true),
        ("TITESTCD", arrow_schema::DataType::Utf8, true),
        ("TIEND", arrow_schema::DataType::Utf8, true),
        ("TIGRP", arrow_schema::DataType::Utf8, true),
        ("TIORD", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = table(
        fields,
        vec![
            ("DOMAIN", utf8(&[Some("TI"), Some("TI"), Some("TI")])),
            ("TISEQ", utf8(&[Some("1"), Some("2"), Some("1")])),
            ("TITESTCD", utf8(&[Some("A"), Some("B"), Some("C")])),
            ("TIEND", utf8(&[Some(""), Some("x"), Some("y")])),
            ("TIGRP", utf8(&[Some("g"), Some("g"), Some("g")])),
            ("TIORD", utf8(&[Some("1"), Some("2"), Some("3")])),
        ],
    );
    let rule = Rule::record_data(
        Plan::any([
            Plan::is_not_unique_set("--SEQ", vec!["DOMAIN".to_string(), "--GRP".to_string()]),
            Plan::is_inconsistent_across_dataset(
                "--TESTCD",
                vec!["--SEQ".to_string()],
                false,
                Some(vec!["--GRP".to_string()]),
            )
            .unwrap(),
            Plan::empty_within_except_last_row("--END", "--GRP", Some("--ORD".to_string())),
        ]),
        "m",
        Sensitivity::Record,
    );
    let report = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ti").with_domain("TI")],
            &Budget::default(),
            {
                let batches = batches.clone();
                move |_| Ok::<_, String>(Some(batches.clone()))
            },
        )
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let rows: Vec<usize> = report.reports()[0]
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [0, 2]);

    let yaml = concat!(
        "Core:\n  Id: T\n  Version: \"1\"\n  Status: Draft\n",
        "Description: t\nExecutability: Fully Executable\n",
        "Authorities:\n  - Organization: CDISC\n",
        "Rule Type: Record Data\nSensitivity: Record\n",
        "Scope:\n  Classes:\n    Include: [ALL]\n",
        "  Domains:\n    Include: [ALL]\n",
        "Outcome:\n  Message: m\n",
        "Check:\n  any:\n",
        "    - name: \"--SEQ\"\n      operator: is_not_unique_set\n",
        "      value: [DOMAIN, \"--GRP\"]\n",
        "    - name: \"--TESTCD\"\n",
        "      operator: is_inconsistent_across_dataset\n",
        "      value: \"--SEQ\"\n",
        "      where_populated_columns: [\"--GRP\"]\n",
        "    - name: \"--END\"\n",
        "      operator: empty_within_except_last_row\n",
        "      value: \"--GRP\"\n      ordering: \"--ORD\"\n",
    );
    let report = evaluate_yaml(yaml, "ti", &batches, "TI", None, &Budget::default());
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [0, 2]);
}

#[test]
fn inconsistency_filters_conjoin() {
    let fields = schema(&[
        ("G", arrow_schema::DataType::Utf8, true),
        ("V", arrow_schema::DataType::Utf8, true),
        ("F", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = table(
        fields,
        vec![
            (
                "G",
                utf8(&[Some("g"), Some("g"), Some("g"), Some("g"), Some("h")]),
            ),
            (
                "V",
                utf8(&[Some("a"), Some("b"), Some("c"), None, Some("d")]),
            ),
            (
                "F",
                utf8(&[Some("x"), Some("x"), Some(""), Some("x"), Some("x")]),
            ),
        ],
    );
    let plan = Plan::is_inconsistent_across_dataset(
        "V",
        vec!["G".to_string()],
        true,
        Some(vec!["F".to_string()]),
    )
    .unwrap();
    assert_eq!(
        collect_named(&plan, &batches),
        ["fail", "fail", "pass", "pass", "pass"]
    );
}

#[test]
fn inconsistent_across_dataset_uses_present_keys() {
    let fields = schema(&[
        ("G", arrow_schema::DataType::Utf8, true),
        ("V", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = [batch(
        fields,
        vec![
            ("G", utf8(&[Some("g"), Some("g"), Some("h")])),
            ("V", utf8(&[Some("a"), Some("b"), Some("a")])),
        ],
    )];
    for (target, keys, expected) in [
        ("V", vec!["Missing", "G"], ["fail", "fail", "pass"]),
        ("V", vec!["Missing"], ["skip", "skip", "skip"]),
        ("Missing", vec!["G"], ["skip", "skip", "skip"]),
    ] {
        let plan = Plan::is_inconsistent_across_dataset(
            target,
            keys.into_iter().map(str::to_owned).collect(),
            false,
            None,
        )
        .unwrap();
        assert_eq!(collect_named(&plan, &batches), expected);
    }
}

#[test]
fn adjacent_rows_keep_original_order_across_batches() {
    let fields = schema(&[
        ("G", arrow_schema::DataType::Utf8, true),
        ("N", arrow_schema::DataType::Utf8, true),
        ("V", arrow_schema::DataType::Utf8, true),
        ("O", arrow_schema::DataType::Utf8, true),
    ]);
    let batches = vec![
        batch(
            fields.clone(),
            vec![
                ("G", utf8(&[Some("g1"), Some("g2")])),
                ("N", utf8(&[Some(""), Some("x")])),
                ("V", utf8(&[Some("v0"), Some("v1")])),
                ("O", utf8(&[Some("2"), Some("1")])),
            ],
        ),
        batch(
            fields.clone(),
            vec![
                ("G", utf8(&[Some("g1")])),
                ("N", utf8(&[Some("")])),
                ("V", utf8(&[Some("a")])),
                ("O", utf8(&[Some("1")])),
            ],
        ),
    ];
    let empty_unordered = Plan::empty_within_except_last_row("N", "G", None);
    assert_eq!(
        collect_named(&empty_unordered, &batches),
        ["fail", "pass", "pass"]
    );
    let empty_ordered = Plan::empty_within_except_last_row("N", "G", Some("O".to_string()));
    assert_eq!(
        collect_named(&empty_ordered, &batches),
        ["pass", "pass", "fail"]
    );
    let ordered = Plan::does_not_have_next_corresponding_record("N", "V", "G", "O");
    assert_eq!(collect_named(&ordered, &batches), ["pass", "pass", "fail"]);
}

#[test]
fn table_checks_validate_columns_before_scan() {
    let wrong = schema(&[
        ("K", arrow_schema::DataType::Boolean, false),
        ("G", arrow_schema::DataType::Utf8, true),
    ]);
    let wrong_batches = table(
        wrong,
        vec![
            (
                "K",
                Arc::new(arrow_array::BooleanArray::from(Vec::<bool>::new())),
            ),
            ("G", utf8(&[])),
        ],
    );
    assert!(
        Plan::is_not_unique_set("K", vec![])
            .collect(Some(&wrong_batches), &Budget::default())
            .is_err()
    );
    // An absent target column is not an error: every row skips.
    let rows = table(
        schema(&[("G", arrow_schema::DataType::Utf8, true)]),
        vec![("G", utf8(&[Some("a"), Some("b")]))],
    );
    let outcome = Plan::does_not_have_next_corresponding_record("NOPE", "G", "G", "G")
        .collect(Some(&rows), &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["skip", "skip"]);
    let valid = schema(&[
        ("K", arrow_schema::DataType::Utf8, true),
        ("G", arrow_schema::DataType::Utf8, true),
    ]);
    let empty = table(valid, vec![("K", utf8(&[])), ("G", utf8(&[]))]);
    let outcome = Plan::is_not_unique_set("K", vec!["G".to_string()])
        .collect(Some(&empty), &Budget::default())
        .unwrap();
    assert!(tags(&outcome).is_empty());
    assert!(
        Plan::is_not_unique_set("K", vec![])
            .collect(None, &Budget::default())
            .is_err()
    );
}

#[test]
fn table_check_shape_errors() {
    for result in [
        Plan::is_not_unique_relationship("A", vec![]),
        Plan::is_inconsistent_across_dataset("A", vec![], false, None),
        Plan::is_inconsistent_across_dataset("A", vec!["K".to_string()], false, Some(vec![])),
        Plan::present_on_multiple_rows_within("A", "G", 0),
        Plan::not_present_on_multiple_rows_within("A", "G", -1),
    ] {
        assert!(matches!(
            result,
            Err(EvaluationError::InvalidDefinition { .. })
        ));
    }
    let fields = schema(&[("K", arrow_schema::DataType::Utf8, true)]);
    let batches = table(
        fields,
        vec![("K", utf8(&[Some("a"), Some("b"), Some("a")]))],
    );
    assert_eq!(
        collect_named(&Plan::is_not_unique_set("K", vec![]), &batches),
        ["fail", "pass", "fail"]
    );
    assert_eq!(
        collect_named(&Plan::has_same_values("K"), &batches),
        ["pass", "pass", "pass"]
    );
    let same = table(
        schema(&[("K", arrow_schema::DataType::Utf8, true)]),
        vec![("K", utf8(&[Some("a"), Some("a"), Some("a")]))],
    );
    assert_eq!(
        collect_named(&Plan::has_same_values("K"), &same),
        ["fail", "fail", "fail"]
    );
}

fn with_domain(batch: RecordBatch, domain: &str) -> RecordBatch {
    let schema = Arc::new(
        batch
            .schema_ref()
            .as_ref()
            .clone()
            .with_metadata(HashMap::from([("domain".to_string(), domain.to_string())])),
    );
    batch.with_schema(schema).unwrap()
}

#[test]
fn direct_column_prefix_uses_the_table_domain_not_a_suffix_match() {
    let budget = Budget::default();
    let plan = Plan::exists("--OCCUR");
    let mh = RecordBatch::try_from_iter([("MHOCCUR", utf8(&[Some("Y")]))]).unwrap();
    let ae = with_domain(mh.clone(), "AE");
    let mh_bound = with_domain(mh.clone(), "MH");
    assert_eq!(
        tags(
            &plan
                .collect(Some(std::slice::from_ref(&ae)), &budget)
                .unwrap()
        ),
        ["pass"]
    );
    assert_eq!(
        tags(
            &plan
                .collect(Some(std::slice::from_ref(&mh_bound)), &budget)
                .unwrap()
        ),
        ["fail"]
    );
    assert!(matches!(
        plan.collect(Some(&[mh]), &budget),
        Err(EvaluationError::InvalidDefinition { reason })
            if reason.contains("domain") && reason.contains("--OCCUR")
    ));
    assert!(matches!(
        plan.collect(Some(&[ae, mh_bound]), &budget),
        Err(EvaluationError::InvalidDefinition { reason })
            if reason.contains("same 'domain' metadata")
    ));
}

#[test]
fn direct_domain_binding_expands_columns_but_not_literal_strings() {
    let batch = with_domain(
        RecordBatch::try_from_iter([
            ("AESCAT", utf8(&[Some("--CAT"), Some("B"), Some("X")])),
            ("AECAT", utf8(&[Some("--CAT"), Some("B"), Some("Y")])),
        ])
        .unwrap(),
        "AE",
    );
    let left = Column::Name("--SCAT".into());
    let comparison = Plan::equal_to(left.clone(), Operand::Column(Column::Name("--CAT".into())));
    let literal = Plan::equal_to(
        left,
        Operand::Scalar(arrow_array::Scalar::new(utf8(&[Some("--CAT")]))),
    );
    let budget = Budget::default();
    let batches = [batch];
    assert_eq!(
        tags(&comparison.collect(Some(&batches), &budget).unwrap()),
        ["fail", "fail", "pass"]
    );
    assert_eq!(
        tags(
            &Plan::all(vec![comparison, literal])
                .collect(Some(&batches), &budget)
                .unwrap()
        ),
        ["fail", "pass", "pass"]
    );
}

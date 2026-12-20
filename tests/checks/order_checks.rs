//! Whole-table group-order checks: `is_not_ordered_set` compares each
//! group's input-order values, and `target_is_not_sorted_by` ranks
//! rows inside `within` groups by declared sort keys and compares the
//! rank to a decimal-integer target.

use crate::common::*;
use arrow_array::{Array, RecordBatch};
use arrow_schema::DataType;
use core_rs::{
    Budget, DatasetEntry, EvaluationError, ExecutionStatus, Plan, Rule, Sensitivity, SortKey,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

fn sort_key(name: &str, descending: bool, nulls_first: bool) -> SortKey {
    SortKey {
        name: name.to_string(),
        descending,
        nulls_first,
    }
}

fn tags_of(plan: &Plan, batches: &[RecordBatch]) -> Vec<String> {
    tags(&plan.collect(Some(batches), &Budget::default()).unwrap())
}

fn rule(check: &str, operations: &str) -> String {
    rule_with_outputs(check, operations, "")
}

fn rule_with_outputs(check: &str, operations: &str, outputs: &str) -> String {
    let output_block = if outputs.is_empty() {
        String::new()
    } else {
        format!("  Output Variables:\n{outputs}")
    };
    format!(
        "Core:\n  Id: TESTRULE31\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {operations}\
         Outcome:\n  Message: out of order\n\
         {output_block}\
         Check:\n{check}",
    )
}

fn finding_rows(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect()
}

/// The CORE-900002 shape: `TAETORD` values must stay non-descending
/// within each `USUBJID` group, read in input order.
fn ta_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("TAETORD", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
    ])
}

fn ta_batch(values: &[Option<&str>], groups: &[Option<&str>]) -> RecordBatch {
    batch(
        ta_schema(),
        vec![("TAETORD", utf8(values)), ("USUBJID", utf8(groups))],
    )
}

#[test]
fn ordered_set_across_batches_and_empty() {
    // Groups interleave across a batch split between rows 3 and 4;
    // the late inversions still realign to the original rows.
    let batches = vec![
        ta_batch(
            &[Some("1"), Some("2"), Some("3"), Some("10")],
            &[Some("A"), Some("B"), Some("A"), Some("B")],
        ),
        ta_batch(&[], &[]),
        ta_batch(
            &[None, Some("2"), Some(""), Some("2"), Some("3"), Some("2")],
            &[
                Some("C"),
                Some("C"),
                Some("A"),
                Some("C"),
                Some("D"),
                Some("D"),
            ],
        ),
    ];
    let plan = Plan::is_not_ordered_set("TAETORD", vec!["USUBJID".to_string()]).unwrap();
    // A: 1, 3, "" — "3" > "" fails non-empty rows 0 and 2; B: 2, 10
    // pass; C: null, 2, 2 — the null cuts and the tie passes;
    // D: 3, 2 — fails rows 8 and 9.
    assert_eq!(
        tags_of(&plan, &batches),
        [
            "fail", "pass", "fail", "pass", "pass", "pass", "pass", "pass", "fail", "fail"
        ]
    );
}

#[test]
fn ordered_set_null_cuts_comparison() {
    // "3", null, "1" in one group: the null row breaks the run, so
    // the later "1" never compares to "3".
    let batches = vec![ta_batch(&[Some("3"), None, Some("1")], &[Some("C"); 3])];
    let plan = Plan::is_not_ordered_set("TAETORD", vec!["USUBJID".to_string()]).unwrap();
    assert_eq!(tags_of(&plan, &batches), ["pass"; 3]);
    // Null group keys form one group — the null-keyed pair "3", "2"
    // descends; the ""-keyed row is its own group and passes.
    let null_group = vec![ta_batch(
        &[Some("3"), Some("1"), Some("2")],
        &[None, Some(""), None],
    )];
    assert_eq!(tags_of(&plan, &null_group), ["fail", "pass", "fail"]);
}

#[test]
fn ordered_set_numeric_text_compare() {
    let plan = Plan::is_not_ordered_set("TAETORD", vec!["USUBJID".to_string()]).unwrap();
    // Long decimals compare numerically without f64 collapse: the
    // greater tail digit makes the pair descending.
    let long = vec![ta_batch(
        &[Some("1.000000000000000001"), Some("1.000000000000000000")],
        &[Some("C"); 2],
    )];
    assert_eq!(tags_of(&plan, &long), ["fail", "fail"]);
    // "02.0" and "2" are the same unsigned decimal — a tie passes.
    let equal = vec![ta_batch(&[Some("02.0"), Some("2")], &[Some("C"); 2])];
    assert_eq!(tags_of(&plan, &equal), ["pass", "pass"]);
    // Mixed text/number shapes compare as text: "B" > "10".
    let text = vec![ta_batch(&[Some("B"), Some("10")], &[Some("C"); 2])];
    assert_eq!(tags_of(&plan, &text), ["fail", "fail"]);
}

#[test]
fn ordered_set_yaml_leaf() {
    let yaml = rule(
        "  all:\n    - name: TAETORD\n      operator: is_not_ordered_set\n      value:\n        - USUBJID\n",
        "",
    );
    let batches = vec![ta_batch(
        &[Some("2"), Some("1"), Some("3")],
        &[Some("A"), Some("A"), Some("B")],
    )];
    let report = evaluate_yaml(
        &yaml,
        "ta.xpt",
        &batches,
        "TA",
        "FINDINGS",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // Group A descends at row 2 (1-based); group B is alone.
    assert_eq!(finding_rows(&report), [0, 1]);
}

/// The CORE-900001 shape: three MIDS rows in one
/// `USUBJID`/`MIDSTYPE` group, sorted by `SMSTDTC` ascending with
/// nulls first; the numeric suffix extracted by `.*?(\d+$)` must
/// equal the rank.
fn sm_batches() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("MIDSTYPE", DataType::Utf8, true),
        ("MIDS", DataType::Utf8, true),
        ("SMSTDTC", DataType::Utf8, true),
    ]);
    vec![batch(
        schema,
        vec![
            ("USUBJID", utf8(&[Some("01-701"); 3])),
            ("MIDSTYPE", utf8(&[Some("CM"); 3])),
            (
                "MIDS",
                utf8(&[Some("MIDS03"), Some("MIDS01"), Some("MIDS04")]),
            ),
            (
                "SMSTDTC",
                utf8(&[Some("2024-01-02"), None, Some("2024-01-01")]),
            ),
        ],
    )]
}

/// Sorted by SMSTDTC asc nulls-first: row 1 (null) → rank 1,
/// row 2 → rank 2, row 0 → rank 3; the extracted numbers 3, 1, 4
/// match only ranks 3 and 1 — row index 2 fails.
const MIDS_STRICT: &str = "  all:\n    - name: MIDS\n      operator: target_is_not_sorted_by\n      strict_incremental_ordering: true\n      regex: .*?(\\d+$)\n      value:\n        - name: SMSTDTC\n          sort_order: asc\n          null_position: first\n      within:\n        - USUBJID\n        - MIDSTYPE\n";

#[test]
fn strict_sequence_yaml_leaf() {
    let report = evaluate_yaml(
        &rule(MIDS_STRICT, ""),
        "sm.xpt",
        &sm_batches(),
        "SM",
        "FINDINGS",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(finding_rows(&report), [2]);
}

#[test]
fn strict_sequence_built_rule() {
    let plan = Plan::target_is_not_sorted_by(
        "MIDS",
        vec!["USUBJID".to_string(), "MIDSTYPE".to_string()],
        vec![sort_key("SMSTDTC", false, true)],
        Some(".*?(\\d+$)"),
        true,
    )
    .unwrap();
    let built = Rule::record_data(Plan::all([plan]), "out of order", Sensitivity::Record);
    let submission = built
        .evaluate_on_submission(
            &[core_rs::DatasetEntry::new("sm.xpt")
                .with_domain("SM")
                .with_class("FINDINGS")],
            &Budget::default(),
            |_| Ok::<_, String>(Some(sm_batches())),
        )
        .unwrap();
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(finding_rows(report), [2]);
}

/// AE rows: `AESEQ` integer target, sorted by `AESTDTC` ascending
/// with nulls last, then `AETOXGR` descending with nulls first, ties
/// keeping input order. Rows split after the second into a trailing
/// batch with an empty batch between.
fn ae_batches(seq: &[Option<i64>], dtc: &[Option<&str>], tox: &[Option<i64>]) -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("AESEQ", DataType::Int64, true),
        ("AESTDTC", DataType::Utf8, true),
        ("AETOXGR", DataType::Int64, true),
    ]);
    let split = seq.len().min(2);
    let build = |from: usize, len: usize| {
        batch(
            schema.clone(),
            vec![
                ("USUBJID", utf8(&vec![Some("01-701"); len])),
                ("AESEQ", int64(&seq[from..from + len])),
                ("AESTDTC", utf8(&dtc[from..from + len])),
                ("AETOXGR", int64(&tox[from..from + len])),
            ],
        )
    };
    vec![
        build(0, split),
        build(0, 0),
        build(split, seq.len() - split),
    ]
}

#[test]
fn strict_multi_sort_direction_and_nulls() {
    // Sort order: {2024-01-01 tie → AETOXGR 7 before 3 under desc},
    // 2024-01-02, then the null date (nulls last).
    let batches = ae_batches(
        &[Some(3), Some(4), Some(1), Some(4)],
        &[
            Some("2024-01-02"),
            Some("2024-01-01"),
            Some("2024-01-01"),
            None,
        ],
        &[Some(5), Some(3), Some(7), None],
    );
    let plan = Plan::target_is_not_sorted_by(
        "AESEQ",
        vec!["USUBJID".to_string()],
        vec![
            sort_key("AESTDTC", false, false),
            sort_key("AETOXGR", true, true),
        ],
        None,
        true,
    )
    .unwrap();
    // Ranks: row 2 → 1, row 1 → 2, row 0 → 3, row 3 → 4.
    assert_eq!(tags_of(&plan, &batches), ["pass", "fail", "pass", "pass"]);
}

#[test]
fn strict_ties_keep_input_order_and_null_target_occupies_rank() {
    let batches = ae_batches(
        &[None, Some(3), Some(3)],
        &[Some("2024-01-01"); 3],
        &[Some(3); 3],
    );
    let plan = Plan::target_is_not_sorted_by(
        "AESEQ",
        vec!["USUBJID".to_string()],
        vec![
            sort_key("AESTDTC", false, false),
            sort_key("AETOXGR", true, true),
        ],
        None,
        true,
    )
    .unwrap();
    // All sort keys tie: input order decides ranks 1, 2, 3; the null
    // target still occupies its rank.
    assert_eq!(tags_of(&plan, &batches), ["pass", "fail", "pass"]);
}

#[test]
fn strict_group_key_typed_equality() {
    // "" and null are distinct groups: each row ranks first in its
    // own group.
    let batches = vec![batch(
        schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("AESEQ", DataType::Int64, true),
            ("AESTDTC", DataType::Utf8, true),
        ]),
        vec![
            ("USUBJID", utf8(&[Some(""), None])),
            ("AESEQ", int64(&[Some(1), Some(1)])),
            ("AESTDTC", utf8(&[Some("x"), Some("x")])),
        ],
    )];
    let plan = Plan::target_is_not_sorted_by(
        "AESEQ",
        vec!["USUBJID".to_string()],
        vec![sort_key("AESTDTC", false, false)],
        None,
        true,
    )
    .unwrap();
    assert_eq!(tags_of(&plan, &batches), ["pass", "pass"]);
}

/// MIDS-shaped text targets parsed through `regex` or verbatim.
fn mids_strict(regex: Option<&str>, targets: &[Option<&str>], dtc: &[Option<&str>]) -> Vec<String> {
    let batches = vec![batch(
        schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("MIDS", DataType::Utf8, true),
            ("SMSTDTC", DataType::Utf8, true),
        ]),
        vec![
            ("USUBJID", utf8(&vec![Some("S1"); targets.len()])),
            ("MIDS", utf8(targets)),
            ("SMSTDTC", utf8(dtc)),
        ],
    )];
    let plan = Plan::target_is_not_sorted_by(
        "MIDS",
        vec!["USUBJID".to_string()],
        vec![sort_key("SMSTDTC", false, false)],
        regex,
        true,
    )
    .unwrap();
    tags(&plan.collect(Some(&batches), &Budget::default()).unwrap())
}

#[test]
fn strict_nonmatching_and_nonparticipating_capture_pass_and_hold_rank() {
    // "MIDSXX" matches no digit capture — it still takes rank 1,
    // pushing "MIDS02" and "MIDS01" to ranks 2 and 3.
    assert_eq!(
        mids_strict(
            Some(".*?(\\d+$)"),
            &[Some("MIDSXX"), Some("MIDS02"), Some("MIDS01")],
            &[Some("2024-01-01"); 3],
        ),
        ["pass", "pass", "fail"]
    );
    // `(\d+)?x` on "x": the group does not participate — Missing,
    // rank held; "2x" captures 2.
    assert_eq!(
        mids_strict(
            Some("(\\d+)?x"),
            &[Some("x"), Some("2x"), Some("4x")],
            &[Some("2024-01-01"); 3],
        ),
        ["pass", "pass", "fail"]
    );
}

#[test]
fn strict_verbatim_text_parse() {
    // Whitespace and a sign are accepted; the rank still comes from
    // sort order, not value order.
    assert_eq!(
        mids_strict(
            None,
            &[Some(" 3 "), Some("+1"), Some("2")],
            &[Some("2024-01-02"), Some("2024-01-01"), Some("2024-01-03")],
        ),
        ["fail", "pass", "fail"]
    );
}

#[test]
fn strict_invalid_target_cells_are_errors() {
    let seq_fields = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("SEQ", DataType::Float64, true),
        ("DTC", DataType::Utf8, true),
    ]);
    let batches = |seq: &[Option<f64>]| {
        vec![batch(
            seq_fields.clone(),
            vec![
                ("USUBJID", utf8(&vec![Some("S1"); seq.len()])),
                ("SEQ", float64(seq)),
                ("DTC", utf8(&vec![Some("2024-01-01"); seq.len()])),
            ],
        )]
    };
    let plan = Plan::target_is_not_sorted_by(
        "SEQ",
        vec!["USUBJID".to_string()],
        vec![sort_key("DTC", false, false)],
        None,
        true,
    )
    .unwrap();
    // Integral Float64 values are fine; a real null passes.
    assert_eq!(
        tags_of(&plan, &batches(&[Some(1.0), None, Some(3.0), Some(4.0)])),
        ["pass"; 4]
    );
    // A fractional value, a present NaN, and a value outside the SQL
    // INTEGER range are evaluation errors — `Backend`, not a tag.
    for (seq, message) in [
        (&[Some(1.5), Some(1.0)][..], "fractional"),
        (&[Some(f64::NAN), Some(1.0)][..], "NaN"),
        (&[Some(1.0), Some(3_000_000_000.0)][..], "out of i32 range"),
    ] {
        assert!(
            matches!(
                plan.collect(Some(&batches(seq)), &Budget::default()),
                Err(EvaluationError::Backend { .. }),
            ),
            "{message} must be a Backend error"
        );
    }
    let int_plan = Plan::target_is_not_sorted_by(
        "AESEQ",
        vec!["USUBJID".to_string()],
        vec![sort_key("AESTDTC", false, false)],
        None,
        true,
    )
    .unwrap();
    let overflow = ae_batches(&[Some(3_000_000_000)], &[Some("2024-01-01")], &[None]);
    assert!(matches!(
        int_plan.collect(Some(&overflow), &Budget::default()),
        Err(EvaluationError::Backend { .. })
    ));
    // Unparseable and empty text, and an empty capture group, all
    // error the same way.
    let text_fields = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("MIDS", DataType::Utf8, true),
        ("DTC", DataType::Utf8, true),
    ]);
    for (regex, targets) in [
        (None, &[Some("abc")][..]),
        (None, &[Some("")][..]),
        (Some("(\\d*)x"), &[Some("x")][..]),
    ] {
        let batches = vec![batch(
            text_fields.clone(),
            vec![
                ("USUBJID", utf8(&vec![Some("S1"); targets.len()])),
                ("MIDS", utf8(targets)),
                ("DTC", utf8(&vec![Some("2024-01-01"); targets.len()])),
            ],
        )];
        let plan = Plan::target_is_not_sorted_by(
            "MIDS",
            vec!["USUBJID".to_string()],
            vec![sort_key("DTC", false, false)],
            regex,
            true,
        )
        .unwrap();
        assert!(
            matches!(
                plan.collect(Some(&batches), &Budget::default()),
                Err(EvaluationError::Backend { .. }),
            ),
            "{targets:?} must be a Backend error"
        );
    }
}

#[test]
fn budgets_cover_working_and_release_on_return() {
    let batches = sm_batches();
    let plan = Plan::target_is_not_sorted_by(
        "MIDS",
        vec!["USUBJID".to_string(), "MIDSTYPE".to_string()],
        vec![sort_key("SMSTDTC", false, true)],
        Some(".*?(\\d+$)"),
        true,
    )
    .unwrap();
    let tight = Budget::new(Some(1), None);
    assert!(matches!(
        plan.collect(Some(&batches), &tight),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(tight.usage(), (0, 0));
    // A finished check releases its working reservation; the result
    // reservation drops with the outcome.
    let budget = Budget::default();
    let outcome = plan.collect(Some(&batches), &budget).unwrap();
    assert_eq!(budget.usage().0, 0);
    drop(outcome);
    assert_eq!(budget.usage(), (0, 0));
}

/// 32 batches of 1024 rows in one group: the working set tracks the
/// reusable key and the retained outcomes, not staged cells, so a
/// 64 KiB cap suffices and the descending tail fails every row.
#[test]
fn ordered_set_streams_cells_under_budget() {
    let values = vec![Some("2"); 1024];
    let groups = vec![Some("A"); 1024];
    let mut batches: Vec<RecordBatch> = (0..32).map(|_| ta_batch(&values, &groups)).collect();
    let mut last_values = values.clone();
    *last_values.last_mut().unwrap() = Some("1");
    *batches.last_mut().unwrap() = ta_batch(&last_values, &groups);
    let plan = Plan::is_not_ordered_set("TAETORD", vec!["USUBJID".to_string()]).unwrap();
    let budget = Budget::new(Some(64 * 1024), None);
    let collected = plan.collect(Some(&batches), &budget).unwrap();
    assert_eq!(tags(&collected), vec!["fail"; 32 * 1024]);
    drop(collected);
    assert_eq!(budget.usage(), (0, 0));

    // Each distinct group key charges its map delta: 256 unique
    // keys in eight batches of 32 reject inside a 4 KiB working
    // cap on the map, not on whole-batch outcome staging.
    let unique: Vec<String> = (0..256).map(|index| format!("G{index:04}")).collect();
    let keys: Vec<Option<&str>> = unique.iter().map(|key| Some(key.as_str())).collect();
    let many: Vec<RecordBatch> = keys
        .chunks(32)
        .map(|keys| ta_batch(&[Some("1"); 32], keys))
        .collect();
    let tight = Budget::new(Some(4 * 1024), None);
    assert!(matches!(
        plan.collect(Some(&many), &tight),
        Err(EvaluationError::CapacityExceeded {
            resource: core_rs::CapacityResource::WorkingSet,
            ..
        })
    ));
    assert_eq!(tight.usage(), (0, 0));
}

#[test]
fn typed_empty_still_validates_schema() {
    let fields = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("AESEQ", DataType::Int64, true),
        ("AESTDTC", DataType::Utf8, true),
    ]);
    let empty = vec![batch(
        fields.clone(),
        vec![
            ("USUBJID", utf8(&[])),
            ("AESEQ", int64(&[])),
            ("AESTDTC", utf8(&[])),
        ],
    )];
    let plan = Plan::target_is_not_sorted_by(
        "AESEQ",
        vec!["USUBJID".to_string()],
        vec![sort_key("AESTDTC", false, false)],
        None,
        true,
    )
    .unwrap();
    assert!(tags_of(&plan, &empty).is_empty());
    // A typed-empty ordered set returns only the outcome batch
    // slots: they fit a 64-byte working cap that a three-cell
    // reusable key would exceed.
    assert!(
        tags(
            &Plan::is_not_ordered_set(
                "AESEQ",
                vec![
                    "USUBJID".to_string(),
                    "AESTDTC".to_string(),
                    "AESEQ".to_string()
                ]
            )
            .unwrap()
            .collect(Some(&empty), &Budget::new(Some(64), None))
            .unwrap()
        )
        .is_empty()
    );
    // A typed zero-row table evaluates through the rule path too:
    // Succeeded with a Skip outcome, not an error.
    let report = evaluate_yaml(
        &rule(
            "  all:\n    - name: AESEQ\n      operator: is_not_ordered_set\n      value: USUBJID\n",
            "",
        ),
        "ae.xpt",
        &empty,
        "AE",
        "EVENTS",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(core_rs::CheckOutcome::Skip));
    // An absent ordering column is not an error — the rows skip; a
    // declared type outside the adopted four still surfaces on zero
    // rows.
    let outcome = Plan::is_not_ordered_set("NOPE", vec!["USUBJID".to_string()])
        .unwrap()
        .collect(Some(&empty), &Budget::default())
        .unwrap();
    assert!(outcome.chunks().iter().all(|chunk| chunk.is_empty()));
    let wrong_type = vec![batch(
        schema(&[("B", DataType::Boolean, true)]),
        vec![(
            "B",
            Arc::new(arrow_array::BooleanArray::from(Vec::<bool>::new())),
        )],
    )];
    let typed = Plan::is_not_ordered_set("B", vec!["B".to_string()])
        .unwrap()
        .collect(Some(&wrong_type), &Budget::default());
    assert!(matches!(
        typed,
        Err(EvaluationError::UnsupportedType { .. })
    ));
    // A `regex` target must be text.
    let regex_target = Plan::target_is_not_sorted_by(
        "AESEQ",
        vec!["USUBJID".to_string()],
        vec![sort_key("AESTDTC", false, false)],
        Some("(\\d+)"),
        true,
    )
    .unwrap();
    assert!(matches!(
        regex_target.collect(Some(&empty), &Budget::default()),
        Err(EvaluationError::UnsupportedType { .. })
    ));
}

#[test]
fn definition_errors() {
    assert!(matches!(
        Plan::is_not_ordered_set("TAETORD", vec![]),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    assert!(matches!(
        Plan::target_is_not_sorted_by(
            "AESEQ",
            vec![],
            vec![sort_key("AESTDTC", false, false)],
            None,
            true,
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    assert!(matches!(
        Plan::target_is_not_sorted_by("AESEQ", vec!["USUBJID".to_string()], vec![], None, true,),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    // A pattern without a capture group, or a malformed pattern, is a
    // definition error — before any table loads.
    assert!(matches!(
        Plan::target_is_not_sorted_by(
            "AESEQ",
            vec!["USUBJID".to_string()],
            vec![sort_key("AESTDTC", false, false)],
            Some("\\d+"),
            true,
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    assert!(matches!(
        Plan::target_is_not_sorted_by(
            "AESEQ",
            vec!["USUBJID".to_string()],
            vec![sort_key("AESTDTC", false, false)],
            Some("("),
            true,
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}

#[test]
fn yaml_strict_flag_and_shape_errors() {
    // Malformed operand shapes stay errors whether or not the
    // `strict_incremental_ordering` flag is present — the flag itself
    // no longer gates adoption.
    for (leaf, status) in [
        (
            "    - name: MIDS\n      operator: target_is_not_sorted_by\n      strict_incremental_ordering: 'true'\n      value:\n        - name: SMSTDTC\n          sort_order: asc\n      within: USUBJID\n",
            ExecutionStatus::Error,
        ),
        (
            "    - name: MIDS\n      operator: target_is_not_sorted_by\n      strict_incremental_ordering: true\n      value: SMSTDTC\n      within: USUBJID\n",
            ExecutionStatus::Error,
        ),
        (
            "    - name: MIDS\n      operator: target_is_not_sorted_by\n      strict_incremental_ordering: true\n      value:\n        - name: SMSTDTC\n          sort_order: sideways\n      within: USUBJID\n",
            ExecutionStatus::Error,
        ),
        (
            "    - name: MIDS\n      operator: target_is_not_sorted_by\n      strict_incremental_ordering: true\n      regex: \\d+\n      value:\n        - name: SMSTDTC\n          sort_order: asc\n      within: USUBJID\n",
            ExecutionStatus::Error,
        ),
        (
            "    - name: MIDS\n      operator: target_is_not_sorted_by\n      strict_incremental_ordering: true\n      value:\n        - name: SMSTDTC\n      within: USUBJID\n",
            ExecutionStatus::Error,
        ),
    ] {
        let report = evaluate_yaml_loader(
            &rule(&format!("  all:\n{leaf}"), ""),
            "sm.xpt",
            Some("SM"),
            Some("FINDINGS"),
            &Budget::default(),
            panic_batches,
        )
        .unwrap();
        assert_eq!(report.status(), status, "{leaf}");
    }
}

/// A whole-table order leaf composes with an independent text
/// `distinct` operation. The operation is not part of the order
/// comparison; its exact sorted set is projected beside the rows that
/// the original target-table order outcome marks as failing.
#[test]
fn order_leaf_composes_with_independent_distinct_output() {
    let yaml = rule_with_outputs(
        "  all:\n    - name: TAETORD\n      operator: is_not_ordered_set\n      value: [USUBJID]\n",
        "Operations:\n  - id: $set\n    operator: distinct\n    name: TAETORD\n",
        "    - TAETORD\n    - USUBJID\n    - $set\n",
    );
    let entry = core_rs::DatasetEntry::new("ta.xpt")
        .with_domain("TA")
        .with_class("FINDINGS");
    let batches = vec![ta_batch(
        &[Some("2"), Some("1"), Some("3")],
        &[Some("A"), Some("A"), Some("B")],
    )];
    let tables: HashMap<String, Vec<RecordBatch>> =
        HashMap::from([("ta.xpt".to_string(), batches)]);
    let calls = RefCell::new(Vec::new());
    let submission =
        core_rs::evaluate_rule_on_submission(&yaml, &[entry], &Budget::default(), |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<Option<Vec<RecordBatch>>, String>(tables.get(id).cloned())
        })
        .unwrap();
    let report = select(submission, "ta.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(core_rs::CheckOutcome::Fail));
    assert_eq!(finding_rows(&report), [0, 1]);
    let findings = report.record_findings();
    assert_eq!(findings[0].origin().batch_ordinal, 0);
    assert_eq!(findings[0].origin().row_in_batch, 0);
    assert_eq!(findings[1].origin().batch_ordinal, 0);
    assert_eq!(findings[1].origin().row_in_batch, 1);
    for (finding, expected_value) in findings.iter().zip(["2", "1"]) {
        let values = finding.values();
        assert_eq!(values.len(), 3);
        assert_eq!(values[0].name(), "TAETORD");
        assert_eq!(
            values[0].value(),
            &core_rs::OutputValue::Text(expected_value.to_string())
        );
        assert_eq!(values[1].name(), "USUBJID");
        assert_eq!(
            values[1].value(),
            &core_rs::OutputValue::Text("A".to_string())
        );
        assert_eq!(values[2].name(), "$set");
        let core_rs::OutputValue::StringList(set) = values[2].value() else {
            panic!("$set must project as a text list: {:?}", values[2].value())
        };
        assert_eq!(
            set.values(),
            ["1", "2", "3"],
            "distinct output ordering is byte-wise sorted by contract"
        );
    }
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "ta.xpt")
            .count(),
        1,
        "the target loads once"
    );
}

#[test]
fn strict_decimal_sequence_rows_range_and_batches() {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("SESEQ", DataType::Decimal128(38, 18), true),
        ("SESTDTC", DataType::Utf8, true),
    ]);
    let build = |seq: &[Option<i128>], dtc: &[Option<&str>]| {
        batch(
            schema.clone(),
            vec![
                ("USUBJID", utf8(&vec![Some("S1"); seq.len()])),
                ("SESEQ", decimal128(seq, 38, 18)),
                ("SESTDTC", utf8(dtc)),
            ],
        )
    };
    let batches = vec![
        build(
            &[
                Some(1_000_000_000_000_000_000),
                Some(2_000_000_000_000_000_000),
            ],
            &[Some("2024-01-01"), Some("2024-01-02")],
        ),
        build(&[], &[]),
        build(
            &[
                Some(4_000_000_000_000_000_000),
                Some(3_000_000_000_000_000_000),
            ],
            &[Some("2024-01-03"), Some("2024-01-04")],
        ),
    ];
    let plan = Plan::target_is_not_sorted_by(
        "SESEQ",
        vec!["USUBJID".to_string()],
        vec![sort_key("SESTDTC", false, false)],
        None,
        true,
    )
    .unwrap();
    assert_eq!(
        tags(&plan.collect(Some(&batches), &Budget::default()).unwrap()),
        ["pass", "pass", "fail", "fail"]
    );

    for (coefficient, message) in [
        (1_000_000_000_000_000_001i128, "fractional"),
        (2_147_483_648_000_000_000_000_000i128, "out of range"),
    ] {
        let batches = vec![build(&[Some(coefficient)], &[Some("2024-01-01")])];
        assert!(
            matches!(
                plan.collect(Some(&batches), &Budget::default()),
                Err(EvaluationError::Backend { .. }),
            ),
            "{message} Decimal target must be an evaluation error"
        );
    }
}

#[test]
fn strict_float32_sequence_and_decimal_sort_key() {
    let numeric_schema = schema(&[
        ("USUBJID", DataType::Decimal128(10, 2), true),
        ("SEQ", DataType::Float32, true),
        ("ORD", DataType::Decimal128(10, 2), true),
    ]);
    let numeric_batch = batch(
        numeric_schema,
        vec![
            (
                "USUBJID",
                decimal128(&[Some(100), Some(100), Some(100)], 10, 2),
            ),
            ("SEQ", float32(&[Some(3.0), Some(3.0), Some(1.0)])),
            ("ORD", decimal128(&[Some(120), Some(110), Some(100)], 10, 2)),
        ],
    );
    let plan = Plan::target_is_not_sorted_by(
        "SEQ",
        vec!["USUBJID".to_string()],
        vec![sort_key("ORD", false, false)],
        None,
        true,
    )
    .unwrap();
    // Decimal sort keys order numerically: ranks are row2=1,
    // row1=2, row0=3. Integral Float32 targets are accepted; the
    // middle target does not match its rank.
    assert_eq!(
        tags(
            &plan
                .collect(Some(&[numeric_batch.clone()]), &Budget::default())
                .unwrap()
        ),
        ["pass", "fail", "pass"]
    );

    let fraction_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("SEQ", DataType::Float32, true),
        ("ORD", DataType::Utf8, true),
    ]);
    let fraction = batch(
        fraction_schema,
        vec![
            ("USUBJID", utf8(&[Some("S1")])),
            ("SEQ", float32(&[Some(1.5)])),
            ("ORD", utf8(&[Some("x")])),
        ],
    );
    assert!(matches!(
        plan.collect(Some(&[fraction]), &Budget::default()),
        Err(EvaluationError::Backend { .. })
    ));
}

#[test]
fn ordered_set_float32_decimal_rendering() {
    let float_schema = schema(&[("G", DataType::Utf8, true), ("F", DataType::Float32, true)]);
    let batches = vec![batch(
        float_schema,
        vec![
            ("G", utf8(&[Some("A"), Some("A"), Some("A")])),
            ("F", float32(&[Some(0.1), Some(0.09), Some(f32::NAN)])),
        ],
    )];
    let plan = Plan::is_not_ordered_set("F", vec!["G".to_string()]).unwrap();
    // Float32 renders in its own shortest notation. 0.1 > 0.09 is a
    // numeric descent; a present NaN participates, and group failure
    // marks every non-missing row in that group.
    assert_eq!(
        tags(&plan.collect(Some(&batches), &Budget::default()).unwrap()),
        ["fail", "fail", "fail"]
    );

    let decimal_schema = schema(&[
        ("G", DataType::Utf8, true),
        ("D", DataType::Decimal128(38, 18), true),
    ]);
    let batches = vec![batch(
        decimal_schema,
        vec![
            ("G", utf8(&[Some("A"), Some("A")])),
            (
                "D",
                decimal128(
                    &[
                        Some(1_000_000_000_000_000_001),
                        Some(1_000_000_000_000_000_000),
                    ],
                    38,
                    18,
                ),
            ),
        ],
    )];
    let plan = Plan::is_not_ordered_set("D", vec!["G".to_string()]).unwrap();
    // Canonical scale-18 Decimal text keeps the full fractional tail;
    // the second, smaller value descends numerically.
    assert_eq!(
        tags(&plan.collect(Some(&batches), &Budget::default()).unwrap()),
        ["fail", "fail"]
    );
}

// ---------------------------------------------------------------------------
// Positive complements and whole-table row ordering.
// ---------------------------------------------------------------------------

fn seq_schema() -> Arc<arrow_schema::Schema> {
    schema(&[("SEQ", DataType::Utf8, true)])
}

fn seq_batch(values: &[Option<&str>]) -> RecordBatch {
    batch(seq_schema(), vec![("SEQ", utf8(values))])
}

#[test]
fn is_ordered_set_positive_yaml_and_direct() {
    // Group `a` is ascending (no violation) so every non-empty row
    // fails the positive polarity; group `b` has a descending pair
    // and passes.
    let batches = vec![ta_batch(
        &[
            Some("1"),
            Some("2"),
            Some("3"),
            Some("1"),
            Some("3"),
            Some("2"),
        ],
        &[
            Some("a"),
            Some("a"),
            Some("a"),
            Some("b"),
            Some("b"),
            Some("b"),
        ],
    )];
    let yaml = rule(
        "  all:\n    - name: TAETORD\n      operator: is_ordered_set\n      value: USUBJID",
        "",
    );
    let report = evaluate_yaml(
        &yaml,
        "ta.xpt",
        &batches,
        "TA",
        "EVENTS",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(finding_rows(&report), [0, 1, 2]);

    let plan = Plan::is_ordered_set("TAETORD", vec!["USUBJID".to_string()]).unwrap();
    let tagged = tags_of(&plan, &batches);
    assert_eq!(tagged, vec!["fail", "fail", "fail", "pass", "pass", "pass"]);
    assert!(Plan::is_ordered_set("TAETORD", vec![]).is_err());
}

#[test]
fn ordered_by_whole_table_both_directions() {
    let ascending = vec![seq_batch(&[Some("1"), Some("2"), Some("2"), Some("3")])];
    // Ties are ordered: the ascending table violates nothing.
    for descending in [false, true] {
        let positive = Plan::is_ordered_by("SEQ", descending);
        let negative = Plan::is_not_ordered_by("SEQ", descending);
        let positive_tags = tags_of(&positive, &ascending);
        let negative_tags = tags_of(&negative, &ascending);
        if descending {
            // Ascending input under a descending order violates at
            // every rise — the negative polarity fails and the
            // positive passes.
            assert_eq!(negative_tags, vec!["fail", "fail", "fail", "fail"]);
            assert_eq!(positive_tags, vec!["pass", "pass", "pass", "pass"]);
        } else {
            assert_eq!(positive_tags, vec!["fail", "fail", "fail", "fail"]);
            assert_eq!(negative_tags, vec!["pass", "pass", "pass", "pass"]);
        }
    }

    // Null and empty targets pass in both polarities and break the
    // comparison chain.
    let batches = vec![seq_batch(&[Some("2"), None, Some(""), Some("1")])];
    assert_eq!(
        tags_of(&Plan::is_not_ordered_by("SEQ", false), &batches),
        vec!["pass", "pass", "pass", "pass"]
    );
    // Without the null/empty break, rows 0..3 would descend 2 > 1;
    // here the chain never compares across a missing cell.
    let batches = vec![seq_batch(&[Some("3"), Some("2"), Some("1")])];
    assert_eq!(
        tags_of(&Plan::is_ordered_by("SEQ", true), &batches),
        vec!["fail", "fail", "fail"]
    );
}

#[test]
fn ordered_by_yaml_order_key() {
    let batches = vec![seq_batch(&[Some("3"), Some("2"), Some("1")])];
    for (order, operator, expected) in [
        ("dsc", "is_ordered_by", vec![0, 1, 2]),
        ("dsc", "is_not_ordered_by", vec![]),
        ("asc", "is_ordered_by", vec![]),
        ("asc", "is_not_ordered_by", vec![0, 1, 2]),
    ] {
        let yaml = rule(
            &format!("  all:\n    - name: SEQ\n      operator: {operator}\n      order: {order}"),
            "",
        );
        let report = evaluate_yaml(
            &yaml,
            "ds.xpt",
            &batches,
            "DS",
            "EVENTS",
            &Budget::default(),
        );
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{operator} {order}"
        );
        assert_eq!(finding_rows(&report), expected, "{operator} {order}");
    }
    // A malformed `order` value is a definition error.
    let yaml = rule(
        "  all:\n    - name: SEQ\n      operator: is_ordered_by\n      order: sideways",
        "",
    );
    let report = evaluate_yaml(
        &yaml,
        "ds.xpt",
        &batches,
        "DS",
        "EVENTS",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Error);
}

fn rank_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("AESEQ", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("AESTDTC", DataType::Utf8, true),
    ])
}

fn rank_batch(
    seq: &[Option<&str>],
    groups: &[Option<&str>],
    dates: &[Option<&str>],
) -> RecordBatch {
    batch(
        rank_schema(),
        vec![
            ("AESEQ", utf8(seq)),
            ("USUBJID", utf8(groups)),
            ("AESTDTC", utf8(dates)),
        ],
    )
}

#[test]
fn target_is_sorted_by_positive_strict() {
    // Sorted ascending by date inside one group: rows 0..2 hold the
    // correct 1-based ranks and fail the positive polarity; row 3
    // mismatches and passes; row 4 is null — it occupies rank 5 and
    // passes in both polarities.
    let batches = vec![rank_batch(
        &[Some("1"), Some("2"), Some("3"), Some("9"), None],
        &[Some("a"); 5],
        &[
            Some("2020-01-01"),
            Some("2020-01-02"),
            Some("2020-01-03"),
            Some("2020-01-04"),
            Some("2020-01-05"),
        ],
    )];
    let keys = vec![sort_key("AESTDTC", false, false)];
    let positive = Plan::target_is_sorted_by(
        "AESEQ",
        vec!["USUBJID".to_string()],
        keys.clone(),
        None,
        true,
    )
    .unwrap();
    assert_eq!(
        tags_of(&positive, &batches),
        vec!["fail", "fail", "fail", "pass", "pass"]
    );
    let negative =
        Plan::target_is_not_sorted_by("AESEQ", vec!["USUBJID".to_string()], keys, None, true)
            .unwrap();
    assert_eq!(
        tags_of(&negative, &batches),
        vec!["pass", "pass", "pass", "fail", "pass"]
    );
}

#[test]
fn target_is_sorted_by_yaml_and_multi_batch() {
    let batches = vec![
        rank_batch(
            &[Some("1"), Some("2")],
            &[Some("a"), Some("a")],
            &[Some("2020-01-01"), Some("2020-01-02")],
        ),
        rank_batch(&[Some("3")], &[Some("a")], &[Some("2020-01-03")]),
    ];
    let yaml = rule(
        "  all:\n    - name: AESEQ\n      operator: target_is_sorted_by\n      strict_incremental_ordering: true\n      value:\n        - name: AESTDTC\n          sort_order: asc\n      within: USUBJID",
        "",
    );
    let report = evaluate_yaml(
        &yaml,
        "ae.xpt",
        &batches,
        "AE",
        "EVENTS",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // Every rank matches across the batch split, so all rows fail
    // the positive polarity.
    assert_eq!(finding_rows(&report), [0, 1, 2]);
}

#[test]
fn ordered_set_multi_batch_and_empty_table() {
    // An empty typed table yields no rows and no failures in either
    // polarity.
    let empty = vec![seq_batch(&[])];
    assert!(tags_of(&Plan::is_ordered_by("SEQ", false), &empty).is_empty());
    assert!(tags_of(&Plan::is_not_ordered_by("SEQ", false), &empty).is_empty());

    // Groups interleave across the batch split: group `a` rows at
    // batches 0 and 1 form one ascending sequence.
    let batches = vec![
        ta_batch(&[Some("1"), Some("9")], &[Some("a"), Some("b")]),
        ta_batch(&[Some("2"), Some("8")], &[Some("a"), Some("b")]),
    ];
    let positive = Plan::is_ordered_set("TAETORD", vec!["USUBJID".to_string()]).unwrap();
    // Group `a` is 1 < 2 ascending (positive fails); group `b`
    // descends 9 > 8 (positive passes).
    assert_eq!(
        tags_of(&positive, &batches),
        vec!["fail", "pass", "fail", "pass"]
    );
}

// ---------------------------------------------------------------------------
// Non-strict `target_is_sorted_by` / `target_is_not_sorted_by`.
// ---------------------------------------------------------------------------

fn ns_schema(target_type: DataType) -> Arc<arrow_schema::Schema> {
    schema(&[
        ("T", target_type, true),
        ("G", DataType::Utf8, true),
        ("K0", DataType::Utf8, true),
        ("K1", DataType::Utf8, true),
    ])
}

fn ns_batch(
    target_type: DataType,
    targets: &[Option<&str>],
    groups: &[Option<&str>],
    k0: &[Option<&str>],
    k1: &[Option<&str>],
) -> RecordBatch {
    let target_column = if target_type == DataType::Utf8 {
        utf8(targets)
    } else {
        int64(
            &targets
                .iter()
                .map(|text| text.map(|text| text.parse::<i64>().unwrap()))
                .collect::<Vec<_>>(),
        )
    };
    batch(
        ns_schema(target_type),
        vec![
            ("T", target_column),
            ("G", utf8(groups)),
            ("K0", utf8(k0)),
            ("K1", utf8(k1)),
        ],
    )
}

fn ns_plan(negated: bool, keys: Vec<SortKey>, regex: Option<&str>, strict: bool) -> Plan {
    let within = vec!["G".to_string()];
    if negated {
        Plan::target_is_not_sorted_by("T", within, keys, regex, strict).unwrap()
    } else {
        Plan::target_is_sorted_by("T", within, keys, regex, strict).unwrap()
    }
}

fn asc(name: &str) -> SortKey {
    sort_key(name, false, false)
}

#[test]
fn non_strict_comparator_ties_and_target_gaps() {
    // Comparator ties interleave consistently with any target order:
    // the negative polarity passes every row and the positive fails.
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), Some("2"), Some("3")],
        &[Some("g"), Some("g"), Some("g")],
        &[Some("2024-01-01"), Some("2024-01-01"), Some("2024-01-03")],
        &[None, None, None],
    )];
    let keys = vec![asc("K0")];
    assert_eq!(
        tags_of(&ns_plan(true, keys.clone(), None, false), &batches),
        vec!["pass", "pass", "pass"]
    );
    assert_eq!(
        tags_of(&ns_plan(false, keys.clone(), None, false), &batches),
        vec!["fail", "fail", "fail"]
    );

    // Target gaps are fine in non-strict mode but violate strict
    // incremental ranks.
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), Some("10"), Some("20")],
        &[Some("g"), Some("g"), Some("g")],
        &[Some("2024-01-01"), Some("2024-01-02"), Some("2024-01-03")],
        &[None, None, None],
    )];
    assert_eq!(
        tags_of(&ns_plan(true, keys.clone(), None, false), &batches),
        vec!["pass", "pass", "pass"]
    );
    assert_eq!(
        tags_of(&ns_plan(true, keys, None, true), &batches),
        vec!["pass", "fail", "fail"]
    );
}

#[test]
fn non_strict_row_level_attribution() {
    // Targets 1, 3, 2 against distinct ascending comparators: only
    // the row with target 1 sits consistently; rows 3 and 2 are
    // attributed out of order in both polarities.
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), Some("3"), Some("2")],
        &[Some("g"), Some("g"), Some("g")],
        &[Some("2024-01-01"), Some("2024-01-02"), Some("2024-01-03")],
        &[None, None, None],
    )];
    let keys = vec![asc("K0")];
    assert_eq!(
        tags_of(&ns_plan(true, keys.clone(), None, false), &batches),
        vec!["pass", "fail", "fail"]
    );
    assert_eq!(
        tags_of(&ns_plan(false, keys, None, false), &batches),
        vec!["fail", "pass", "pass"]
    );
}

#[test]
fn non_strict_null_target_passes_without_disturbing() {
    // The null target row neither fails nor shifts the attribution
    // of the valid rows around it.
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), None, Some("3"), Some("2")],
        &[Some("g"), Some("g"), Some("g"), Some("g")],
        &[
            Some("2024-01-01"),
            Some("2024-01-02"),
            Some("2024-01-03"),
            Some("2024-01-04"),
        ],
        &[None, None, None, None],
    )];
    let keys = vec![asc("K0")];
    assert_eq!(
        tags_of(&ns_plan(true, keys.clone(), None, false), &batches),
        vec!["pass", "pass", "fail", "fail"]
    );
    assert_eq!(
        tags_of(&ns_plan(false, keys, None, false), &batches),
        vec!["fail", "pass", "pass", "pass"]
    );
}

#[test]
fn non_strict_null_and_empty_comparator_placement() {
    // Rows are input-ordered arbitrarily; the consistent assignment
    // puts the null/empty comparator last under `null_position:
    // last` — empty strings fold to missing exactly like nulls.
    let targets: &[Option<&str>] = &[Some("3"), Some("1"), Some("2")];
    let groups: &[Option<&str>] = &[Some("g"), Some("g"), Some("g")];
    for missing in [None, Some("")] {
        let batches = vec![ns_batch(
            DataType::Int64,
            targets,
            groups,
            &[missing, Some("2024-01-01"), Some("2024-01-02")],
            &[None, None, None],
        )];
        let last = vec![sort_key("K0", false, false)];
        assert_eq!(
            tags_of(&ns_plan(true, last, None, false), &batches),
            vec!["pass", "pass", "pass"],
            "missing={missing:?} with null_position last"
        );
        let first = vec![sort_key("K0", false, true)];
        assert_eq!(
            tags_of(&ns_plan(true, first, None, false), &batches),
            vec!["fail", "fail", "fail"],
            "missing={missing:?} with null_position first"
        );
    }

    // Null placement is independent of direction: descending order
    // keeps the same missing placement.
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), Some("2")],
        &[Some("g"), Some("g")],
        &[Some("2024-01-02"), Some("2024-01-01")],
        &[None, None],
    )];
    let desc = vec![sort_key("K0", true, false)];
    assert_eq!(
        tags_of(&ns_plan(true, desc, None, false), &batches),
        vec!["pass", "pass"]
    );
}

#[test]
fn non_strict_multiple_sort_keys() {
    // K0 ascending then K1 descending: the comparator order inside
    // the `a` tie is descending K1 — rows 01-03, 01-02, 01-01 — and
    // targets 1, 2, 3, 4 follow that order consistently.
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("3"), Some("1"), Some("2"), Some("4")],
        &[Some("g"), Some("g"), Some("g"), Some("g")],
        &[Some("a"), Some("a"), Some("a"), Some("b")],
        &[
            Some("2024-01-01"),
            Some("2024-01-03"),
            Some("2024-01-02"),
            Some("2024-01-01"),
        ],
    )];
    let keys = vec![asc("K0"), sort_key("K1", true, false)];
    assert_eq!(
        tags_of(&ns_plan(true, keys.clone(), None, false), &batches),
        vec!["pass", "pass", "pass", "pass"]
    );
    // Ascending K1 instead reads the tie as targets 3, 2, 1 — the
    // rows holding 1 and 3 exchange places and are attributed out of
    // order while the row holding 2 stays consistent.
    let keys = vec![asc("K0"), asc("K1")];
    assert_eq!(
        tags_of(&ns_plan(true, keys, None, false), &batches),
        vec!["fail", "fail", "pass", "pass"]
    );
}

#[test]
fn non_strict_regex_numeric_extraction() {
    // Captured digits compare numerically: ID10 sorts after ID2, so
    // the input order ID1, ID10, ID2 misplaces the trailing pair.
    // Without `regex` the same cells compare lexically — ID1, ID10,
    // ID2 is consistent — and every row passes.
    let batches = vec![ns_batch(
        DataType::Utf8,
        &[Some("ID1"), Some("ID10"), Some("ID2")],
        &[Some("g"), Some("g"), Some("g")],
        &[Some("2024-01-01"), Some("2024-01-02"), Some("2024-01-03")],
        &[None, None, None],
    )];
    let keys = vec![asc("K0")];
    assert_eq!(
        tags_of(
            &ns_plan(true, keys.clone(), Some(".*?(\\d+)$"), false),
            &batches
        ),
        vec!["pass", "fail", "fail"]
    );
    assert_eq!(
        tags_of(&ns_plan(true, keys.clone(), None, false), &batches),
        vec!["pass", "pass", "pass"]
    );

    // A nonmatching capture is missing: it passes in both polarities
    // and leaves the other rows' attribution undisturbed.
    let batches = vec![ns_batch(
        DataType::Utf8,
        &[Some("ID1"), Some("XX"), Some("ID2")],
        &[Some("g"), Some("g"), Some("g")],
        &[Some("2024-01-01"), Some("2024-01-02"), Some("2024-01-03")],
        &[None, None, None],
    )];
    assert_eq!(
        tags_of(
            &ns_plan(true, keys.clone(), Some(".*?(\\d+)$"), false),
            &batches
        ),
        vec!["pass", "pass", "pass"]
    );
    assert_eq!(
        tags_of(&ns_plan(false, keys, Some(".*?(\\d+)$"), false), &batches),
        vec!["fail", "pass", "fail"]
    );
}

#[test]
fn non_strict_overlapping_partial_dates() {
    let groups: &[Option<&str>] = &[Some("g"), Some("g"), Some("g")];
    let keys = vec![asc("K0")];
    // A coarse month overlapping a finer date flags both rows; the
    // disjoint June row stays sorted.
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), Some("2"), Some("3")],
        groups,
        &[Some("2024-05"), Some("2024-05-08"), Some("2024-06-01")],
        &[None, None, None],
    )];
    assert_eq!(
        tags_of(&ns_plan(true, keys.clone(), None, false), &batches),
        vec!["fail", "fail", "pass"]
    );
    // Year, month, and day sharing one cascade all overlap.
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), Some("2"), Some("3")],
        groups,
        &[Some("2024"), Some("2024-05"), Some("2024-05-08")],
        &[None, None, None],
    )];
    assert_eq!(
        tags_of(&ns_plan(true, keys.clone(), None, false), &batches),
        vec!["fail", "fail", "fail"]
    );
    // Equal-precision duplicates never overlap; disjoint precisions
    // across different months never overlap either.
    for comparators in [
        &[Some("2024-05"), Some("2024-05"), Some("2024-06")][..],
        &[Some("2024-04"), Some("2024-05-08"), Some("2024-06")][..],
    ] {
        let batches = vec![ns_batch(
            DataType::Int64,
            &[Some("1"), Some("2"), Some("3")],
            groups,
            comparators,
            &[None, None, None],
        )];
        assert_eq!(
            tags_of(&ns_plan(true, keys.clone(), None, false), &batches),
            vec!["pass", "pass", "pass"],
            "comparators: {comparators:?}"
        );
    }
    // Plain text comparators never parse as dates.
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), Some("2"), Some("3")],
        groups,
        &[Some("A"), Some("AB"), Some("B")],
        &[None, None, None],
    )];
    assert_eq!(
        tags_of(&ns_plan(true, keys, None, false), &batches),
        vec!["pass", "pass", "pass"]
    );
}

#[test]
fn non_strict_overlap_scoped_by_preceding_keys() {
    // The overlapping month/day pair sits in different K0 runs, so
    // no overlap is detected; comparator and target order agree and
    // the negative polarity passes everywhere.
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), Some("2")],
        &[Some("g"), Some("g")],
        &[Some("2024-05"), Some("2024-05-08")],
        &[Some("a"), Some("b")],
    )];
    // K1 sorts first and the dates live in K0, so the K1 values
    // scope the overlap detection runs.
    let keys = vec![asc("K1"), asc("K0")];
    assert_eq!(
        tags_of(&ns_plan(true, keys.clone(), None, false), &batches),
        vec!["pass", "pass"]
    );
    // Tie the preceding key instead and the same two dates overlap.
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), Some("2")],
        &[Some("g"), Some("g")],
        &[Some("2024-05"), Some("2024-05-08")],
        &[Some("a"), Some("a")],
    )];
    assert_eq!(
        tags_of(&ns_plan(true, keys, None, false), &batches),
        vec!["fail", "fail"]
    );
}

#[test]
fn non_strict_multi_batch_empty_and_yaml_defaults() {
    // Groups spanning the batch split compare as one table.
    let batches = vec![
        ns_batch(
            DataType::Int64,
            &[Some("1"), Some("3")],
            &[Some("g"), Some("g")],
            &[Some("2024-01-01"), Some("2024-01-02")],
            &[None, None],
        ),
        ns_batch(DataType::Int64, &[], &[], &[], &[]),
        ns_batch(
            DataType::Int64,
            &[Some("2")],
            &[Some("g")],
            &[Some("2024-01-03")],
            &[None],
        ),
    ];
    let keys = vec![asc("K0")];
    assert_eq!(
        tags_of(&ns_plan(true, keys.clone(), None, false), &batches),
        vec!["pass", "fail", "fail"]
    );
    let empty = vec![ns_batch(DataType::Int64, &[], &[], &[], &[])];
    assert!(tags_of(&ns_plan(true, keys, None, false), &empty).is_empty());

    // YAML: an omitted or explicit-false flag evaluates non-strict;
    // explicit true keeps strict incremental ranks. The gap between
    // targets 1 and 3 distinguishes the modes.
    for (flag, expected) in [
        ("", vec![]),
        ("\n      strict_incremental_ordering: false", vec![]),
        ("\n      strict_incremental_ordering: true", vec![1]),
    ] {
        let yaml = rule(
            &format!(
                "  all:\n    - name: T\n      operator: target_is_not_sorted_by{flag}\n      value:\n        - name: K0\n          sort_order: asc\n      within: G"
            ),
            "",
        );
        let batches = vec![ns_batch(
            DataType::Int64,
            &[Some("1"), Some("3")],
            &[Some("g"), Some("g")],
            &[Some("2024-01-01"), Some("2024-01-02")],
            &[None, None],
        )];
        let report = evaluate_yaml(
            &yaml,
            "ds.xpt",
            &batches,
            "DS",
            "EVENTS",
            &Budget::default(),
        );
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "flag: {flag:?}"
        );
        assert_eq!(finding_rows(&report), expected, "flag: {flag:?}");
    }
}

#[test]
fn non_strict_boolean_composition_and_budget_rollback() {
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), Some("3"), Some("2")],
        &[Some("g"), Some("g"), Some("g")],
        &[Some("2024-01-01"), Some("2024-01-02"), Some("2024-01-03")],
        &[None, None, None],
    )];
    let built = Rule::record_data(
        Plan::all([Plan::target_is_not_sorted_by(
            "T",
            vec!["G".to_string()],
            vec![asc("K0")],
            None,
            false,
        )
        .unwrap()]),
        "out of order",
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
    assert_eq!(finding_rows(report), [1, 2]);

    let budget = Budget::new(Some(1), None);
    let plan = ns_plan(true, vec![asc("K0")], None, false);
    assert!(plan.collect(Some(&batches), &budget).is_err());
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn non_strict_mixed_date_and_text_comparators_stay_deterministic() {
    // Mixed parseable dates and non-date text must form a total
    // order: `"2005-10-3" < "2005-10-08"` as dates, parseable dates
    // before non-parseable text, bytes otherwise. Sorting never
    // panics and repeats identically.
    let groups: &[Option<&str>] = &[Some("g"), Some("g"), Some("g")];
    let keys = vec![asc("K0")];
    let comparators: &[Option<&str>] = &[Some("2005-10-3"), Some("2005-10-08"), Some("2005-10-2X")];
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), Some("2"), Some("3")],
        groups,
        comparators,
        &[None, None, None],
    )];
    let first = tags_of(&ns_plan(true, keys.clone(), None, false), &batches);
    for _ in 0..8 {
        assert_eq!(
            tags_of(&ns_plan(true, keys.clone(), None, false), &batches),
            first
        );
    }
    // The comparator order `2005-10-3 < 2005-10-08 < 2005-10-2X`
    // agrees with the target order everywhere.
    assert_eq!(first, vec!["pass", "pass", "pass"]);
    // The non-date text never overlaps the parseable dates.
    assert_eq!(
        tags_of(&ns_plan(false, keys, None, false), &batches),
        vec!["fail", "fail", "fail"]
    );
}

#[test]
fn non_strict_malformed_pseudo_dates_are_plain_text() {
    let keys = vec![asc("K0")];
    // Each malformed pseudo-date pairs with a date it would overlap
    // or tie if it parsed. Comparator order agrees with the target
    // order, so any failure can only come from treating the
    // malformed text as a date.
    let cases: &[(&[&str], &[&str], &str)] = &[
        // A signed year is rejected: `+2005` would otherwise equal
        // year `2005` and overlap the finer `2005-10-08`.
        (&["2005-10-08", "+2005"], &["1", "2"], "signed year"),
        // A trailing bare `T` is rejected: `2005-10-08T` would
        // otherwise tie `2005-10-08` and keep the inverted targets
        // sorted.
        (&["2005-10-08", "2005-10-08T"], &["2", "1"], "trailing T"),
        // A time without a day is rejected: `2005-10T12:00` would
        // otherwise overlap the finer `2005-10-08`.
        (
            &["2005-10-08", "2005-10T12:00"],
            &["1", "2"],
            "time without day",
        ),
    ];
    for &(comparators, targets, label) in cases {
        let comparator_refs: Vec<Option<&str>> =
            comparators.iter().map(|text| Some(*text)).collect();
        let target_refs: Vec<Option<&str>> = targets.iter().map(|text| Some(*text)).collect();
        let groups: Vec<Option<&str>> = comparators.iter().map(|_| Some("g")).collect();
        let nulls: Vec<Option<&str>> = comparators.iter().map(|_| None).collect();
        let batches = vec![ns_batch(
            DataType::Int64,
            &target_refs,
            &groups,
            &comparator_refs,
            &nulls,
        )];
        let negative = tags_of(&ns_plan(true, keys.clone(), None, false), &batches);
        let positive = tags_of(&ns_plan(false, keys.clone(), None, false), &batches);
        for (negative, positive) in negative.iter().zip(&positive) {
            assert!(negative != positive, "{label}: polarities complement");
        }
        if label == "trailing T" {
            // The text key sorts after the parseable date while the
            // targets invert that order, so neither row is sorted.
            assert_eq!(negative, vec!["fail", "fail"], "{label}");
        } else {
            // Comparator order agrees with the target order and no
            // overlap exists: every row is sorted.
            assert_eq!(negative, vec!["pass", "pass"], "{label}");
        }
    }
    // A whole-second time and its `.000` fraction compare equal: the
    // comparator tie keeps both rows sorted by position.
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), Some("2")],
        &[Some("g"), Some("g")],
        &[Some("2005-10-08T12:30:05"), Some("2005-10-08T12:30:05.000")],
        &[None, None],
    )];
    assert_eq!(
        tags_of(&ns_plan(true, keys.clone(), None, false), &batches),
        vec!["pass", "pass"]
    );
    assert_eq!(
        tags_of(&ns_plan(false, keys, None, false), &batches),
        vec!["fail", "fail"]
    );
}

#[test]
fn non_strict_null_and_empty_group_keys_stay_distinct() {
    // Null and `""` `within` keys must not fold together: the
    // overlapping month/day pair below only overlaps when both rows
    // share one group.
    let keys = vec![asc("K0")];
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), Some("2")],
        &[None, Some("")],
        &[Some("2024-05"), Some("2024-05-08")],
        &[None, None],
    )];
    assert_eq!(
        tags_of(&ns_plan(true, keys.clone(), None, false), &batches),
        vec!["pass", "pass"]
    );
    // Sharing the empty-string group, the same two dates overlap.
    let batches = vec![ns_batch(
        DataType::Int64,
        &[Some("1"), Some("2")],
        &[Some(""), Some("")],
        &[Some("2024-05"), Some("2024-05-08")],
        &[None, None],
    )];
    assert_eq!(
        tags_of(&ns_plan(true, keys, None, false), &batches),
        vec!["fail", "fail"]
    );
}

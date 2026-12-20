//! Public `evaluate_rule_on_submission` acceptance tests for the
//! joined trial-arm order shape (CORE-900001): a `Sensitivity:
//! Record` Record Data rule whose Basic `Match Datasets`
//! LEFT-joins DM on `USUBJID` beside one TA-domain grouped
//! `TAETORD` `distinct`, and whose Check pairs the
//! `TAETORD is_not_contained_by $id` membership leaf with the
//! `is_not_ordered_set` whole-table leaf — both lowered to virtual
//! Boolean columns projected per joined row.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    BasicMatch, Budget, CheckOutcome, DatasetEntry, ExecutionStatus, JoinType, OutputValue, Plan,
    Rule, RuleOperation, Scope, Sensitivity, evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// The pinned CORE-900001 rule (CG0418, verbatim).
const TAETORD_ORDER_CONSISTENCY_RULE: &str =
    include_str!("../fixtures/composed/taetord_order_consistency.yaml");

/// The AE target — `USUBJID` plus a numeric `TAETORD`.
fn ae_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ae-id")
        .with_domain("AE")
        .with_class("EVENTS")
}

/// The DM match source carrying `USUBJID`/`ARM`.
fn dm_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("dm-id")
        .with_name("DM")
        .with_domain("DM")
        .with_class("SPECIAL PURPOSE")
}

/// The TA operation source — excluded from the scope but resolvable
/// by domain.
fn ta_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ta-id")
        .with_domain("TA")
        .with_class("TRIAL DESIGN")
}

/// A loader that serves a fixed map and records every requested ID.
fn map_loader<'a>(
    tables: &'a HashMap<String, Vec<RecordBatch>>,
    calls: &'a RefCell<Vec<String>>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + 'a {
    move |id| {
        calls.borrow_mut().push(id.to_string());
        Ok(tables.get(id).cloned())
    }
}

/// Runs the submission API over `entries` and selects `selected`'s
/// own report.
fn eval<'a>(
    yaml: &str,
    selected: DatasetEntry<'_>,
    entries: &'a [DatasetEntry<'a>],
    tables: &'a HashMap<String, Vec<RecordBatch>>,
) -> TestReport {
    let calls = RefCell::new(Vec::new());
    TestReport::Selected(select(
        evaluate_rule_on_submission(
            yaml,
            entries,
            &Budget::default(),
            map_loader(tables, &calls),
        )
        .unwrap(),
        selected.id(),
    ))
}

/// `(left global_row, right global_row)` pairs of the findings.
fn origin_pairs(report: &core_rs::RuleReport) -> Vec<(usize, Option<usize>)> {
    report
        .record_findings()
        .iter()
        .map(|finding| {
            (
                finding.origin().global_row,
                finding
                    .matched_origin()
                    .map(|(_, origin)| origin.global_row),
            )
        })
        .collect()
}

/// The declared `(name, value)` output pairs of one finding.
fn finding_values(finding: &core_rs::RecordFinding) -> Vec<(&str, &OutputValue)> {
    finding
        .values()
        .iter()
        .map(|value| (value.name(), value.value()))
        .collect()
}

/// The DM right table: `A` arms `PBO`, `B` arms `DRUG`, `D` arms an
/// arm TA never defines; `C` has no DM row (LEFT join keeps it with
/// a null ARM).
fn dm_table() -> Vec<RecordBatch> {
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("ARM", DataType::Utf8, true),
    ]);
    vec![batch(
        dm_schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("B"), Some("D")])),
            ("ARM", utf8(&[Some("PBO"), Some("DRUG"), Some("UNKNOWN")])),
        ],
    )]
}

/// The TA source: `PBO` orders {1, 3}, `DRUG` orders {2, 4};
/// `UNKNOWN` never appears.
fn ta_table() -> Vec<RecordBatch> {
    let ta_schema = schema(&[
        ("ARM", DataType::Utf8, true),
        ("TAETORD", DataType::Int64, true),
    ]);
    vec![
        batch(
            ta_schema.clone(),
            vec![
                ("ARM", utf8(&[Some("PBO"), Some("PBO")])),
                ("TAETORD", int64(&[Some(1), Some(3)])),
            ],
        ),
        batch(
            ta_schema,
            vec![
                ("ARM", utf8(&[Some("DRUG"), Some("DRUG"), None])),
                ("TAETORD", int64(&[Some(2), Some(4), Some(9)])),
            ],
        ),
    ]
}

// ---------------------------------------------------------------------------
// CORE-900001: verbatim YAML
// ---------------------------------------------------------------------------

/// AE `USUBJID`/`TAETORD` across two batches. `A@1` (TAETORD `2`) is
/// not in `PBO`'s {1,3} set — a membership failure with the matched
/// DM origin. `B`'s two rows (global rows 3/4, in different
/// batches) hold {4,2} — both members of `DRUG` but decreasing, so
/// the whole group fails the ordered-set leaf. `C@5` has no DM row
/// — the null ARM fails its populated `5`. `D@6` arms `UNKNOWN`
/// (no TA set) — its populated `1` fails. `A@0` (`1`), `A@2`
/// (null), and the null-ARM TA row never fail.
#[test]
fn trial_arm_order_evaluation() {
    let inventory = [ae_entry(), dm_entry(), ta_entry()];
    let ae_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("TAETORD", DataType::Int64, true),
    ]);
    let ae = vec![
        batch(
            ae_schema.clone(),
            vec![
                (
                    "USUBJID",
                    utf8(&[Some("A"), Some("A"), Some("A"), Some("B")]),
                ),
                ("TAETORD", int64(&[Some(1), Some(2), None, Some(4)])),
            ],
        ),
        batch(
            ae_schema,
            vec![
                ("USUBJID", utf8(&[Some("B"), Some("C"), Some("D")])),
                ("TAETORD", int64(&[Some(2), Some(5), Some(1)])),
            ],
        ),
    ];
    let mut tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    tables.insert("ae-id".to_string(), ae);
    tables.insert("dm-id".to_string(), dm_table());
    tables.insert("ta-id".to_string(), ta_table());

    let report = eval(
        TAETORD_ORDER_CONSISTENCY_RULE,
        ae_entry(),
        &inventory,
        &tables,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.matched_dataset_id(), Some("dm-id"));

    // Left global rows: A@1 membership; B@3/B@4 ordered-set group;
    // C@5 unmatched null-ARM; D@6 arm without a TA set. Right
    // global rows: A/B/D match DM rows 0/1/2; C has none.
    assert_eq!(
        origin_pairs(&report),
        vec![
            (1, Some(0)),
            (3, Some(1)),
            (4, Some(1)),
            (5, None),
            (6, Some(2)),
        ]
    );

    let findings = report.record_findings();
    assert_eq!(findings.len(), 5);
    assert_eq!(
        finding_values(&findings[0]),
        vec![
            ("USUBJID", &OutputValue::Text("A".to_string())),
            ("TAETORD", &OutputValue::Int64(2)),
            ("ARM", &OutputValue::Text("PBO".to_string())),
        ]
    );
    assert_eq!(
        finding_values(&findings[4]),
        vec![
            ("USUBJID", &OutputValue::Text("D".to_string())),
            ("TAETORD", &OutputValue::Int64(1)),
            ("ARM", &OutputValue::Text("UNKNOWN".to_string())),
        ]
    );
}

/// The code-built counterpart: `Plan::any` of the two `all`
/// branches with `is_not_contained_by_operation` +
/// `is_not_ordered_set`, a `RuleOperation::distinct` grouped by `ARM`
/// with `domain: TA`, and a Basic DM `USUBJID` LEFT match.
#[test]
fn code_built_parity() {
    let inventory = [ae_entry(), dm_entry(), ta_entry()];
    let ae_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("TAETORD", DataType::Int64, true),
    ]);
    let ae = vec![batch(
        ae_schema,
        vec![
            (
                "USUBJID",
                utf8(&[Some("A"), Some("A"), Some("B"), Some("B")]),
            ),
            ("TAETORD", int64(&[Some(1), Some(2), Some(4), Some(2)])),
        ],
    )];
    let mut tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    tables.insert("ae-id".to_string(), ae);
    tables.insert("dm-id".to_string(), dm_table());
    tables.insert("ta-id".to_string(), ta_table());

    let yaml = eval(
        TAETORD_ORDER_CONSISTENCY_RULE,
        ae_entry(),
        &inventory,
        &tables,
    );
    let built = select(
        Rule::record_data(
            Plan::any([
                Plan::all([
                    Plan::exists("TAETORD"),
                    Plan::non_empty("TAETORD"),
                    Plan::is_not_contained_by_operation("TAETORD", "$ta_taetord_for_arm", false),
                ]),
                Plan::all([
                    Plan::exists("TAETORD"),
                    Plan::non_empty("TAETORD"),
                    Plan::is_not_ordered_set("TAETORD", vec!["USUBJID".to_string()]).unwrap(),
                ]),
            ]),
            "TAETORD does not match the element order defined in TA for the record's ARM.",
            Sensitivity::Record,
        )
        .with_id("SYNTH-COMP-014")
        .with_operations(vec![
            RuleOperation::distinct(
                "$ta_taetord_for_arm",
                "TAETORD",
                Some(vec!["ARM".to_string()]),
            )
            .with_domain("TA"),
        ])
        .with_basic_match(BasicMatch::new(
            "DM",
            vec![("USUBJID".to_string(), "USUBJID".to_string())],
            JoinType::Left,
        ))
        .with_output_variables(vec![
            "USUBJID".to_string(),
            "TAETORD".to_string(),
            "ARM".to_string(),
        ])
        .with_scope(
            Scope::default()
                .with_classes_include(vec!["ALL".to_string()])
                .with_domains_exclude(vec!["TA".to_string(), "DM".to_string()]),
        )
        .evaluate_on_submission(
            &inventory,
            &Budget::default(),
            map_loader(&tables, &RefCell::new(Vec::new())),
        )
        .unwrap(),
        "ae-id",
    );

    assert_eq!(built.status(), yaml.status());
    assert_eq!(built.outcome(), yaml.outcome());
    assert_eq!(built.matched_dataset_id(), yaml.matched_dataset_id());
    assert_eq!(origin_pairs(&built), origin_pairs(&yaml));
    for (built_finding, yaml_finding) in built.record_findings().iter().zip(yaml.record_findings())
    {
        assert_eq!(finding_values(built_finding), finding_values(yaml_finding));
    }
}

/// `Float64` members normalize to integers only when they
/// round-trip: TA holds Float64 `2.0` and `9007199254740992.0`
/// (`2^53`) — an `Int64` `2` matches the former while the exact
/// `Int64` `2^53 + 1` is never rounded into `2^53` and fails.
/// A `Float64` `1.5` member matches only itself.
#[test]
fn numeric_key_exactness() {
    let inventory = [ae_entry(), dm_entry(), ta_entry()];
    let ta_schema = schema(&[
        ("ARM", DataType::Utf8, true),
        ("TAETORD", DataType::Float64, true),
    ]);
    let ta = vec![batch(
        ta_schema,
        vec![
            ("ARM", utf8(&[Some("PBO"), Some("PBO"), Some("PBO")])),
            (
                "TAETORD",
                float64(&[Some(2.0), Some(9007199254740992.0), Some(1.5)]),
            ),
        ],
    )];
    let ae_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("TAETORD", DataType::Float64, true),
    ]);
    let ae = vec![batch(
        ae_schema,
        vec![
            (
                "USUBJID",
                utf8(&[Some("A"), Some("B"), Some("E"), Some("F")]),
            ),
            (
                "TAETORD",
                float64(&[
                    Some(2.0),
                    Some(1.5),
                    Some(9007199254740994.0),
                    Some(f64::NAN),
                ]),
            ),
        ],
    )];
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("ARM", DataType::Utf8, true),
    ]);
    let dm = vec![batch(
        dm_schema,
        vec![
            (
                "USUBJID",
                utf8(&[Some("A"), Some("B"), Some("E"), Some("F")]),
            ),
            (
                "ARM",
                utf8(&[Some("PBO"), Some("PBO"), Some("PBO"), Some("PBO")]),
            ),
        ],
    )];
    let mut tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    tables.insert("ae-id".to_string(), ae);
    tables.insert("dm-id".to_string(), dm);
    tables.insert("ta-id".to_string(), ta);

    let report = eval(
        TAETORD_ORDER_CONSISTENCY_RULE,
        ae_entry(),
        &inventory,
        &tables,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // `2.0` and `1.5` are members; `2^53+2` is not `2^53`; NaN is
    // not a member and fails negative membership.
    assert_eq!(origin_pairs(&report), vec![(2, Some(2)), (3, Some(3))]);
}

/// The same `Float64` set against an `Int64` target: `2` matches
/// `2.0`; `2^53 + 1` survives unrounded and fails.
#[test]
fn large_int64_not_rounded() {
    let inventory = [ae_entry(), dm_entry(), ta_entry()];
    let ta_schema = schema(&[
        ("ARM", DataType::Utf8, true),
        ("TAETORD", DataType::Float64, true),
    ]);
    let ta = vec![batch(
        ta_schema,
        vec![
            ("ARM", utf8(&[Some("PBO"), Some("PBO")])),
            ("TAETORD", float64(&[Some(2.0), Some(9007199254740992.0)])),
        ],
    )];
    let ae_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("TAETORD", DataType::Int64, true),
    ]);
    let ae = vec![batch(
        ae_schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("A")])),
            ("TAETORD", int64(&[Some(2), Some(9007199254740993)])),
        ],
    )];
    let mut tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    tables.insert("ae-id".to_string(), ae);
    tables.insert("dm-id".to_string(), dm_table());
    tables.insert("ta-id".to_string(), ta);

    let report = eval(
        TAETORD_ORDER_CONSISTENCY_RULE,
        ae_entry(),
        &inventory,
        &tables,
    );
    assert_eq!(origin_pairs(&report), vec![(1, Some(0))]);
}

/// A missing TA source is the operation's `missing_input` —
/// reported Incomplete on the target report, not fabricated empty
/// sets.
#[test]
fn missing_ta() {
    let inventory = [ae_entry(), dm_entry(), ta_entry()];
    let ae_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("TAETORD", DataType::Int64, true),
    ]);
    let ae = vec![batch(
        ae_schema,
        vec![
            ("USUBJID", utf8(&[Some("A")])),
            ("TAETORD", int64(&[Some(1)])),
        ],
    )];
    let mut tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    tables.insert("ae-id".to_string(), ae);
    tables.insert("dm-id".to_string(), dm_table());
    // No "ta-id" table.

    let report = eval(
        TAETORD_ORDER_CONSISTENCY_RULE,
        ae_entry(),
        &inventory,
        &tables,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| &*d.code), Some("missing_input"));
}

/// The grouped set and the source order check do not depend on trial-arm column names.
#[test]
fn grouped_membership_and_order_compose_on_renamed_columns() {
    let yaml = TAETORD_ORDER_CONSISTENCY_RULE
        .replace("TAETORD", "SEQNO")
        .replace("ARM", "COHORT");
    let sequence_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("SEQNO", DataType::Int64, true),
    ]);
    let cohort_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("COHORT", DataType::Utf8, true),
    ]);
    let set_schema = schema(&[
        ("COHORT", DataType::Utf8, true),
        ("SEQNO", DataType::Int64, true),
    ]);
    let tables = HashMap::from([
        (
            "ae-id".to_string(),
            vec![batch(
                sequence_schema,
                vec![
                    ("USUBJID", utf8(&[Some("A"), Some("A"), Some("B")])),
                    ("SEQNO", int64(&[Some(2), Some(1), Some(4)])),
                ],
            )],
        ),
        (
            "dm-id".to_string(),
            vec![batch(
                cohort_schema,
                vec![
                    ("USUBJID", utf8(&[Some("A"), Some("B")])),
                    ("COHORT", utf8(&[Some("PBO"), Some("PBO")])),
                ],
            )],
        ),
        (
            "ta-id".to_string(),
            vec![batch(
                set_schema,
                vec![
                    ("COHORT", utf8(&[Some("PBO"), Some("PBO")])),
                    ("SEQNO", int64(&[Some(1), Some(2)])),
                ],
            )],
        ),
    ]);
    let inventory = [ae_entry(), dm_entry(), ta_entry()];
    let report = eval(&yaml, ae_entry(), &inventory, &tables);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        origin_pairs(&report),
        [(0, Some(0)), (1, Some(0)), (2, Some(1))]
    );
}

// ---------------------------------------------------------------------------
// `$id` output + shared-DAG + right-column guardrails
// ---------------------------------------------------------------------------

/// `Outcome.Output Variables` may declare the `distinct` `$id`:
/// each finding's `DM.ARM` cell selects that arm's TA `TAETORD`
/// set as a typed `Int64` list in first-occurrence order — an arm
/// TA never defines resolves the typed-empty list.
#[test]
fn trial_arm_dollar_id_output() {
    let yaml = TAETORD_ORDER_CONSISTENCY_RULE.replacen(
        "    - USUBJID\n    - TAETORD\n    - ARM",
        "    - USUBJID\n    - TAETORD\n    - ARM\n    - $ta_taetord_for_arm",
        1,
    );
    let inventory = [ae_entry(), dm_entry(), ta_entry()];
    let ae_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("TAETORD", DataType::Int64, true),
    ]);
    let ae = vec![batch(
        ae_schema,
        vec![
            (
                "USUBJID",
                utf8(&[Some("A"), Some("B"), Some("C"), Some("D")]),
            ),
            ("TAETORD", int64(&[Some(2), Some(5), Some(7), Some(1)])),
        ],
    )];
    let mut tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    tables.insert("ae-id".to_string(), ae);
    tables.insert("dm-id".to_string(), dm_table());
    tables.insert("ta-id".to_string(), ta_table());

    let report = eval(&yaml, ae_entry(), &inventory, &tables);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    // A(2∉{1,3}), B(5∉{2,4}), C(null ARM), D(UNKNOWN arm) all fail
    // membership — each finding's list is its own arm's set.
    assert_eq!(
        origin_pairs(&report),
        vec![(0, Some(0)), (1, Some(1)), (2, None), (3, Some(2))]
    );
    fn set(finding: &core_rs::RecordFinding) -> &OutputValue {
        finding
            .values()
            .iter()
            .find(|value| value.name() == "$ta_taetord_for_arm")
            .expect("the declared $id output")
            .value()
    }
    assert_eq!(set(&findings[0]), &OutputValue::Int64List(vec![1, 3]));
    assert_eq!(set(&findings[1]), &OutputValue::Int64List(vec![2, 4]));
    assert_eq!(set(&findings[2]), &OutputValue::Int64List(vec![]));
    assert_eq!(set(&findings[3]), &OutputValue::Int64List(vec![]));

    // Code-built parity — the same `$id` among `output_variables`.
    let built = select(
        Rule::record_data(
            Plan::any([
                Plan::all([
                    Plan::exists("TAETORD"),
                    Plan::non_empty("TAETORD"),
                    Plan::is_not_contained_by_operation("TAETORD", "$ta_taetord_for_arm", false),
                ]),
                Plan::all([
                    Plan::exists("TAETORD"),
                    Plan::non_empty("TAETORD"),
                    Plan::is_not_ordered_set("TAETORD", vec!["USUBJID".to_string()]).unwrap(),
                ]),
            ]),
            "msg",
            Sensitivity::Record,
        )
        .with_operations(vec![
            RuleOperation::distinct(
                "$ta_taetord_for_arm",
                "TAETORD",
                Some(vec!["ARM".to_string()]),
            )
            .with_domain("TA"),
        ])
        .with_basic_match(BasicMatch::new(
            "DM",
            vec![("USUBJID".to_string(), "USUBJID".to_string())],
            JoinType::Left,
        ))
        .with_output_variables(vec![
            "USUBJID".to_string(),
            "TAETORD".to_string(),
            "ARM".to_string(),
            "$ta_taetord_for_arm".to_string(),
        ])
        .with_scope(
            Scope::default()
                .with_classes_include(vec!["ALL".to_string()])
                .with_domains_exclude(vec!["TA".to_string(), "DM".to_string()]),
        )
        .evaluate_on_submission(
            &inventory,
            &Budget::default(),
            map_loader(&tables, &RefCell::new(Vec::new())),
        )
        .unwrap(),
        "ae-id",
    );
    assert_eq!(built.status(), report.status());
    assert_eq!(origin_pairs(&built), origin_pairs(&report));
    for (built_finding, yaml_finding) in
        built.record_findings().iter().zip(report.record_findings())
    {
        assert_eq!(finding_values(built_finding), finding_values(yaml_finding));
    }
}

/// A `Float64` TA `TAETORD` column types the `$id` output
/// `Float64List` — integral floats reconstruct exactly through the
/// normalized `Integer` keys.
#[test]
fn trial_arm_dollar_id_output_float64() {
    let yaml = TAETORD_ORDER_CONSISTENCY_RULE.replacen(
        "    - USUBJID\n    - TAETORD\n    - ARM",
        "    - USUBJID\n    - TAETORD\n    - ARM\n    - $ta_taetord_for_arm",
        1,
    );
    let inventory = [ae_entry(), dm_entry(), ta_entry()];
    let ae_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("TAETORD", DataType::Int64, true),
    ]);
    let ae = vec![batch(
        ae_schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("A")])),
            ("TAETORD", int64(&[Some(1), Some(9)])),
        ],
    )];
    let ta_schema = schema(&[
        ("ARM", DataType::Utf8, true),
        ("TAETORD", DataType::Float64, true),
    ]);
    let ta = vec![batch(
        ta_schema,
        vec![
            ("ARM", utf8(&[Some("PBO"), Some("PBO")])),
            ("TAETORD", float64(&[Some(1.0), Some(3.5)])),
        ],
    )];
    let mut tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    tables.insert("ae-id".to_string(), ae);
    tables.insert("dm-id".to_string(), dm_table());
    tables.insert("ta-id".to_string(), ta);

    let report = eval(&yaml, ae_entry(), &inventory, &tables);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // A@0 (1 = 1.0 member) passes; A@1 (9 not a member) fails.
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(
        findings[0]
            .values()
            .iter()
            .find(|value| value.name() == "$ta_taetord_for_arm")
            .expect("the declared $id output")
            .value(),
        &OutputValue::Float64List(vec![1.0, 3.5])
    );
}

/// A wrong-typed right `DM.ARM` column never silently reads as an
/// absent arm — the bind errors before any span scan.
#[test]
fn trial_arm_wrong_typed_dm_arm_errors() {
    let inventory = [ae_entry(), dm_entry(), ta_entry()];
    let ae_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("TAETORD", DataType::Int64, true),
    ]);
    let ae = vec![batch(
        ae_schema,
        vec![
            ("USUBJID", utf8(&[Some("A")])),
            ("TAETORD", int64(&[Some(1)])),
        ],
    )];
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("ARM", DataType::Int64, true),
    ]);
    let dm = vec![batch(
        dm_schema,
        vec![("USUBJID", utf8(&[Some("A")])), ("ARM", int64(&[Some(7)]))],
    )];
    let mut tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    tables.insert("ae-id".to_string(), ae);
    tables.insert("dm-id".to_string(), dm);
    tables.insert("ta-id".to_string(), ta_table());

    let report = eval(
        TAETORD_ORDER_CONSISTENCY_RULE,
        ae_entry(),
        &inventory,
        &tables,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.diagnostic().is_some());
}

/// A code-built check that shares its proof leaves across 25 cloned
/// positions walks and rewrites the shared DAG once per node — the
/// deduped proof still adopts and the bound check evaluates like
/// the two-leaf shape.
#[test]
fn trial_arm_shared_dag_dedup() {
    let membership = Plan::is_not_contained_by_operation("TAETORD", "$ta_taetord_for_arm", false);
    let order = Plan::is_not_ordered_set("TAETORD", vec!["USUBJID".to_string()]).unwrap();
    let mut leaves: Vec<Plan> = Vec::new();
    for _ in 0..25 {
        leaves.push(membership.clone());
        leaves.push(order.clone());
    }
    let inventory = [ae_entry(), dm_entry(), ta_entry()];
    let ae_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("TAETORD", DataType::Int64, true),
    ]);
    let ae = vec![batch(
        ae_schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("A")])),
            ("TAETORD", int64(&[Some(9), Some(8)])),
        ],
    )];
    let mut tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    tables.insert("ae-id".to_string(), ae);
    tables.insert("dm-id".to_string(), dm_table());
    tables.insert("ta-id".to_string(), ta_table());

    let built = select(
        Rule::record_data(Plan::all(leaves), "msg", Sensitivity::Record)
            .with_operations(vec![
                RuleOperation::distinct(
                    "$ta_taetord_for_arm",
                    "TAETORD",
                    Some(vec!["ARM".to_string()]),
                )
                .with_domain("TA"),
            ])
            .with_basic_match(BasicMatch::new(
                "DM",
                vec![("USUBJID".to_string(), "USUBJID".to_string())],
                JoinType::Left,
            ))
            .with_scope(
                Scope::default()
                    .with_classes_include(vec!["ALL".to_string()])
                    .with_domains_exclude(vec!["TA".to_string(), "DM".to_string()]),
            )
            .evaluate_on_submission(
                &inventory,
                &Budget::default(),
                map_loader(&tables, &RefCell::new(Vec::new())),
            )
            .unwrap(),
        "ae-id",
    );
    assert_eq!(built.status(), ExecutionStatus::Succeeded);
    assert_eq!(built.outcome(), Some(CheckOutcome::Fail));
    // Both A rows hold non-member orders {9,8} — the decreasing
    // group also fails the ordered set, so `all` fires on each.
    assert_eq!(origin_pairs(&built), vec![(0, Some(0)), (1, Some(0))]);
}

/// The retained `$id` list payload charges the result permit for
/// the report's lifetime: holding the list-bearing report measures
/// more result bytes than the same report without the declared
/// output, and every reservation releases when the report drops.
#[test]
fn trial_arm_dollar_id_output_result_charge() {
    let yaml_with = TAETORD_ORDER_CONSISTENCY_RULE.replacen(
        "    - USUBJID\n    - TAETORD\n    - ARM",
        "    - USUBJID\n    - TAETORD\n    - ARM\n    - $ta_taetord_for_arm",
        1,
    );
    let inventory = [ae_entry(), dm_entry(), ta_entry()];
    let ae_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("TAETORD", DataType::Int64, true),
    ]);
    let ae = vec![batch(
        ae_schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("A")])),
            ("TAETORD", int64(&[Some(2), Some(9)])),
        ],
    )];
    let mut tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    tables.insert("ae-id".to_string(), ae);
    tables.insert("dm-id".to_string(), dm_table());
    tables.insert("ta-id".to_string(), ta_table());

    let budget = Budget::default();
    let run = |yaml: &str| {
        select(
            evaluate_rule_on_submission(yaml, &inventory, &budget, |id: &str| {
                Ok::<_, String>(tables.get(id).cloned())
            })
            .unwrap(),
            "ae-id",
        )
    };
    let with = run(&yaml_with);
    assert_eq!(with.status(), ExecutionStatus::Succeeded);
    let with_usage = budget.usage().1;
    drop(with);
    assert_eq!(budget.usage(), (0, 0));

    let without = run(TAETORD_ORDER_CONSISTENCY_RULE);
    let without_usage = budget.usage().1;
    drop(without);
    assert_eq!(budget.usage(), (0, 0));

    assert!(with_usage > without_usage);
}

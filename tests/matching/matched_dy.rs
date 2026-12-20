//! Public `evaluate_rule_on_submission` acceptance tests for the
//! joined `dy` operation — a lone `dy` beside a Basic `Match
//! Datasets` projecting the per-pair `Int64` study-day difference
//! of a target date column against the matched table's `RFSTDTC`
//! (CORE-900001/000552/000553).

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    BasicMatch, Budget, CheckOutcome, Column, DatasetEntry, EqualityConversion, ExecutionStatus,
    JoinType, Operand, OutputValue, Plan, Rule, RuleOperation, Scope, Sensitivity,
    evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// The pinned synthetic `--DY` computation fixture.
const DY_COMPUTATION_CHECK_RULE: &str =
    include_str!("../fixtures/composed/dy_computation_check.yaml");

/// The pinned synthetic `--STDY` computation fixture.
const STDY_COMPUTATION_CHECK_RULE: &str =
    include_str!("../fixtures/composed/stdy_computation_check.yaml");

/// The pinned synthetic `--ENDY` computation fixture.
const ENDY_COMPUTATION_CHECK_RULE: &str =
    include_str!("../fixtures/composed/endy_computation_check.yaml");

/// An EX target (`--DTC`/`--DY` columns) for CORE-900001.
fn ex_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ex-id")
        .with_domain("EX")
        .with_class("EVENTS")
}

/// An AE target (`--STDTC`/`--STDY`, `--ENDTC`/`--ENDY`) for
/// CORE-900002/000553 — both rules exclude the DM domain.
fn ae_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ae-id")
        .with_domain("AE")
        .with_class("EVENTS")
}

/// The DM match source carrying `USUBJID`/`RFSTDTC`.
fn dm_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("dm-id")
        .with_name("DM")
        .with_domain("DM")
        .with_class("SPECIAL PURPOSE")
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

/// The `(USUBJID, --DTC, --DY)` target schema used by the EX and AE
/// fixtures.
fn target_schema(
    date: &str,
    day: &str,
    day_type: DataType,
) -> std::sync::Arc<arrow_schema::Schema> {
    schema(&[
        ("USUBJID", DataType::Utf8, true),
        (date, DataType::Utf8, true),
        (day, day_type, true),
    ])
}

/// The `(USUBJID, RFSTDTC)` DM right table in two batches: `A` is
/// keyed twice so one left row expands to two pairs — global rows
/// `A@0`, `A@1`, `B@2`.
fn dm_table() -> Vec<RecordBatch> {
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("RFSTDTC", DataType::Utf8, true),
    ]);
    vec![
        batch(
            dm_schema.clone(),
            vec![
                ("USUBJID", utf8(&[Some("A")])),
                ("RFSTDTC", utf8(&[Some("2020-01-01")])),
            ],
        ),
        batch(
            dm_schema,
            vec![
                ("USUBJID", utf8(&[Some("A"), Some("B")])),
                ("RFSTDTC", utf8(&[Some("2020-01-02"), Some("2020-02-01")])),
            ],
        ),
    ]
}

// ---------------------------------------------------------------------------
// CORE-900001: `--DY` vs the joined `dy(--DTC, DM.RFSTDTC)`
// ---------------------------------------------------------------------------

/// EX `USUBJID`/`EXDTC`/`EXDY` over three batches — including an
/// empty one — against the duplicated right `A` key. `(A, A@0)`
/// computes `dy = 6` matching `EXDY`; `(A, A@1)` computes `5` and
/// fails. `C` has no right pair under the inner join; the second
/// `B` row computes the negative `dy = -1`; the last `B` row's
/// partial `EXDTC` fails `is_complete_date` before the comparison.
#[test]
fn ex_joined_dy() {
    let inventory = [ex_entry(), dm_entry()];
    let ex_schema = target_schema("EXDTC", "EXDY", DataType::Int64);
    let ex = vec![
        batch(
            ex_schema.clone(),
            vec![
                ("USUBJID", utf8(&[Some("A"), Some("B")])),
                ("EXDTC", utf8(&[Some("2020-01-06"), Some("2020-02-04")])),
                ("EXDY", int64(&[Some(6), Some(4)])),
            ],
        ),
        batch(
            ex_schema.clone(),
            vec![
                ("USUBJID", utf8(&[])),
                ("EXDTC", utf8(&[])),
                ("EXDY", int64(&[])),
            ],
        ),
        batch(
            ex_schema,
            vec![
                ("USUBJID", utf8(&[Some("C"), Some("B"), Some("B")])),
                (
                    "EXDTC",
                    utf8(&[Some("2020-01-10"), Some("2020-01-31"), Some("2020-02")]),
                ),
                ("EXDY", int64(&[Some(10), Some(-2), Some(99)])),
            ],
        ),
    ];
    let mut tables = HashMap::new();
    tables.insert("ex-id".to_string(), ex);
    tables.insert("dm-id".to_string(), dm_table());
    let report = eval(DY_COMPUTATION_CHECK_RULE, ex_entry(), &inventory, &tables);

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.matched_dataset_id(), Some("dm-id"));
    // `(0,1)`: the tied right `A` row whose `RFSTDTC` yields `dy = 5`
    // against `EXDY = 6`; `(3,2)`: the negative `dy = -1` against
    // `-2` (`0` would read as empty to the `non_empty` leaf).
    assert_eq!(origin_pairs(&report), vec![(0, Some(1)), (3, Some(2))]);
    let findings = report.record_findings();
    assert_eq!(
        finding_values(&findings[0]),
        vec![
            ("$value_dy_algorithm", &OutputValue::Int64(5)),
            ("EXDY", &OutputValue::Int64(6)),
            ("EXDTC", &OutputValue::Text("2020-01-06".to_string())),
            ("RFSTDTC", &OutputValue::Text("2020-01-02".to_string())),
        ]
    );
    assert_eq!(
        finding_values(&findings[1]),
        vec![
            ("$value_dy_algorithm", &OutputValue::Int64(-1)),
            ("EXDY", &OutputValue::Int64(-2)),
            ("EXDTC", &OutputValue::Text("2020-01-31".to_string())),
            ("RFSTDTC", &OutputValue::Text("2020-02-01".to_string())),
        ]
    );
}

/// Every computed `dy` matching its declared `--DY` yields no
/// findings — the `not_equal_to` leaf never holds.
#[test]
fn matching_dy_passes() {
    let inventory = [ex_entry(), dm_entry()];
    let ex_schema = target_schema("EXDTC", "EXDY", DataType::Int64);
    // `dy("2020-01-06", "2020-01-01") = 6` and `dy("2020-02-04",
    // "2020-02-01") = 4` — the duplicate `A@1` pair computes `5`,
    // which also mismatches nothing only when `EXDY` equals both —
    // impossible, so `A` still fails once on the second pair.
    let ex = table(
        ex_schema,
        vec![
            ("USUBJID", utf8(&[Some("B")])),
            ("EXDTC", utf8(&[Some("2020-02-04")])),
            ("EXDY", int64(&[Some(4)])),
        ],
    );
    let mut tables = HashMap::new();
    tables.insert("ex-id".to_string(), ex);
    tables.insert("dm-id".to_string(), dm_table());
    let report = eval(DY_COMPUTATION_CHECK_RULE, ex_entry(), &inventory, &tables);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

/// An incomplete `RFSTDTC` or `EXDTC` fails a guard leaf before the
/// `dy` comparison — no finding, and the same-day pair computes the
/// study-day `1`, never `0`.
#[test]
fn incomplete_dates_and_same_day() {
    let inventory = [ex_entry(), dm_entry()];
    let ex_schema = target_schema("EXDTC", "EXDY", DataType::Int64);
    let ex = table(
        ex_schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("B")])),
            ("EXDTC", utf8(&[Some("2020-01-01"), Some("not-a-date")])),
            ("EXDY", int64(&[Some(1), Some(1)])),
        ],
    );
    let mut tables = HashMap::new();
    tables.insert("ex-id".to_string(), ex);
    // `A@0`/`A@1` are the same day → `dy = 1`; `B@2` is complete.
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("RFSTDTC", DataType::Utf8, true),
    ]);
    let dm = vec![
        batch(
            dm_schema.clone(),
            vec![
                ("USUBJID", utf8(&[Some("A")])),
                ("RFSTDTC", utf8(&[Some("2020-01-01")])),
            ],
        ),
        batch(
            dm_schema,
            vec![
                ("USUBJID", utf8(&[Some("A"), Some("B")])),
                ("RFSTDTC", utf8(&[Some("2020-01"), Some("2020-02-01")])),
            ],
        ),
    ];
    tables.insert("dm-id".to_string(), dm);
    let report = eval(DY_COMPUTATION_CHECK_RULE, ex_entry(), &inventory, &tables);
    // `A` pairs: `dy("2020-01-01", "2020-01-01") = 1` passes; the
    // `A@1` pair's partial `RFSTDTC` fails `is_complete_date`. `B`'s
    // invalid `EXDTC` fails its own guard leaf.
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

/// A missing target `--DTC` column is guarded by the root `all`'s
/// `is_complete_date` leaf: the guard — and each absent `--DY`
/// column's `non_empty` leaf plus its direct `not_equal_to`
/// comparison against the `dy` result — rebinds to `Pass`, the
/// result projects as an all-null `Int64`, and the guarded names
/// resolve in `Output Variables`. Without the guard leaf the same
/// submission stays `incomplete` at the `dy` operation.
#[test]
fn absent_target_date() {
    let inventory = [ex_entry(), dm_entry()];
    let guardless = DY_COMPUTATION_CHECK_RULE.replacen(
        "    - name: --DTC\n      operator: is_complete_date\n",
        "",
        1,
    );
    assert_eq!(guardless.matches("is_complete_date").count(), 1);
    for has_day in [true, false] {
        let ex_schema = if has_day {
            schema(&[
                ("USUBJID", DataType::Utf8, true),
                ("EXDY", DataType::Int64, true),
            ])
        } else {
            schema(&[("USUBJID", DataType::Utf8, true)])
        };
        let mut columns = vec![("USUBJID", utf8(&[Some("A")]))];
        if has_day {
            columns.push(("EXDY", int64(&[Some(99)])));
        }
        let mut tables = HashMap::new();
        tables.insert("ex-id".to_string(), vec![batch(ex_schema, columns)]);
        tables.insert("dm-id".to_string(), dm_table());
        let report = eval(DY_COMPUTATION_CHECK_RULE, ex_entry(), &inventory, &tables);
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
        assert!(report.record_findings().is_empty());
        let report = eval(&guardless, ex_entry(), &inventory, &tables);
        assert_eq!(report.status(), ExecutionStatus::Incomplete);
        let diagnostic = report.diagnostic().unwrap();
        assert_eq!(&*diagnostic.code, "missing_attribute");
        assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
    }
}

/// `type_insensitive: numeric` adopts the joined `dy` result on the
/// operand side. Integral `Float64` study-day cells compare exactly
/// with the computed `Int64`: the first duplicate DM pair for `A`
/// passes (`6.0 == 6`), the second fails (`6.0 != 5`), while `B`'s
/// integral value passes. The projected operation result remains
/// typed `Int64` and the study-day output remains `Float64`.
#[test]
fn type_insensitive_numeric_compares_the_dy_operand() {
    let yaml = DY_COMPUTATION_CHECK_RULE.replacen(
        "    - name: --DY # checking failure criteria\n      operator: not_equal_to\n      value: $value_dy_algorithm # this is created in the operations statement that follows",
        "    - name: --DY\n      operator: not_equal_to\n      value: $value_dy_algorithm\n      type_insensitive: numeric",
        1,
    );
    assert!(yaml.contains("type_insensitive: numeric"));
    let inventory = [ex_entry(), dm_entry()];
    let ex_schema = target_schema("EXDTC", "EXDY", DataType::Float64);
    let ex = table(
        ex_schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("B")])),
            ("EXDTC", utf8(&[Some("2020-01-06"), Some("2020-02-04")])),
            ("EXDY", float64(&[Some(6.0), Some(4.0)])),
        ],
    );
    let mut tables = HashMap::new();
    tables.insert("ex-id".to_string(), ex);
    tables.insert("dm-id".to_string(), dm_table());
    let report = eval(&yaml, ex_entry(), &inventory, &tables);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origin_pairs(&report), vec![(0, Some(1))]);
    assert_eq!(
        finding_values(&report.record_findings()[0]),
        vec![
            ("$value_dy_algorithm", &OutputValue::Int64(5)),
            ("EXDY", &OutputValue::Float64(6.0)),
            ("EXDTC", &OutputValue::Text("2020-01-06".to_string())),
            ("RFSTDTC", &OutputValue::Text("2020-01-02".to_string())),
        ]
    );

    // The code-built twin keeps the `$id` on the comparison's value
    // side and reports the same joined pair and typed outputs.
    let built = select(
        Rule::record_data(
            Plan::all([
                Plan::non_empty("EXDY"),
                Plan::is_complete_date("EXDTC"),
                Plan::is_complete_date("RFSTDTC"),
                Plan::not_equal_to_with_conversion(
                    Column::Name("EXDY".to_string()),
                    Operand::Column(Column::Name("$value_dy_algorithm".to_string())),
                    EqualityConversion::Numeric,
                ),
            ]),
            "msg",
            Sensitivity::Record,
        )
        .with_operations(vec![RuleOperation::dy("$value_dy_algorithm", "--DTC")])
        .with_basic_match(BasicMatch::new(
            "DM",
            vec![("USUBJID".to_string(), "USUBJID".to_string())],
            JoinType::Inner,
        ))
        .with_output_variables(vec![
            "$value_dy_algorithm".to_string(),
            "--DY".to_string(),
            "--DTC".to_string(),
            "RFSTDTC".to_string(),
        ])
        .evaluate_on_submission(&inventory, &Budget::default(), |id: &str| {
            Ok::<_, String>(tables.get(id).cloned())
        })
        .unwrap(),
        "ex-id",
    );
    assert_eq!(built.status(), ExecutionStatus::Succeeded);
    assert_eq!(origin_pairs(&built), origin_pairs(&report));
    assert_eq!(
        finding_values(&built.record_findings()[0]),
        finding_values(&report.record_findings()[0])
    );
}

// ---------------------------------------------------------------------------
// CORE-900002/000553: the same shape on AE `--STDY`/`--ENDY`
// ---------------------------------------------------------------------------

/// AE `AESTDTC`/`AESTDY` against DM — one wrong declared study day
/// fails with the computed `$val_stdy`, the correct one passes.
#[test]
fn stdy_joined_dy() {
    let inventory = [ae_entry(), dm_entry()];
    let ae_schema = target_schema("AESTDTC", "AESTDY", DataType::Int64);
    let ae = table(
        ae_schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("B")])),
            ("AESTDTC", utf8(&[Some("2020-03-03"), Some("2020-03-05")])),
            ("AESTDY", int64(&[Some(1), Some(5)])),
        ],
    );
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("RFSTDTC", DataType::Utf8, true),
    ]);
    let dm = table(
        dm_schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("B")])),
            ("RFSTDTC", utf8(&[Some("2020-03-01"), Some("2020-03-01")])),
        ],
    );
    let mut tables = HashMap::new();
    tables.insert("ae-id".to_string(), ae);
    tables.insert("dm-id".to_string(), dm);
    let report = eval(STDY_COMPUTATION_CHECK_RULE, ae_entry(), &inventory, &tables);

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    // `dy("2020-03-03", "2020-03-01") = 3` against `AESTDY = 1`.
    assert_eq!(origin_pairs(&report), vec![(0, Some(0))]);
    assert_eq!(
        finding_values(&report.record_findings()[0]),
        vec![
            ("AESTDY", &OutputValue::Int64(1)),
            ("AESTDTC", &OutputValue::Text("2020-03-03".to_string())),
            ("$val_stdy", &OutputValue::Int64(3)),
            ("RFSTDTC", &OutputValue::Text("2020-03-01".to_string())),
        ]
    );
}

/// AE `AEENDTC`/`AEENDY` — the same join under the `--EN*` names.
#[test]
fn endy_joined_dy() {
    let inventory = [ae_entry(), dm_entry()];
    let ae_schema = target_schema("AEENDTC", "AEENDY", DataType::Int64);
    let ae = table(
        ae_schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("B")])),
            ("AEENDTC", utf8(&[Some("2020-03-05"), Some("2020-03-01")])),
            ("AEENDY", int64(&[Some(9), Some(1)])),
        ],
    );
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("RFSTDTC", DataType::Utf8, true),
    ]);
    let dm = table(
        dm_schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("B")])),
            ("RFSTDTC", utf8(&[Some("2020-03-01"), Some("2020-03-01")])),
        ],
    );
    let mut tables = HashMap::new();
    tables.insert("ae-id".to_string(), ae);
    tables.insert("dm-id".to_string(), dm);
    let report = eval(ENDY_COMPUTATION_CHECK_RULE, ae_entry(), &inventory, &tables);

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    // `dy("2020-03-05", "2020-03-01") = 5` against `AEENDY = 9`;
    // `B` computes the matching `dy = 1` and passes.
    assert_eq!(origin_pairs(&report), vec![(0, Some(0))]);
    assert_eq!(
        finding_values(&report.record_findings()[0]),
        vec![
            ("AEENDY", &OutputValue::Int64(9)),
            ("AEENDTC", &OutputValue::Text("2020-03-05".to_string())),
            ("$val_endy", &OutputValue::Int64(5)),
            ("RFSTDTC", &OutputValue::Text("2020-03-01".to_string())),
        ]
    );
}

/// A plain `RFSTDTC` check name still resolves to the matched right
/// table even when the target declares the column too — the `dy`
/// reference likewise reads the right side only.
#[test]
fn right_preference_over_left_collision() {
    let inventory = [ae_entry(), dm_entry()];
    let ae_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("AESTDTC", DataType::Utf8, true),
        ("AESTDY", DataType::Int64, true),
        ("RFSTDTC", DataType::Utf8, true),
    ]);
    // The left `RFSTDTC` is a different, complete date — the leaf
    // and the `dy` reference must read the right side only.
    let ae = table(
        ae_schema,
        vec![
            ("USUBJID", utf8(&[Some("A")])),
            ("AESTDTC", utf8(&[Some("2020-03-03")])),
            ("AESTDY", int64(&[Some(1)])),
            ("RFSTDTC", utf8(&[Some("1999-12-31")])),
        ],
    );
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("RFSTDTC", DataType::Utf8, true),
    ]);
    let dm = table(
        dm_schema,
        vec![
            ("USUBJID", utf8(&[Some("A")])),
            ("RFSTDTC", utf8(&[Some("2020-03-01")])),
        ],
    );
    let mut tables = HashMap::new();
    tables.insert("ae-id".to_string(), ae);
    tables.insert("dm-id".to_string(), dm);
    let report = eval(STDY_COMPUTATION_CHECK_RULE, ae_entry(), &inventory, &tables);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let values = finding_values(&report.record_findings()[0]);
    // The unqualified `RFSTDTC` binds the left column — the right
    // value surfaces only through the qualified `dy` reference, so
    // the output projects the left `"1999-12-31"` while `dy` still
    // computed against the right `"2020-03-01"`.
    assert_eq!(
        values,
        vec![
            ("AESTDY", &OutputValue::Int64(1)),
            ("AESTDTC", &OutputValue::Text("2020-03-03".to_string())),
            ("$val_stdy", &OutputValue::Int64(3)),
            ("RFSTDTC", &OutputValue::Text("1999-12-31".to_string())),
        ]
    );
}

// ---------------------------------------------------------------------------
// Definition and binding edge cases
// ---------------------------------------------------------------------------

/// A `dy` operation without `Match Datasets` has no joined table to
/// read — the definition is `unsupported` before any load.
#[test]
fn dy_requires_a_match() {
    let yaml = DY_COMPUTATION_CHECK_RULE.replacen(
        "Match Datasets:\n  - Keys:\n      - USUBJID\n    Name: DM\n",
        "",
        1,
    );
    assert!(!yaml.contains("Match Datasets"));
    let inventory = [ex_entry(), dm_entry()];
    let tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    let submission =
        evaluate_rule_on_submission(&yaml, &inventory, &Budget::default(), |id: &str| {
            Ok::<_, String>(tables.get(id).cloned())
        })
        .unwrap();
    assert_eq!(
        submission.diagnostic().map(|d| &*d.code),
        Some("unsupported_definition")
    );
}

/// A `dy` operation beside a match has no source-key input fields:
/// the join supplies both operands, so an explicit `domain` is an
/// invalid definition before any table load.
#[test]
fn dy_rejects_source_keys() {
    let yaml = DY_COMPUTATION_CHECK_RULE.replacen(
        "    name: --DTC\n    operator: dy",
        "    name: --DTC\n    operator: dy\n    domain: DM",
        1,
    );
    assert!(yaml.contains("domain: DM"));
    let inventory = [ex_entry(), dm_entry()];
    let tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    let calls = RefCell::new(Vec::new());
    let submission = evaluate_rule_on_submission(
        &yaml,
        &inventory,
        &Budget::default(),
        map_loader(&tables, &calls),
    )
    .unwrap();
    let diagnostic = submission.diagnostic().expect("a definition diagnostic");
    assert_eq!(&*diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0].domain"));
    assert!(calls.borrow().is_empty());
}

/// The code-built `--DY` rule — `Plan::non_empty`/`is_complete_date`
/// leaves, a `$`-operand `not_equal_to`, and `RuleOperation::dy` —
/// reports the same pairs, outputs, and matched dataset as the YAML.
#[test]
fn code_built_dy_matches_yaml() {
    let inventory = [ex_entry(), dm_entry()];
    let ex_schema = target_schema("EXDTC", "EXDY", DataType::Int64);
    let ex = vec![
        batch(
            ex_schema.clone(),
            vec![
                ("USUBJID", utf8(&[Some("A"), Some("B")])),
                ("EXDTC", utf8(&[Some("2020-01-06"), Some("2020-02-04")])),
                ("EXDY", int64(&[Some(6), Some(4)])),
            ],
        ),
        batch(
            ex_schema,
            vec![
                ("USUBJID", utf8(&[Some("B")])),
                ("EXDTC", utf8(&[Some("2020-01-31")])),
                ("EXDY", int64(&[Some(-2)])),
            ],
        ),
    ];
    let mut tables = HashMap::new();
    tables.insert("ex-id".to_string(), ex);
    tables.insert("dm-id".to_string(), dm_table());
    let yaml = eval(DY_COMPUTATION_CHECK_RULE, ex_entry(), &inventory, &tables);
    let built = select(
        Rule::record_data(
            Plan::all([
                Plan::non_empty("EXDY"),
                Plan::is_complete_date("EXDTC"),
                Plan::is_complete_date("RFSTDTC"),
                Plan::not_equal_to(
                    Column::Name("EXDY".to_string()),
                    Operand::Column(Column::Name("$value_dy_algorithm".to_string())),
                ),
            ]),
            "--DY does not match the study day computed from --DTC and RFSTDTC.",
            Sensitivity::Record,
        )
        .with_id("SYNTH-COMP-001")
        .with_operations(vec![RuleOperation::dy("$value_dy_algorithm", "--DTC")])
        .with_basic_match(BasicMatch::new(
            "DM",
            vec![("USUBJID".to_string(), "USUBJID".to_string())],
            JoinType::Inner,
        ))
        .with_output_variables(vec![
            "$value_dy_algorithm".to_string(),
            "--DY".to_string(),
            "--DTC".to_string(),
            "RFSTDTC".to_string(),
        ])
        .with_scope(
            Scope::default()
                .with_classes_include(vec!["ALL".to_string()])
                .with_domains_include(vec!["ALL".to_string()])
                .with_use_cases(vec![
                    "NONCLIN".to_string(),
                    "INDH".to_string(),
                    "PROD".to_string(),
                ]),
        )
        .evaluate_on_submission(
            &inventory,
            &Budget::default(),
            map_loader(&tables, &RefCell::new(Vec::new())),
        )
        .unwrap(),
        "ex-id",
    );
    assert_eq!(built.status(), yaml.status());
    assert_eq!(built.outcome(), yaml.outcome());
    assert_eq!(built.matched_dataset_id(), yaml.matched_dataset_id());
    assert_eq!(origin_pairs(&built), origin_pairs(&yaml));
    let built_findings = built.record_findings();
    let yaml_findings = yaml.record_findings();
    assert_eq!(built_findings.len(), 2);
    for (built_finding, yaml_finding) in built_findings.iter().zip(yaml_findings) {
        assert_eq!(finding_values(built_finding), finding_values(yaml_finding));
    }
}

/// A code-built `dy` without `Match Datasets` rejects at definition
/// like the YAML form.
#[test]
fn code_built_dy_requires_a_match() {
    let inventory = [ex_entry(), dm_entry()];
    let tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    let built = Rule::record_data(
        Plan::all([Plan::not_equal_to(
            Column::Name("EXDY".to_string()),
            Operand::Column(Column::Name("$value_dy_algorithm".to_string())),
        )]),
        "msg",
        Sensitivity::Record,
    )
    .with_operations(vec![RuleOperation::dy("$value_dy_algorithm", "--DTC")])
    .evaluate_on_submission(&inventory, &Budget::default(), |id: &str| {
        Ok::<_, String>(tables.get(id).cloned())
    })
    .unwrap();
    assert!(built.diagnostic().is_some());
}

/// A right table with no `RFSTDTC` reports `missing_attribute` at
/// the operation's path — the qualified reference can never fall
/// back to a left column literally spelled `DM.RFSTDTC`.
#[test]
fn dy_requires_the_right_rfstdtc() {
    let inventory = [ex_entry(), dm_entry()];
    let ex_schema = target_schema("EXDTC", "EXDY", DataType::Int64);
    let ex = vec![batch(
        ex_schema,
        vec![
            ("USUBJID", utf8(&[Some("A")])),
            ("EXDTC", utf8(&[Some("2020-01-06")])),
            ("EXDY", int64(&[Some(6)])),
        ],
    )];
    // The DM table carries a literal `DM.RFSTDTC` left-style trap —
    // wait, the left table: add a literal `DM.RFSTDTC` column to
    // the TARGET to prove the missing right column still fails.
    let ex_trapped = vec![batch(
        schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("DM.RFSTDTC", DataType::Utf8, true),
            ("EXDTC", DataType::Utf8, true),
            ("EXDY", DataType::Int64, true),
        ]),
        vec![
            ("USUBJID", utf8(&[Some("A")])),
            ("DM.RFSTDTC", utf8(&[Some("2020-01-01")])),
            ("EXDTC", utf8(&[Some("2020-01-06")])),
            ("EXDY", int64(&[Some(6)])),
        ],
    )];
    let dm_no_ref = vec![batch(
        schema(&[("USUBJID", DataType::Utf8, true)]),
        vec![("USUBJID", utf8(&[Some("A")]))],
    )];
    for ex in [ex, ex_trapped] {
        let mut tables = HashMap::new();
        tables.insert("ex-id".to_string(), ex);
        tables.insert("dm-id".to_string(), dm_no_ref.clone());
        let report = eval(DY_COMPUTATION_CHECK_RULE, ex_entry(), &inventory, &tables);
        assert_eq!(report.status(), ExecutionStatus::Incomplete);
        assert_eq!(
            report.diagnostic().map(|d| &*d.code),
            Some("missing_attribute")
        );
        assert_eq!(
            report.diagnostic().and_then(|d| d.path.as_deref()),
            Some("Operations[0]")
        );
    }
}

/// The one adopted conversion: a `dy` `$id` on the comparison's
/// `name` side takes `type_insensitive: numeric`, so the projected
/// `Int64` day difference compares a `Float64` `--STDY` column —
/// the operand-side `$id` form above still rejects.
#[test]
fn type_insensitive_numeric_compares_dy_float64() {
    let yaml = STDY_COMPUTATION_CHECK_RULE.replacen(
        "    - name: --STDY\n      operator: not_equal_to\n      value: $val_stdy",
        "    - name: $val_stdy\n      operator: not_equal_to\n      value: --STDY\n      type_insensitive: numeric",
        1,
    );
    assert!(yaml.contains("type_insensitive: numeric"));
    let inventory = [ae_entry(), dm_entry()];
    let ae_schema = target_schema("AESTDTC", "AESTDY", DataType::Float64);
    let ae = table(
        ae_schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("B"), Some("C")])),
            (
                "AESTDTC",
                utf8(&[Some("2020-03-03"), Some("2020-03-05"), Some("2020-03-04")]),
            ),
            ("AESTDY", float64(&[Some(1.5), Some(5.0), Some(4.0)])),
        ],
    );
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("RFSTDTC", DataType::Utf8, true),
    ]);
    let dm = table(
        dm_schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("B"), Some("C")])),
            (
                "RFSTDTC",
                utf8(&[Some("2020-03-01"), Some("2020-03-01"), Some("2020-03-01")]),
            ),
        ],
    );
    let mut tables = HashMap::new();
    tables.insert("ae-id".to_string(), ae);
    tables.insert("dm-id".to_string(), dm);

    let report = eval(&yaml, ae_entry(), &inventory, &tables);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    // dy(A)=3 vs 1.5 fails; dy(B)=5 vs 5.0 and dy(C)=4 vs 4.0 pass —
    // integral Float64 cells compare equal to the Int64 projection.
    assert_eq!(origin_pairs(&report), vec![(0, Some(0))]);
    assert_eq!(
        finding_values(&report.record_findings()[0]),
        vec![
            ("AESTDY", &OutputValue::Float64(1.5)),
            ("AESTDTC", &OutputValue::Text("2020-03-03".to_string())),
            ("$val_stdy", &OutputValue::Int64(3)),
            ("RFSTDTC", &OutputValue::Text("2020-03-01".to_string())),
        ]
    );

    // The code-built twin: the `$id` on the left operand with a
    // numeric conversion adopts the same shape.
    let built = Rule::record_data(
        Plan::all([
            Plan::is_complete_date("AESTDTC"),
            Plan::is_complete_date("RFSTDTC"),
            Plan::not_equal_to_with_conversion(
                Column::Name("$val_stdy".to_string()),
                Operand::Column(Column::Name("AESTDY".to_string())),
                EqualityConversion::Numeric,
            ),
        ]),
        "msg",
        Sensitivity::Record,
    )
    .with_operations(vec![RuleOperation::dy("$val_stdy", "--STDTC")])
    .with_basic_match(BasicMatch::new(
        "DM",
        vec![("USUBJID".to_string(), "USUBJID".to_string())],
        JoinType::Inner,
    ))
    .evaluate_on_submission(&inventory, &Budget::default(), |id: &str| {
        Ok::<_, String>(tables.get(id).cloned())
    })
    .unwrap();
    let built = select(built, "ae-id");
    assert_eq!(built.status(), ExecutionStatus::Succeeded);
    assert_eq!(origin_pairs(&built), origin_pairs(&report));
}

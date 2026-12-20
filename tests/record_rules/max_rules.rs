//! Public acceptance tests for the `max` operation inside
//! `Record Data` rules — the CORE-900001/002079/002089 shape of a
//! grouped raw-text `max` (kept verbatim, never date-truncated) and
//! the CORE-900002 shape of a `max` over an earlier grouped
//! `record_count`, each projected per row through the aggregate
//! view and bound by ordinary comparison leaves.

use crate::common::*;
use arrow_array::{RecordBatch, UInt64Array};
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, ExecutionStatus, OutputValue, Plan, Rule,
    RuleOperation, Scope, Sensitivity, evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// The minimal adopted-rule envelope shared by the YAML cases.
fn rule(check: &str, scope: &str, operations: &str, outputs: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE15\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         {scope}\
         {operations}\
         Outcome:\n  Message: the value is not the expected maximum\n  Output Variables: {outputs}\n\
         Check:\n{check}"
    )
}

fn scope_ae() -> &'static str {
    "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [AE]\n"
}

fn ae_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ae-id")
        .with_domain("AE")
        .with_class("EVENTS")
}

fn ds_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ds-id")
        .with_domain("DS")
        .with_class("EVENTS")
}

fn ti_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ti-id")
        .with_domain("TI")
        .with_class("TRIAL DESIGN")
}

/// AE: three rows — `A` whose stored text falls inside its DS
/// group's span, `A` past it, and `B` which no DS group covers.
fn ae_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("AESTDTC", DataType::Utf8, true),
        ("AETERM", DataType::Utf8, true),
    ]);
    table(
        schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("A"), Some("B")])),
            (
                "AESTDTC",
                utf8(&[
                    Some("2020-01-01T12:00"),
                    Some("2020-01-02"),
                    Some("2020-02-01"),
                ]),
            ),
            (
                "AETERM",
                utf8(&[Some("HEADACHE"), Some("FEVER"), Some("NAUSEA")]),
            ),
        ],
    )
}

/// DS: the grouped source — subject `A` has two raw datetime texts
/// whose byte-wise maximum is the unmodified `T23:00` string; the
/// second batch carries an `X` subject no AE row shares.
fn ds_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DSSTDTC", DataType::Utf8, true),
        ("DSCAT", DataType::Utf8, true),
    ]);
    let batch1 = table(
        schema.clone(),
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("A")])),
            (
                "DSSTDTC",
                utf8(&[Some("2020-01-01T05:00"), Some("2020-01-01T23:00")]),
            ),
            ("DSCAT", utf8(&[Some("DOSING"), Some("DOSING")])),
        ],
    );
    let batch2 = table(
        schema,
        vec![
            ("USUBJID", utf8(&[Some("X")])),
            ("DSSTDTC", utf8(&[Some("2019-01-01")])),
            ("DSCAT", utf8(&[Some("DOSING")])),
        ],
    );
    [batch1, batch2].concat()
}

/// TI: the grouped-count source — two `A` rows match the filter,
/// one `B` row does, and `C` forms a group that counts `0`.
fn ti_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("IETESTCD", DataType::Utf8, true),
    ]);
    table(
        schema,
        vec![
            (
                "USUBJID",
                utf8(&[Some("A"), Some("A"), Some("B"), Some("C")]),
            ),
            (
                "IETESTCD",
                utf8(&[
                    Some("INCL01"),
                    Some("INCL01"),
                    Some("INCL01"),
                    Some("EXCL01"),
                ]),
            ),
        ],
    )
}

fn uint64_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("VAL", DataType::UInt64, true),
        ("TERM", DataType::Utf8, true),
    ]);
    table(
        schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("A"), Some("B")])),
            (
                "VAL",
                Arc::new(UInt64Array::from(vec![
                    Some((1 << 63) + 1),
                    Some((1 << 63) + 3),
                    Some(7u64),
                ])) as arrow_array::ArrayRef,
            ),
            ("TERM", utf8(&[Some("L"), Some("M"), Some("N")])),
        ],
    )
}

fn int64_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("N", DataType::Int64, true),
        ("TERM", DataType::Utf8, true),
    ]);
    table(
        schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("A"), Some("B")])),
            ("N", int64(&[Some(4), Some(9), Some(7)])),
            ("TERM", utf8(&[Some("L"), Some("M"), Some("N")])),
        ],
    )
}

fn float32_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("VAL", DataType::Float32, true),
        ("TERM", DataType::Utf8, true),
    ]);
    table(
        schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("A"), Some("B")])),
            ("VAL", float32(&[Some(0.05), Some(0.1), Some(0.1)])),
            ("TERM", utf8(&[Some("L"), Some("M"), Some("N")])),
        ],
    )
}

fn map_loader<'a>(
    tables: &'a HashMap<String, Vec<RecordBatch>>,
    calls: &'a RefCell<Vec<String>>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + 'a {
    move |id| {
        calls.borrow_mut().push(id.to_string());
        Ok(tables.get(id).cloned())
    }
}

/// A loader that must never run — resolution rejects before any
/// table access.
fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("the loader must not run on this path")
}

fn origins(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row)
        .collect()
}

/// A grouped raw-text `max` keeps the stored text — group `A`'s
/// maximum is the verbatim `2020-01-01T23:00` (a datetime, never
/// truncated to a date). AE row 0 compares before it, row 1 after
/// it, and row 2's `B` key has no DS group — its cell is null, so
/// `date_greater_than` sees no finding.
#[test]
fn yaml_grouped_text_max_keeps_raw_text() {
    let yaml = rule(
        "  all:\n    - name: USUBJID\n      operator: non_empty\n    - name: AESTDTC\n      operator: date_greater_than\n      value: $max\n",
        scope_ae(),
        "Operations:\n  - id: $max\n    operator: max\n    name: DSSTDTC\n    domain: DS\n    group: [USUBJID]\n",
        "[AESTDTC, $max]",
    );
    let inventory = [ae_entry(), ds_entry()];
    let tables = HashMap::from([
        ("ae-id".to_string(), ae_table()),
        ("ds-id".to_string(), ds_table()),
    ]);
    // An explicit `use_rule_type_table: false` on an ordinary
    // raw-table `max` is the same as omitting it.
    let explicit_false = yaml.replacen(
        "    operator: max\n",
        "    operator: max\n    use_rule_type_table: false\n",
        1,
    );
    assert!(explicit_false.contains("use_rule_type_table: false"));
    for yaml in [yaml.as_str(), explicit_false.as_str()] {
        let calls = RefCell::new(Vec::new());
        let reports = evaluate_rule_on_submission(
            yaml,
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap();
        assert_eq!(
            reports.status(),
            ExecutionStatus::Succeeded,
            "{:?}",
            reports.diagnostic()
        );
        assert_eq!(
            reports.reports()[1].outcome(),
            Some(CheckOutcome::Skip),
            "DS is out of scope yet still serves as the grouped source"
        );
        let report = select(reports, "ae-id");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{:?}",
            report.diagnostic()
        );
        assert_eq!(origins(&report), [1]);
        let values = report.record_findings()[0].values();
        assert_eq!(
            values[1].value(),
            &OutputValue::Text("2020-01-01T23:00".to_string()),
            "the stored datetime text survives untruncated"
        );
    }
}

/// The code-built form evaluates the same shape through
/// `RuleOperation::max` with a grouping key.
#[test]
fn code_built_grouped_text_max() {
    let rule = Rule::record_data(
        Plan::all([
            Plan::non_empty("USUBJID"),
            Plan::date_greater_than(
                "AESTDTC",
                core_rs::DateOperand::Column("$max".to_string()),
                core_rs::DateComponent::Auto,
            )
            .expect("a column operand is always valid"),
        ]),
        "the value is not the expected maximum",
        Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::max("$max", "DSSTDTC", Some(vec!["USUBJID".to_string()])).with_domain("DS"),
    ])
    .with_output_variables(vec!["AESTDTC".to_string(), "$max".to_string()])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["ALL".to_string()])
            .with_domains_include(vec!["AE".to_string()]),
    );
    let inventory = [ae_entry(), ds_entry()];
    let tables = HashMap::from([
        ("ae-id".to_string(), ae_table()),
        ("ds-id".to_string(), ds_table()),
    ]);
    let reports = rule
        .evaluate_on_submission(
            &inventory,
            &Budget::default(),
            map_loader(&tables, &RefCell::new(Vec::new())),
        )
        .unwrap();
    let report = select(reports, "ae-id");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(origins(&report), [1]);
    assert_eq!(
        report.record_findings()[0].values()[1].value(),
        &OutputValue::Text("2020-01-01T23:00".to_string())
    );
}

/// `empty($max)` flags the row whose key has no source group — the
/// projected cell is null — while the covered rows pass.
#[test]
fn yaml_grouped_max_empty_presence() {
    let yaml = rule(
        "  all:\n    - name: AETERM\n      operator: non_empty\n    - name: $max\n      operator: empty\n",
        scope_ae(),
        "Operations:\n  - id: $max\n    operator: max\n    name: DSSTDTC\n    domain: DS\n    group: [USUBJID]\n",
        "[USUBJID, $max]",
    );
    let inventory = [ae_entry(), ds_entry()];
    let tables = HashMap::from([
        ("ae-id".to_string(), ae_table()),
        ("ds-id".to_string(), ds_table()),
    ]);
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &inventory,
            &Budget::default(),
            map_loader(&tables, &RefCell::new(Vec::new())),
        )
        .unwrap(),
        "ae-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(
        origins(&report),
        [2],
        "only the uncovered `B` row reports an empty group max"
    );
    assert_eq!(
        report.record_findings()[0].values()[1].value(),
        &OutputValue::Null
    );
}

/// CORE-900002's reduced Record Data shape: a `max` over the earlier
/// grouped `record_count` reads the count's group values — `A`=2,
/// `B`=1, `C`=0 — so `2` projects on every row, even `B`/`C` rows
/// whose own key never saw group `A`, and `C` whose group counts
/// `0` but keeps `2` from `A`.
#[test]
fn yaml_max_over_earlier_grouped_count() {
    let yaml = rule(
        "  all:\n    - name: AETERM\n      operator: non_empty\n    - name: $max_count\n      operator: greater_than\n      value: 1\n",
        scope_ae(),
        "Operations:\n  - id: $count\n    operator: record_count\n    name: IETESTCD\n    domain: TI\n    filter:\n      IETESTCD: INCL01\n    group: [USUBJID]\n  - id: $max_count\n    operator: max\n    name: $count\n",
        "[USUBJID, $max_count]",
    );
    let inventory = [ae_entry(), ti_entry()];
    let tables = HashMap::from([
        ("ae-id".to_string(), ae_table()),
        ("ti-id".to_string(), ti_table()),
    ]);
    let reports = evaluate_rule_on_submission(
        &yaml,
        &inventory,
        &Budget::default(),
        map_loader(&tables, &RefCell::new(Vec::new())),
    )
    .unwrap();
    let report = select(reports, "ae-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1, 2]);
    for finding in report.record_findings() {
        assert_eq!(
            finding.values()[1].value(),
            &OutputValue::Int64(2),
            "the scalar maximum over group counts, not a per-row join"
        );
    }
}

/// The same shape built in code — `RuleOperation::max` with a `$id`
/// `name` binds the earlier grouped count.
#[test]
fn code_built_max_over_earlier_grouped_count() {
    let rule = Rule::record_data(
        Plan::all([
            Plan::non_empty("AETERM"),
            Plan::greater_than(
                Column::Name("$max_count".to_string()),
                scalar_int64(Some(1)),
            ),
        ]),
        "the value is not the expected maximum",
        Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::record_count(
            "$count",
            Some("IETESTCD".to_string()),
            Some(vec!["USUBJID".to_string()]),
        )
        .with_domain("TI")
        .with_filter(vec![("IETESTCD".to_string(), "INCL01".to_string())]),
        RuleOperation::max("$max_count", "$count", None),
    ])
    .with_output_variables(vec!["USUBJID".to_string(), "$max_count".to_string()])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["ALL".to_string()])
            .with_domains_include(vec!["AE".to_string()]),
    );
    let inventory = [ae_entry(), ti_entry()];
    let tables = HashMap::from([
        ("ae-id".to_string(), ae_table()),
        ("ti-id".to_string(), ti_table()),
    ]);
    let reports = rule
        .evaluate_on_submission(
            &inventory,
            &Budget::default(),
            map_loader(&tables, &RefCell::new(Vec::new())),
        )
        .unwrap();
    let report = select(reports, "ae-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1, 2]);
    for finding in report.record_findings() {
        assert_eq!(finding.values()[1].value(), &OutputValue::Int64(2));
    }
}

/// A `max` over a grouped `record_count` follows the dependency in
/// either declaration order. A wrong-kind or undefined id still
/// rejects the definition before any table loads.
#[test]
fn count_reference_resolves_by_dependency() {
    let check = "  all:\n    - name: $m\n      operator: greater_than\n      value: 1\n";
    let max = "  - id: $m\n    operator: max\n    name: $count\n";
    let count = "  - id: $count\n    operator: record_count\n    name: IETESTCD\n    domain: TI\n    filter:\n      IETESTCD: INCL01\n    group: [USUBJID]\n";
    let inventory = [ae_entry(), ti_entry()];
    let tables = HashMap::from([
        ("ae-id".to_string(), ae_table()),
        ("ti-id".to_string(), ti_table()),
    ]);
    for (first, second) in [(max, count), (count, max)] {
        let yaml = rule(
            check,
            scope_ae(),
            &format!("Operations:\n{first}{second}"),
            "[AETERM, $m]",
        );
        let report = select(
            evaluate_rule_on_submission(
                &yaml,
                &inventory,
                &Budget::default(),
                map_loader(&tables, &RefCell::new(Vec::new())),
            )
            .unwrap(),
            "ae-id",
        );
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        assert_eq!(origins(&report), [0, 1, 2]);
        for finding in report.record_findings() {
            let output = &finding.values()[1];
            assert_eq!(output.name(), "$m");
            assert_eq!(output.value(), &OutputValue::Int64(2));
        }
    }

    // A `distinct` result is not a grouped `record_count`.
    let distinct = "  - id: $set\n    operator: distinct\n    name: AETERM\n";
    for (operations, path, message) in [
        (
            format!("Operations:\n{distinct}{}", max.replace("$count", "$set")),
            "Operations[1].name",
            "operation id \"$set\" is not a grouped record_count",
        ),
        (
            format!("Operations:\n{max}"),
            "Operations[0].name",
            "undefined operation id \"$count\"",
        ),
    ] {
        let yaml = rule(check, scope_ae(), &operations, "[AETERM, $m]");
        let submission =
            evaluate_rule_on_submission(&yaml, &inventory, &Budget::default(), never).unwrap();
        assert_eq!(submission.status(), ExecutionStatus::Error);
        assert!(submission.reports().is_empty());
        let diagnostic = submission.diagnostic().unwrap();
        assert_eq!(diagnostic.code, "invalid_definition");
        assert_eq!(diagnostic.path.as_deref(), Some(path));
        assert!(diagnostic.message.contains(message), "{diagnostic:?}");
    }
}

/// A grouped `max` over an unsigned column keeps exact `UInt64`
/// values — past `i64::MAX` — through the projected output. The
/// comparison domains stop at `Int64`/`Float64`, so the leaf fails
/// the `L` row by equality and the exactness assertion reads `$max`.
#[test]
fn yaml_grouped_max_uint64_exact() {
    let yaml = rule(
        "  all:\n    - name: USUBJID\n      operator: non_empty\n    - name: TERM\n      operator: equal_to\n      value: L\n      value_is_literal: true\n",
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [AE]\n",
        "Operations:\n  - id: $max\n    operator: max\n    name: VAL\n    group: [USUBJID]\n",
        "[VAL, $max]",
    );
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &[ae_entry()],
            &Budget::default(),
            map_loader(
                &HashMap::from([("ae-id".to_string(), uint64_table())]),
                &RefCell::new(Vec::new()),
            ),
        )
        .unwrap(),
        "ae-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    // Group A's max is 2^63+3; only the `L` row trips the leaf.
    assert_eq!(origins(&report), [0]);
    assert_eq!(
        report.record_findings()[0].values()[1].value(),
        &OutputValue::UInt64((1 << 63) + 3)
    );
}

/// A grouped `max` over `Int64` projects into an ordinary ordering
/// leaf — `less_than(N, $max)` fails the smaller `A` row only; the
/// group's maximum row and the single-member `B` group pass.
#[test]
fn yaml_grouped_max_int64_comparison() {
    let yaml = rule(
        "  all:\n    - name: TERM\n      operator: non_empty\n    - name: N\n      operator: less_than\n      value: $max\n",
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [AE]\n",
        "Operations:\n  - id: $max\n    operator: max\n    name: N\n    group: [USUBJID]\n",
        "[N, $max]",
    );
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &[ae_entry()],
            &Budget::default(),
            map_loader(
                &HashMap::from([("ae-id".to_string(), int64_table())]),
                &RefCell::new(Vec::new()),
            ),
        )
        .unwrap(),
        "ae-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(origins(&report), [0]);
    assert_eq!(
        report.record_findings()[0].values()[1].value(),
        &OutputValue::Int64(9)
    );
}

/// A grouped `max` over Float32 projects Float32, not a widened
/// Float64: the group maximum binary32 `0.1` does not equal the YAML
/// Float64 literal `0.1`, while the exact widened binary32 spelling
/// does compare equal.
#[test]
fn yaml_grouped_max_float32_preserves_binary_width() {
    for (literal, expected) in [
        ("0.1", Vec::<usize>::new()),
        ("0.10000000149011612", vec![0, 1, 2]),
    ] {
        let yaml = rule(
            &format!(
                "  all:\n    - name: TERM\n      operator: non_empty\n    - name: $max\n      operator: equal_to\n      value: {literal}\n"
            ),
            "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [AE]\n",
            "Operations:\n  - id: $max\n    operator: max\n    name: VAL\n    group: [USUBJID]\n",
            "[VAL, $max]",
        );
        let report = select(
            evaluate_rule_on_submission(
                &yaml,
                &[ae_entry()],
                &Budget::default(),
                map_loader(
                    &HashMap::from([("ae-id".to_string(), float32_table())]),
                    &RefCell::new(Vec::new()),
                ),
            )
            .unwrap(),
            "ae-id",
        );
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{literal}: {:?}",
            report.diagnostic()
        );
        assert_eq!(origins(&report), expected, "{literal}");
    }
}

/// The published CORE-900002 rule, verbatim — `Sensitivity: Group`
/// with `Grouping_Variables: [IETESTCD]`, a `record_count` on the
/// explicit same-target `domain: TI` grouped by `IETESTCD`, and the
/// scalar `max(name: $count_ietestcd)` reducing it.
const TI_IETESTCD_UNIQUENESS_RULE: &str =
    include_str!("../fixtures/composed/ti_ietestcd_uniqueness.yaml");

/// TI rows as `(IETESTCD, TIVERS)` pairs — two batches so group `A`'s
/// count of 2 spans the split.
fn ti_study_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("IETESTCD", DataType::Utf8, true),
        ("TIVERS", DataType::Utf8, true),
    ]);
    vec![
        batch(
            schema.clone(),
            vec![
                ("IETESTCD", utf8(&[Some("A"), Some("B")])),
                ("TIVERS", utf8(&[None, Some("")])),
            ],
        ),
        batch(
            schema,
            vec![
                ("IETESTCD", utf8(&[Some("A"), Some("C")])),
                ("TIVERS", utf8(&[Some("v1"), Some("v3")])),
            ],
        ),
    ]
}

/// TI rows with no duplicated `IETESTCD` — every group counts `1`,
/// including the missing key, so the scalar `max` is `1` and no row
/// fails even with empty `TIVERS` cells.
fn ti_unique_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("IETESTCD", DataType::Utf8, true),
        ("TIVERS", DataType::Utf8, true),
    ]);
    table(
        schema,
        vec![
            ("IETESTCD", utf8(&[Some("A"), Some("B"), None])),
            ("TIVERS", utf8(&[None, Some(""), Some("v")])),
        ],
    )
}

/// `(grouping key text, contributor global rows)` of a Group report.
fn group_shape(report: &core_rs::RuleReport) -> Vec<(String, Vec<usize>)> {
    report
        .group_findings()
        .iter()
        .map(|finding| {
            let key = match finding.key()[0].value() {
                OutputValue::Text(text) => text.clone(),
                OutputValue::Null => "null".to_string(),
                other => panic!("expected a text or null key, got {other:?}"),
            };
            (
                key,
                finding
                    .contributors()
                    .iter()
                    .map(|contributor| contributor.origin().global_row)
                    .collect(),
            )
        })
        .collect()
}

/// The verbatim CORE-900002 rule at `Sensitivity: Group`: the scalar
/// `max` over the `IETESTCD`-grouped `record_count` is tab-wide —
/// `A` counts `2` across the batch split, so `B`'s single empty
/// `TIVERS` row fails beside `A`'s missing one, while `C` and `A`'s
/// populated row pass. Two `GroupFinding`s keep the failing rows'
/// original origins.
#[test]
fn group_aggregate_chain() {
    let inventory = [ti_entry()];
    let tables = HashMap::from([("ti-id".to_string(), ti_study_table())]);
    let calls = RefCell::new(Vec::new());
    let reports = evaluate_rule_on_submission(
        TI_IETESTCD_UNIQUENESS_RULE,
        &inventory,
        &Budget::default(),
        map_loader(&tables, &calls),
    )
    .unwrap();
    let report = select(reports, "ti-id");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(report.record_findings().is_empty());
    assert_eq!(
        group_shape(&report),
        vec![("A".to_string(), vec![0]), ("B".to_string(), vec![1])]
    );
    // Contributors keep their batch coordinates across the split.
    let contributor = &report.group_findings()[0].contributors()[0];
    assert_eq!(
        (
            contributor.origin().batch_ordinal,
            contributor.origin().row_in_batch
        ),
        (0, 0)
    );

    // No duplicated group — the scalar `max` is `1`, so the missing
    // key and every empty `TIVERS` pass.
    let tables = HashMap::from([("ti-id".to_string(), ti_unique_table())]);
    let reports = evaluate_rule_on_submission(
        TI_IETESTCD_UNIQUENESS_RULE,
        &inventory,
        &Budget::default(),
        map_loader(&tables, &calls),
    )
    .unwrap();
    let report = select(reports, "ti-id");
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.group_findings().is_empty());
}

/// The code-built counterpart: the same grouped-count → `max` chain
/// and `Grouping_Variables` declaration produce the same group
/// findings on both table shapes.
#[test]
fn code_built_group_chain() {
    let built = Rule::record_data(
        Plan::all([
            Plan::exists("TIVERS"),
            Plan::empty("TIVERS"),
            Plan::greater_than(
                Column::Name("$max_count_ietestcd".to_string()),
                scalar_int64(Some(1)),
            ),
        ]),
        "At least one inclusion/exclusion criterion (IETESTCD) occurs more than once in \
         the TI dataset but TIVERS is not populated on every TI record.",
        Sensitivity::Group,
    )
    .with_id("CORE-900002")
    .with_operations(vec![
        RuleOperation::record_count("$count_ietestcd", None, Some(vec!["IETESTCD".to_string()]))
            .with_domain("TI"),
        RuleOperation::max("$max_count_ietestcd", "$count_ietestcd", None),
    ])
    .with_output_variables(vec!["IETESTCD".to_string(), "TIVERS".to_string()])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["TRIAL DESIGN".to_string()])
            .with_domains_include(vec!["TI".to_string()]),
    )
    .with_grouping_variables(vec!["IETESTCD".to_string()]);

    let inventory = [ti_entry()];
    for rows in [ti_study_table(), ti_unique_table()] {
        let tables = HashMap::from([("ti-id".to_string(), rows)]);
        let calls = RefCell::new(Vec::new());
        let yaml_report = select(
            evaluate_rule_on_submission(
                TI_IETESTCD_UNIQUENESS_RULE,
                &inventory,
                &Budget::default(),
                map_loader(&tables, &calls),
            )
            .unwrap(),
            "ti-id",
        );
        let built_report = select(
            built
                .evaluate_on_submission(&inventory, &Budget::default(), map_loader(&tables, &calls))
                .unwrap(),
            "ti-id",
        );
        assert_eq!(yaml_report.outcome(), built_report.outcome());
        assert_eq!(group_shape(&yaml_report), group_shape(&built_report));
    }
}

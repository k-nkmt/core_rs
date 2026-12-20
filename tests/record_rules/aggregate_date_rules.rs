//! Public acceptance tests for ungrouped `min_date`/`max_date`
//! operations feeding date-comparison leaves through a `value: $id`
//! operand — the CORE-900002 shape: the aggregate reads a
//! `domain`-selected source dataset (outside the rule's own scope),
//! and its scalar result binds each row's comparison. `""` results
//! bind a missing operand instead of leaving the reference unbound.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, DateComponent, DateOperand, ExecutionStatus, Plan,
    Rule, RuleOperation, Scope, Sensitivity, evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// The minimal adopted-rule envelope shared by the YAML cases.
fn rule(check: &str, scope: &str, operations: &str, outputs: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE11\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         {scope}\
         {operations}\
         Outcome:\n  Message: TSVAL is not the expected date\n  Output Variables: {outputs}\n\
         Check:\n{check}"
    )
}

fn scope_ts() -> &'static str {
    "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [TS]\n"
}

fn ts_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ts-id")
        .with_domain("TS")
        .with_class("TRIAL DESIGN")
}

fn dm_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("dm-id")
        .with_domain("DM")
        .with_class("SPECIAL PURPOSE")
}

/// TS: four trial-summary rows — two `SSTDTC` params with complete
/// dates, an unrelated param, and an empty value.
fn ts_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("TSPARMCD", DataType::Utf8, true),
        ("TSVAL", DataType::Utf8, true),
    ]);
    table(
        schema,
        vec![
            (
                "TSPARMCD",
                utf8(&[
                    Some("SSTDTC"),
                    Some("SSTDTC"),
                    Some("OTHER"),
                    Some("SSTDTC"),
                ]),
            ),
            (
                "TSVAL",
                utf8(&[
                    Some("2021-01-04"),
                    Some("2021-01-02"),
                    Some("2021-01-04"),
                    Some(""),
                ]),
            ),
        ],
    )
}

/// DM: the aggregate source — a partial month, a datetime whose
/// local date prefix wins, one more complete date, and an
/// impossible calendar date.
fn dm_table(rficdtc: &[Option<&str>]) -> Vec<RecordBatch> {
    let schema = schema(&[("RFICDTC", DataType::Utf8, true)]);
    table(schema, vec![("RFICDTC", utf8(rficdtc))])
}

fn dm_dates() -> Vec<Option<&'static str>> {
    vec![
        Some("2021-01"),
        Some("2021-01-02T00:01"),
        Some("2021-02-03"),
        Some("2021-02-30"),
    ]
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

/// `$min` is `min_date` over `DM.RFICDTC` — `2021-01` is partial and
/// `2021-02-30` impossible, so the earliest complete local date is
/// `2021-01-02` (from the `T00:01` timestamp). Rows 0 and 1 qualify
/// on both `TSPARMCD` and `non_empty`; only row 0's `2021-01-04`
/// differs from the bound scalar. DM is out of the rule's scope —
/// reported `Skip` — but still serves as the operation source.
#[test]
fn yaml_min_date_binds_operand() {
    let yaml = rule(
        "  all:\n    - name: TSPARMCD\n      operator: equal_to\n      value: SSTDTC\n      value_is_literal: true\n    - name: TSVAL\n      operator: non_empty\n    - name: TSVAL\n      operator: date_not_equal_to\n      value: $min\n",
        scope_ts(),
        "Operations:\n  - id: $min\n    operator: min_date\n    name: RFICDTC\n    domain: DM\n",
        "[TSVAL, $min]",
    );
    let inventory = [ts_entry(), dm_entry()];
    let tables = HashMap::from([
        ("ts-id".to_string(), ts_table()),
        ("dm-id".to_string(), dm_table(&dm_dates())),
    ]);
    let calls = RefCell::new(Vec::new());
    let reports = evaluate_rule_on_submission(
        &yaml,
        &inventory,
        &Budget::default(),
        map_loader(&tables, &calls),
    )
    .unwrap();
    assert_eq!(
        reports.reports()[1].outcome(),
        Some(CheckOutcome::Skip),
        "DM is out of scope yet still serves as the aggregate source"
    );
    let report = select(reports, "ts-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0]);
    let values = report.record_findings()[0].values();
    assert_eq!(
        values[0].value(),
        &core_rs::OutputValue::Text("2021-01-04".to_string())
    );
    assert_eq!(
        values[1].value(),
        &core_rs::OutputValue::Text("2021-01-02".to_string())
    );
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "dm-id")
            .count(),
        1,
        "the aggregate source loads once"
    );
}

/// The code-built rule evaluates the same shape — same failing row
/// and the same bound `$min` output.
#[test]
fn code_built_min_date_binds_operand() {
    let rule = Rule::record_data(
        Plan::all([
            Plan::equal_to(
                Column::Name("TSPARMCD".to_string()),
                scalar_utf8(Some("SSTDTC")),
            ),
            Plan::non_empty("TSVAL"),
            Plan::date_not_equal_to(
                "TSVAL",
                DateOperand::Column("$min".to_string()),
                DateComponent::Auto,
            )
            .expect("a column operand is always valid"),
        ]),
        "TSVAL is not the expected date",
        Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::min_date("$min", "RFICDTC", None).with_domain("DM"),
    ])
    .with_output_variables(vec!["TSVAL".to_string(), "$min".to_string()])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["ALL".to_string()])
            .with_domains_include(vec!["TS".to_string()]),
    );
    let inventory = [ts_entry(), dm_entry()];
    let tables = HashMap::from([
        ("ts-id".to_string(), ts_table()),
        ("dm-id".to_string(), dm_table(&dm_dates())),
    ]);
    let calls = RefCell::new(Vec::new());
    let reports = rule
        .evaluate_on_submission(&inventory, &Budget::default(), map_loader(&tables, &calls))
        .unwrap();
    assert_eq!(reports.reports()[1].outcome(), Some(CheckOutcome::Skip));
    let report = select(reports, "ts-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
    let values = report.record_findings()[0].values();
    assert_eq!(
        values[0].value(),
        &core_rs::OutputValue::Text("2021-01-04".to_string())
    );
    assert_eq!(
        values[1].value(),
        &core_rs::OutputValue::Text("2021-01-02".to_string())
    );
}

/// A source with no complete date yields the `""` aggregate — the
/// operand binds `Missing`, so every qualifying non-empty `TSVAL`
/// fails `date_not_equal_to` instead of reporting an unbound
/// reference.
#[test]
fn yaml_min_date_empty_result_flags_rows() {
    let yaml = rule(
        "  all:\n    - name: TSPARMCD\n      operator: equal_to\n      value: SSTDTC\n      value_is_literal: true\n    - name: TSVAL\n      operator: non_empty\n    - name: TSVAL\n      operator: date_not_equal_to\n      value: $min\n",
        scope_ts(),
        "Operations:\n  - id: $min\n    operator: min_date\n    name: RFICDTC\n    domain: DM\n",
        "[TSVAL, $min]",
    );
    let inventory = [ts_entry(), dm_entry()];
    let tables = HashMap::from([
        ("ts-id".to_string(), ts_table()),
        (
            "dm-id".to_string(),
            dm_table(&[Some("2021-01"), Some("2021-02-30")]),
        ),
    ]);
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &inventory,
            &Budget::default(),
            map_loader(&tables, &RefCell::new(Vec::new())),
        )
        .unwrap(),
        "ts-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1]);
    for finding in report.record_findings() {
        assert_eq!(
            finding.values()[1].value(),
            &core_rs::OutputValue::Text(String::new())
        );
    }
}

/// `max_date` binds the same operand shape: `2021-02-03` is the
/// latest complete date, and `date_less_than` fails both qualifying
/// rows — each earlier than the bound scalar.
#[test]
fn yaml_max_date_binds_operand() {
    let yaml = rule(
        "  all:\n    - name: TSPARMCD\n      operator: equal_to\n      value: SSTDTC\n      value_is_literal: true\n    - name: TSVAL\n      operator: non_empty\n    - name: TSVAL\n      operator: date_less_than\n      value: $max\n",
        scope_ts(),
        "Operations:\n  - id: $max\n    operator: max_date\n    name: RFICDTC\n    domain: DM\n",
        "[TSVAL, $max]",
    );
    let inventory = [ts_entry(), dm_entry()];
    let tables = HashMap::from([
        ("ts-id".to_string(), ts_table()),
        ("dm-id".to_string(), dm_table(&dm_dates())),
    ]);
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &inventory,
            &Budget::default(),
            map_loader(&tables, &RefCell::new(Vec::new())),
        )
        .unwrap(),
        "ts-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1]);
    for finding in report.record_findings() {
        assert_eq!(
            finding.values()[1].value(),
            &core_rs::OutputValue::Text("2021-02-03".to_string())
        );
    }
}

/// An inventory domain with no entries is a truthful empty operation
/// input: the aggregate is indeterminate, so applicable target rows
/// skip. The target table still loads; only the absent source does not.
#[test]
fn yaml_min_date_missing_source_is_indeterminate() {
    let yaml = rule(
        "  all:\n    - name: TSVAL\n      operator: non_empty\n    - name: TSVAL\n      operator: date_not_equal_to\n      value: $min\n",
        scope_ts(),
        "Operations:\n  - id: $min\n    operator: min_date\n    name: RFICDTC\n    domain: DM\n",
        "[TSVAL]",
    );
    let tables = HashMap::from([("ts-id".to_string(), ts_table())]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &[ts_entry()],
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ts-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(*calls.borrow(), vec!["ts-id".to_string()]);
}

/// The aggregate text is internal working state, not a returned
/// result — a zero result-set cap must not reject it. With
/// `date_less_than` against the bound `$min` no row violates, so
/// the run succeeds with no findings under `Budget::new(None, Some(0))`.
#[test]
fn yaml_min_date_runs_under_zero_result_cap() {
    let yaml = rule(
        "  all:\n    - name: TSPARMCD\n      operator: equal_to\n      value: SSTDTC\n      value_is_literal: true\n    - name: TSVAL\n      operator: non_empty\n    - name: TSVAL\n      operator: date_less_than\n      value: $min\n",
        scope_ts(),
        "Operations:\n  - id: $min\n    operator: min_date\n    name: RFICDTC\n    domain: DM\n",
        "[TSVAL]",
    );
    let inventory = [ts_entry(), dm_entry()];
    let tables = HashMap::from([
        ("ts-id".to_string(), ts_table()),
        ("dm-id".to_string(), dm_table(&dm_dates())),
    ]);
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &inventory,
            &Budget::new(None, Some(0)),
            map_loader(&tables, &RefCell::new(Vec::new())),
        )
        .unwrap(),
        "ts-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

/// Ungrouped `min_date`/`max_date` results are typed text scalars,
/// regardless of which operator produced them. The equality form
/// fails every row of the non-empty Record target and projects both
/// typed outputs; the inequality form over the same values passes.
/// A text/integer comparison remains a static type mismatch before
/// any table load.
#[test]
fn yaml_min_max_date_scalars_compare_as_text() {
    let operations = "Operations:\n  - id: $min\n    operator: min_date\n    name: RFICDTC\n    domain: DM\n  - id: $max\n    operator: max_date\n    name: RFICDTC\n    domain: DM\n";
    for (operator, outcome, rows) in [
        ("equal_to", CheckOutcome::Fail, &[0_usize, 1, 2, 3][..]),
        ("not_equal_to", CheckOutcome::Pass, &[][..]),
    ] {
        let check = format!(
            "  all:\n    - name: $min\n      operator: {operator}\n      value: \"2021-01-02\"\n      value_is_literal: true\n    - name: $max\n      operator: {operator}\n      value: \"2021-02-03\"\n      value_is_literal: true\n"
        );
        let yaml = rule(&check, scope_ts(), operations, "[$min, $max]");
        let inventory = [ts_entry(), dm_entry()];
        let tables = HashMap::from([
            ("ts-id".to_string(), ts_table()),
            ("dm-id".to_string(), dm_table(&dm_dates())),
        ]);
        let calls = RefCell::new(Vec::new());
        let reports = evaluate_rule_on_submission(
            &yaml,
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap();
        assert_eq!(
            reports.reports()[1].outcome(),
            Some(CheckOutcome::Skip),
            "DM is out of scope yet still serves as the aggregate source"
        );
        let report = select(reports, "ts-id");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{operator}: {:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(outcome), "{operator}");
        assert_eq!(origins(&report), rows, "{operator}");
        for finding in report.record_findings() {
            let values = finding.values();
            assert_eq!(values[0].name(), "$min");
            assert_eq!(
                values[0].value(),
                &core_rs::OutputValue::Text("2021-01-02".to_string())
            );
            assert_eq!(values[1].name(), "$max");
            assert_eq!(
                values[1].value(),
                &core_rs::OutputValue::Text("2021-02-03".to_string())
            );
        }
        assert_eq!(
            calls
                .borrow()
                .iter()
                .filter(|id| id.as_str() == "ts-id")
                .count(),
            1,
            "{operator}: the target loads once"
        );
        assert_eq!(
            calls
                .borrow()
                .iter()
                .filter(|id| id.as_str() == "dm-id")
                .count(),
            1,
            "{operator}: the aggregate source loads once"
        );
    }

    let mismatched = rule(
        "  all:\n    - name: $min\n      operator: equal_to\n      value: 1\n",
        scope_ts(),
        "Operations:\n  - id: $min\n    operator: min_date\n    name: RFICDTC\n    domain: DM\n",
        "[$min]",
    );
    let submission = evaluate_rule_on_submission(
        &mismatched,
        &[ts_entry(), dm_entry()],
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Error);
    assert!(submission.reports().is_empty());
    let diagnostic = submission
        .diagnostic()
        .expect("a rejected definition carries a diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0]"));
    assert_eq!(
        diagnostic.message,
        "comparison sides do not type-fit: text values vs integer values"
    );
}

fn scope_ss() -> &'static str {
    "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [SS]\n"
}

fn ss_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ss-id")
        .with_domain("SS")
        .with_class("FINDINGS")
}

fn ds_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ds-id")
        .with_domain("DS")
        .with_class("EVENTS")
}

/// The CORE-900001 target: six `SS` rows — `DEAD` subjects `A` (two
/// rows), `B`, a null subject, and `C`, plus one `ALIVE` control.
fn ss_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("SSSTRESC", DataType::Utf8, true),
        ("SSDTC", DataType::Utf8, true),
    ]);
    table(
        schema,
        vec![
            (
                "USUBJID",
                utf8(&[Some("A"), Some("A"), Some("B"), None, Some("C"), Some("A")]),
            ),
            (
                "SSSTRESC",
                utf8(&[
                    Some("DEAD"),
                    Some("DEAD"),
                    Some("DEAD"),
                    Some("DEAD"),
                    Some("DEAD"),
                    Some("ALIVE"),
                ]),
            ),
            (
                "SSDTC",
                utf8(&[
                    Some("2020-01-03"),
                    Some("2020-01-04"),
                    Some("2016-01-01"),
                    Some("2021-01-01"),
                    Some("2018-01-01"),
                    Some("2010-01-01"),
                ]),
            ),
        ],
    )
}

/// The CORE-900001 source across two batches: `A` has a complete
/// date and a datetime whose local prefix wins, `B` only a partial
/// date, the null subject a later complete date — `C` has no group
/// at all.
fn ds_death_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DSSTDTC", DataType::Utf8, true),
    ]);
    [
        table(
            schema.clone(),
            vec![
                ("USUBJID", utf8(&[Some("A"), Some("A")])),
                (
                    "DSSTDTC",
                    utf8(&[Some("2020-01-01"), Some("2020-01-04T02:00")]),
                ),
            ],
        ),
        table(
            schema,
            vec![
                ("USUBJID", utf8(&[Some("B"), None])),
                ("DSSTDTC", utf8(&[Some("2016"), Some("2021-01-02")])),
            ],
        ),
    ]
    .concat()
}

/// CORE-900001: `date_less_than(SSDTC, $max)` where `$max` is
/// `max_date(DS.DSSTDTC, group: [USUBJID])` — each row binds its
/// own group's maximum, `A` → `2020-01-04` (the `T02:00` date
/// prefix), the null subject → `2021-01-02` (a real Null key part,
/// not the legacy cross-dataset 0), `B` → `""` from its partial-
/// only group and `C` → `""` with no group — both compare missing
/// and pass. Only rows 0 and 3 flag.
#[test]
fn yaml_grouped_max_date_binds_operand() {
    let yaml = rule(
        "  all:\n    - name: SSSTRESC\n      operator: equal_to\n      value: DEAD\n      value_is_literal: true\n    - name: SSDTC\n      operator: date_less_than\n      value: $max\n",
        scope_ss(),
        "Operations:\n  - id: $max\n    operator: max_date\n    name: DSSTDTC\n    domain: DS\n    group: [USUBJID]\n",
        "[SSSTRESC, SSDTC, $max]",
    );
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        ("ss-id".to_string(), ss_table()),
        ("ds-id".to_string(), ds_death_table()),
    ]);
    let calls = RefCell::new(Vec::new());
    let reports = evaluate_rule_on_submission(
        &yaml,
        &inventory,
        &Budget::default(),
        map_loader(&tables, &calls),
    )
    .unwrap();
    assert_eq!(
        reports.reports()[1].outcome(),
        Some(CheckOutcome::Skip),
        "DS is out of scope yet still serves as the aggregate source"
    );
    let report = select(reports, "ss-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0, 3]);
    let findings = report.record_findings();
    assert_eq!(
        findings[0].values()[2].value(),
        &core_rs::OutputValue::Text("2020-01-04".to_string())
    );
    assert_eq!(
        findings[1].values()[2].value(),
        &core_rs::OutputValue::Text("2021-01-02".to_string())
    );
}

/// The code-built rule joins the identical grouped maximum —
/// `RuleOperation::max_date` with a grouping key produces the
/// per-row text column the `column: $id` operand reads.
#[test]
fn code_built_grouped_max_date_binds_operand() {
    let rule = Rule::record_data(
        Plan::all([
            Plan::equal_to(
                Column::Name("SSSTRESC".to_string()),
                scalar_utf8(Some("DEAD")),
            ),
            Plan::date_less_than(
                "SSDTC",
                DateOperand::Column("$max".to_string()),
                DateComponent::Auto,
            )
            .expect("a column operand is always valid"),
        ]),
        "SSDTC is not before the subject's latest DSSTDTC",
        Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::max_date("$max", "DSSTDTC", Some(vec!["USUBJID".to_string()]))
            .with_domain("DS"),
    ])
    .with_output_variables(vec![
        "SSSTRESC".to_string(),
        "SSDTC".to_string(),
        "$max".to_string(),
    ])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["ALL".to_string()])
            .with_domains_include(vec!["SS".to_string()]),
    );
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        ("ss-id".to_string(), ss_table()),
        ("ds-id".to_string(), ds_death_table()),
    ]);
    let reports = rule
        .evaluate_on_submission(
            &inventory,
            &Budget::default(),
            map_loader(&tables, &RefCell::new(Vec::new())),
        )
        .unwrap();
    let report = select(reports, "ss-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 3]);
    assert_eq!(
        report.record_findings()[0].values()[2].value(),
        &core_rs::OutputValue::Text("2020-01-04".to_string())
    );
}

/// A mistyped key column surfaces at binding, before any source
/// scan — a typed-empty target still reports `Incomplete` rather
/// than silently skipping the join.
#[test]
fn grouped_max_date_mistyped_key_reports_before_scan() {
    let yaml = rule(
        "  all:\n    - name: SSSTRESC\n      operator: equal_to\n      value: DEAD\n      value_is_literal: true\n    - name: SSDTC\n      operator: date_less_than\n      value: $max\n",
        scope_ss(),
        "Operations:\n  - id: $max\n    operator: max_date\n    name: DSSTDTC\n    domain: DS\n    group: [USUBJID]\n",
        "[SSDTC]",
    );
    let target = schema(&[
        ("USUBJID", DataType::Int64, true),
        ("SSSTRESC", DataType::Utf8, true),
        ("SSDTC", DataType::Utf8, true),
    ]);
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            table(
                target,
                vec![
                    ("USUBJID", int64(&[])),
                    ("SSSTRESC", utf8(&[])),
                    ("SSDTC", utf8(&[])),
                ],
            ),
        ),
        ("ds-id".to_string(), ds_death_table()),
    ]);
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &[ss_entry(), ds_entry()],
            &Budget::default(),
            map_loader(&tables, &RefCell::new(Vec::new())),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

/// A grouped `max_date` row comparison composes with an independent
/// `distinct` sibling. The date operation reads the foreign DS source
/// through each row's key, while `distinct` reads the target's real
/// rows; neither operation is an input of the other. The findings keep
/// the same row provenance as the grouped-date-only rule and project
/// both typed results.
#[test]
fn grouped_max_date_composes_with_distinct_sibling() {
    let yaml = rule(
        "  all:\n    - name: SSSTRESC\n      operator: equal_to\n      value: DEAD\n      value_is_literal: true\n    - name: SSDTC\n      operator: date_less_than\n      value: $max\n",
        scope_ss(),
        "Operations:\n  - id: $max\n    operator: max_date\n    name: DSSTDTC\n    domain: DS\n    group: [USUBJID]\n  - id: $set\n    operator: distinct\n    name: SSSTRESC\n",
        "[SSSTRESC, SSDTC, $max, $set]",
    );
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        ("ss-id".to_string(), ss_table()),
        ("ds-id".to_string(), ds_death_table()),
    ]);
    let calls = RefCell::new(Vec::new());
    let reports = evaluate_rule_on_submission(
        &yaml,
        &inventory,
        &Budget::default(),
        map_loader(&tables, &calls),
    )
    .unwrap();
    assert_eq!(
        reports.reports()[1].outcome(),
        Some(CheckOutcome::Skip),
        "DS is out of scope yet still serves as the aggregate source"
    );
    let report = select(reports, "ss-id");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0, 3]);
    let findings = report.record_findings();
    assert_eq!(findings[0].origin().batch_ordinal, 0);
    assert_eq!(findings[0].origin().row_in_batch, 0);
    assert_eq!(findings[1].origin().batch_ordinal, 0);
    assert_eq!(findings[1].origin().row_in_batch, 3);
    for (finding, date, max) in [
        (&findings[0], "2020-01-03", "2020-01-04"),
        (&findings[1], "2021-01-01", "2021-01-02"),
    ] {
        let values = finding.values();
        assert_eq!(values[0].name(), "SSSTRESC");
        assert_eq!(
            values[0].value(),
            &core_rs::OutputValue::Text("DEAD".to_string())
        );
        assert_eq!(values[1].name(), "SSDTC");
        assert_eq!(
            values[1].value(),
            &core_rs::OutputValue::Text(date.to_string())
        );
        assert_eq!(values[2].name(), "$max");
        assert_eq!(
            values[2].value(),
            &core_rs::OutputValue::Text(max.to_string())
        );
        assert_eq!(values[3].name(), "$set");
        let core_rs::OutputValue::StringList(list) = values[3].value() else {
            panic!("$set must project as a text list: {:?}", values[3].value())
        };
        assert_eq!(list.values(), ["ALIVE", "DEAD"]);
    }
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "ss-id")
            .count(),
        1,
        "the target loads once"
    );
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "ds-id")
            .count(),
        1,
        "the grouped date source loads once"
    );
}

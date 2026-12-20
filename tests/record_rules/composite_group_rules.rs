//! Public acceptance tests for composite-key grouped `record_count`
//! inside `Record Data` rules — the CORE-900001/215 shape: a
//! `group: [USUBJID, EPOCH]` count joins each row's composite key
//! and combines with a same-table `is_not_unique_set` leaf, while a
//! scope-excluded foreign source stays rejected before any load.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, ExecutionStatus, Plan, Rule, RuleOperation, Scope,
    Sensitivity, evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// The minimal adopted-rule envelope shared by the YAML cases.
fn rule(check: &str, scope: &str, operations: &str, outputs: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE14\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         {scope}\
         {operations}\
         Outcome:\n  Message: duplicate disposition subcategory\n  Output Variables: {outputs}\n\
         Check:\n{check}"
    )
}

fn scope_ds() -> &'static str {
    "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [DS]\n"
}

fn ds_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ds-id")
        .with_domain("DS")
        .with_class("TRIAL DESIGN")
}

fn dm_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("dm-id")
        .with_domain("DM")
        .with_class("SPECIAL PURPOSE")
}

/// DS across two batches — the CORE-900001/215 shape: `(A, BASE)`
/// and `(null, BASE)` keys repeat among `DISPOSITION EVENT` rows,
/// `(A, FOLLOW)` occurs twice but only once with a matching
/// `DSCAT`, and `(A, BASE)` on `STUDY TREATMENT` is unique.
fn ds_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("EPOCH", DataType::Utf8, true),
        ("DSCAT", DataType::Utf8, true),
        ("DSSCAT", DataType::Utf8, true),
    ]);
    let de = "DISPOSITION EVENT";
    let p = "STUDY PARTICIPATION";
    let t = "STUDY TREATMENT";
    let other = "PROTOCOL MILESTONE";
    let batch1 = table(
        schema.clone(),
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("A"), None, None])),
            (
                "EPOCH",
                utf8(&[Some("BASE"), Some("BASE"), Some("BASE"), Some("BASE")]),
            ),
            ("DSCAT", utf8(&[Some(de), Some(de), Some(de), Some(de)])),
            ("DSSCAT", utf8(&[Some(p), Some(p), Some(t), Some(t)])),
        ],
    );
    let batch2 = table(
        schema,
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("A"), Some("A")])),
            (
                "EPOCH",
                utf8(&[Some("FOLLOW"), Some("FOLLOW"), Some("BASE")]),
            ),
            ("DSCAT", utf8(&[Some(de), Some(other), Some(other)])),
            ("DSSCAT", utf8(&[Some(p), Some(p), Some(t)])),
        ],
    );
    [batch1, batch2].concat()
}

fn operations_yaml(domain: &str) -> String {
    format!(
        "Operations:\n  - id: $count\n    operator: record_count\n    name: DSCAT\n    domain: {domain}\n    filter:\n      DSCAT: 'DISPOSITION EVENT'\n    group: [USUBJID, EPOCH]\n"
    )
}

fn check_yaml(dsscat: &str) -> String {
    format!(
        "  all:\n    - name: $count\n      operator: greater_than\n      value: 1\n    - name: DSSCAT\n      operator: equal_to\n      value: '{dsscat}'\n      value_is_literal: true\n    - name: DSSCAT\n      operator: is_not_unique_set\n      value: [USUBJID, EPOCH]\n"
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

fn global_rows(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row)
        .collect()
}

/// CORE-900001: a `STUDY PARTICIPATION` row whose `(USUBJID, EPOCH)`
/// group repeats among `DISPOSITION EVENT` rows is a finding — the
/// joined composite count is `> 1` and the key set is non-unique.
/// `(A, FOLLOW)` rows stay clean: their filtered group count is `1`.
#[test]
fn yaml_participation() {
    let yaml = rule(
        &check_yaml("STUDY PARTICIPATION"),
        scope_ds(),
        &operations_yaml("DS"),
        "[DSSCAT, $count]",
    );
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &[ds_entry()],
            &Budget::default(),
            map_loader(&HashMap::from([("ds-id".to_string(), ds_table())]), &calls),
        )
        .unwrap(),
        "ds-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(
        global_rows(&report),
        [0, 1],
        "only the two (A, BASE) participation rows fail"
    );
    assert_eq!(findings[0].origin().batch_ordinal, 0);
    assert_eq!(findings[0].origin().row_in_batch, 0);
    // The `$count` output shows the joined composite group size.
    assert_eq!(
        findings[0].values()[1].value(),
        &core_rs::OutputValue::Int64(2)
    );
}

/// CORE-900002: the same composite count + `is_not_unique_set`
/// applied to `STUDY TREATMENT` — only the `(null, BASE)` rows flag;
/// the second-batch `(A, BASE)` treatment row is unique and passes.
#[test]
fn yaml_treatment() {
    let yaml = rule(
        &check_yaml("STUDY TREATMENT"),
        scope_ds(),
        &operations_yaml("DS"),
        "[DSSCAT, $count]",
    );
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &[ds_entry()],
            &Budget::default(),
            map_loader(
                &HashMap::from([("ds-id".to_string(), ds_table())]),
                &RefCell::new(Vec::new()),
            ),
        )
        .unwrap(),
        "ds-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(
        global_rows(&report),
        [2, 3],
        "only the two (null, BASE) treatment rows fail"
    );
    assert_eq!(findings[0].origin().batch_ordinal, 0);
    assert_eq!(findings[0].origin().row_in_batch, 2);
    assert_eq!(
        findings[0].values()[1].value(),
        &core_rs::OutputValue::Int64(2)
    );
}

/// The code-built rule evaluates the identical composite grouping —
/// `RuleOperation::record_count` with a multi-column grouping key —
/// with the same findings as the YAML form.
#[test]
fn code_built_composite_count_with_unique_set() {
    let rule = Rule::record_data(
        Plan::all([
            Plan::greater_than(Column::Name("$count".to_string()), scalar_int64(Some(1))),
            Plan::equal_to(
                Column::Name("DSSCAT".to_string()),
                scalar_utf8(Some("STUDY PARTICIPATION")),
            ),
            Plan::is_not_unique_set("DSSCAT", vec!["USUBJID".to_string(), "EPOCH".to_string()]),
        ]),
        "duplicate disposition subcategory",
        Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::record_count(
            "$count",
            Some("DSCAT".to_string()),
            Some(vec!["USUBJID".to_string(), "EPOCH".to_string()]),
        )
        .with_domain("DS")
        .with_filter(vec![("DSCAT".to_string(), "DISPOSITION EVENT".to_string())]),
    ])
    .with_output_variables(vec!["DSSCAT".to_string(), "$count".to_string()])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["ALL".to_string()])
            .with_domains_include(vec!["DS".to_string()]),
    );
    let report = select(
        rule.evaluate_on_submission(
            &[ds_entry()],
            &Budget::default(),
            map_loader(
                &HashMap::from([("ds-id".to_string(), ds_table())]),
                &RefCell::new(Vec::new()),
            ),
        )
        .unwrap(),
        "ds-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(global_rows(&report), [0, 1]);
    assert_eq!(
        report.record_findings()[0].values()[1].value(),
        &core_rs::OutputValue::Int64(2)
    );
}

/// `(USUBJID, EPOCH, DSCAT)` rows of a count source.
fn keyed_count_table(
    usubjid: &[Option<&str>],
    epoch: &[Option<&str>],
    dscat: &[Option<&str>],
) -> Vec<RecordBatch> {
    assert_eq!(usubjid.len(), epoch.len());
    assert_eq!(usubjid.len(), dscat.len());
    table(
        schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("EPOCH", DataType::Utf8, true),
            ("DSCAT", DataType::Utf8, true),
        ]),
        vec![
            ("USUBJID", utf8(usubjid)),
            ("EPOCH", utf8(epoch)),
            ("DSCAT", utf8(dscat)),
        ],
    )
}

/// DM supplies three filtered `(null, BASE)` rows and no `(A, BASE)`
/// row — deliberately different counts from the DS target — plus
/// rows outside the filter. It has no `DSSCAT` column at all, so the
/// uniqueness leaf can only be the target-table outcome.
fn dm_foreign_count_table() -> Vec<RecordBatch> {
    keyed_count_table(
        &[None, None, None, Some("A"), Some("A")],
        &[
            Some("BASE"),
            Some("BASE"),
            Some("BASE"),
            Some("FOLLOW"),
            Some("FOLLOW"),
        ],
        &[
            Some("DISPOSITION EVENT"),
            Some("DISPOSITION EVENT"),
            Some("DISPOSITION EVENT"),
            Some("DISPOSITION EVENT"),
            Some("PROTOCOL MILESTONE"),
        ],
    )
}

/// A grouped count sourced from a different dataset joins by its own
/// declared keys while `is_not_unique_set` remains an original-target
/// whole-table outcome. DM's filtered `(null, BASE)` count is `3`
/// although that key occurs only twice in DS; `(A, BASE)` counts `0`
/// in DM. Only the two target treatment rows satisfying every leaf
/// fail, with the foreign count projected beside them.
#[test]
fn foreign_source_count_composes_with_unique_set() {
    let yaml = rule(
        &check_yaml("STUDY TREATMENT"),
        scope_ds(),
        &operations_yaml("DM"),
        "[DSSCAT, $count]",
    );
    let inventory = [ds_entry(), dm_entry()];
    let tables = HashMap::from([
        ("ds-id".to_string(), ds_table()),
        ("dm-id".to_string(), dm_foreign_count_table()),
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
        "DM is out of scope yet still serves as the count source"
    );
    let report = select(reports, "ds-id");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        global_rows(&report),
        [2, 3],
        "only the duplicate target treatment rows whose foreign key count exceeds one fail"
    );
    let findings = report.record_findings();
    assert_eq!(findings[0].origin().batch_ordinal, 0);
    assert_eq!(findings[0].origin().row_in_batch, 2);
    assert_eq!(findings[1].origin().batch_ordinal, 0);
    assert_eq!(findings[1].origin().row_in_batch, 3);
    for finding in findings {
        let values = finding.values();
        assert_eq!(values[0].name(), "DSSCAT");
        assert_eq!(
            values[0].value(),
            &core_rs::OutputValue::Text("STUDY TREATMENT".to_string())
        );
        assert_eq!(values[1].name(), "$count");
        assert_eq!(values[1].value(), &core_rs::OutputValue::Int64(3));
    }
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "ds-id")
            .count(),
        1,
        "the target loads once"
    );
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "dm-id")
            .count(),
        1,
        "the foreign count source loads once"
    );
}

/// A DS target whose `DSCAT` value is constant across a batch split:
/// `(A, BASE)` twice, `(B, BASE)` once, then `(null, BASE)` twice.
fn same_cat_ds_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("EPOCH", DataType::Utf8, true),
        ("DSCAT", DataType::Utf8, true),
    ]);
    let de = "DISPOSITION EVENT";
    let batch1 = batch(
        schema.clone(),
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("A"), Some("B")])),
            ("EPOCH", utf8(&[Some("BASE"), Some("BASE"), Some("BASE")])),
            ("DSCAT", utf8(&[Some(de), Some(de), Some(de)])),
        ],
    );
    let batch2 = batch(
        schema,
        vec![
            ("USUBJID", utf8(&[None, None])),
            ("EPOCH", utf8(&[Some("BASE"), Some("BASE")])),
            ("DSCAT", utf8(&[Some(de), Some(de)])),
        ],
    );
    vec![batch1, batch2]
}

/// DM's filtered key counts are `(A, BASE)=2`, `(B, BASE)=1`, and
/// `(null, BASE)=3`; its final non-matching `DSCAT` also makes the
/// source table non-constant, so a pass/fail confusion with the
/// target's `has_same_values` outcome is observable.
fn dm_same_values_count_table() -> Vec<RecordBatch> {
    keyed_count_table(
        &[Some("A"), Some("B"), None, Some("A"), None, None, Some("Z")],
        &[Some("BASE"); 7],
        &[
            Some("DISPOSITION EVENT"),
            Some("DISPOSITION EVENT"),
            Some("DISPOSITION EVENT"),
            Some("DISPOSITION EVENT"),
            Some("DISPOSITION EVENT"),
            Some("DISPOSITION EVENT"),
            Some("PROTOCOL MILESTONE"),
        ],
    )
}

/// A grouped count composes with any independent source-table
/// whole-table leaf, not just `is_not_unique_set`. Here the constant
/// `DSCAT` outcome is evaluated on the original DS rows while the
/// keyed counts come from DM. The constant leaf alone would fail every
/// row; the independent count join admits only the `(A, BASE)` and
/// `(null, BASE)` rows whose foreign counts exceed one.
#[test]
fn grouped_count_composes_with_same_values_leaf() {
    let yaml = rule(
        "  all:\n    - name: $count\n      operator: greater_than\n      value: 1\n    - name: DSCAT\n      operator: has_same_values\n",
        scope_ds(),
        &operations_yaml("DM"),
        "[USUBJID, DSCAT, $count]",
    );
    let inventory = [ds_entry(), dm_entry()];
    let tables = HashMap::from([
        ("ds-id".to_string(), same_cat_ds_table()),
        ("dm-id".to_string(), dm_same_values_count_table()),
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
        "DM is out of scope yet still serves as the count source"
    );
    let report = select(reports, "ds-id");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(global_rows(&report), [0, 1, 3, 4]);
    let findings = report.record_findings();
    let provenance: Vec<(usize, usize)> = findings
        .iter()
        .map(|finding| {
            (
                finding.origin().batch_ordinal,
                finding.origin().row_in_batch,
            )
        })
        .collect();
    assert_eq!(provenance, [(0, 0), (0, 1), (1, 0), (1, 1)]);
    for (finding, (subject, count)) in
        findings
            .iter()
            .zip([(Some("A"), 2_i64), (Some("A"), 2), (None, 3), (None, 3)])
    {
        let values = finding.values();
        assert_eq!(values[0].name(), "USUBJID");
        let expected_subject = match subject {
            Some(subject) => core_rs::OutputValue::Text(subject.to_string()),
            None => core_rs::OutputValue::Null,
        };
        assert_eq!(values[0].value(), &expected_subject);
        assert_eq!(values[1].name(), "DSCAT");
        assert_eq!(
            values[1].value(),
            &core_rs::OutputValue::Text("DISPOSITION EVENT".to_string())
        );
        assert_eq!(values[2].name(), "$count");
        assert_eq!(values[2].value(), &core_rs::OutputValue::Int64(count));
    }
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "ds-id")
            .count(),
        1,
        "the target loads once"
    );
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "dm-id")
            .count(),
        1,
        "the foreign count source loads once"
    );
}

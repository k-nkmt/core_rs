use crate::common::*;
use arrow_array::{ArrayRef, Date32Array, RecordBatch};
use arrow_schema::{DataType, Field, Schema};
use core_rs::{
    BasicMatch, Budget, CheckOutcome, Column, DatasetEntry, DefineMetadata, ExecutionStatus,
    JoinType, OutputValue, Plan, ReferenceData, Rule, RuleOperation, Scope, Sensitivity,
    evaluate_rule_on_submission, evaluate_rule_on_submission_with_references,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// The reduced CORE-900001 shape: a `Sensitivity: Group` Record Data
/// rule over `Grouping_Variables`, with a same-target filtered
/// grouped `record_count` bound into the Check.
fn rule(
    grouping: &str,
    operations: &str,
    check: &str,
    outputs: &[&str],
    sensitivity: &str,
) -> String {
    let outputs_yaml = if outputs.is_empty() {
        String::new()
    } else {
        format!("  Output Variables: [{}]\n", outputs.join(", "))
    };
    let operations_yaml = if operations.is_empty() {
        String::new()
    } else {
        format!("Operations:\n{operations}\n")
    };
    let grouping_yaml = if grouping.is_empty() {
        String::new()
    } else {
        format!("Grouping_Variables: {grouping}\n")
    };
    format!(
        "Core:\n  Id: TESTGROUP1\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: {sensitivity}\n\
         {grouping_yaml}\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: value mismatch\n{outputs_yaml}\
         {operations_yaml}\
         Check:\n{check}",
    )
}

const STYPE_COUNT: &str = "  - id: $STYPE_INTERVENTIONAL\n    operator: record_count\n\
   \x20   filter:\n      TSPARMCD: STYPE\n      TSVAL: INTERVENTIONAL\n\
   \x20   group: [TSGRPID]\n";

const PCLAS_CHECK: &str = "  all:\n    - name: TSPARMCD\n      operator: equal_to\n\
   \x20     value: PCLAS\n      value_is_literal: true\n\
   \x20   - name: $STYPE_INTERVENTIONAL\n      operator: greater_than_or_equal_to\n\
   \x20     value: 1\n    - name: TSVAL\n      operator: empty\n";

fn ts_schema() -> std::sync::Arc<arrow_schema::Schema> {
    schema(&[
        ("TSGRPID", DataType::Utf8, true),
        ("TSPARMCD", DataType::Utf8, true),
        ("TSVAL", DataType::Utf8, true),
    ])
}

fn ts_batch(rows: &[(Option<&str>, &str, Option<&str>)]) -> RecordBatch {
    batch(
        ts_schema(),
        vec![
            (
                "TSGRPID",
                utf8(&rows.iter().map(|r| r.0).collect::<Vec<_>>()),
            ),
            (
                "TSPARMCD",
                utf8(&rows.iter().map(|r| Some(r.1)).collect::<Vec<_>>()),
            ),
            ("TSVAL", utf8(&rows.iter().map(|r| r.2).collect::<Vec<_>>())),
        ],
    )
}

fn eval_ts(yaml: &str, batches: &[RecordBatch]) -> TestReport {
    evaluate_yaml(
        yaml,
        "ts.xpt",
        batches,
        "TS",
        "TRIAL DESIGN",
        &Budget::default(),
    )
}

fn key<'a>(finding: &'a core_rs::GroupFinding) -> Vec<(&'a str, &'a OutputValue)> {
    finding
        .key()
        .iter()
        .map(|value| (value.name(), value.value()))
        .collect()
}

fn contributor_rows(finding: &core_rs::GroupFinding) -> Vec<usize> {
    finding
        .contributors()
        .iter()
        .map(|f| f.origin().global_row)
        .collect()
}

#[test]
fn grouped_count_coalesces_failures_by_declared_key() {
    // Global rows: batch 0 rows 0-1 provide each key's STYPE count;
    // batch 1 is empty; failures land on batches 2 and 3.
    let b0 = ts_batch(&[
        (Some("A"), "STYPE", Some("INTERVENTIONAL")),
        (None, "STYPE", Some("INTERVENTIONAL")),
    ]);
    let b1 = RecordBatch::new_empty(ts_schema());
    let b2 = ts_batch(&[
        (Some("A"), "PCLAS", None),
        (Some(""), "STYPE", Some("INTERVENTIONAL")),
        (Some("G2"), "INTTYPE", Some("DRUG")),
    ]);
    let b3 = ts_batch(&[
        (None, "PCLAS", None),
        (Some("A"), "PCLAS", None),
        (Some(""), "PCLAS", None),
        (Some("G2"), "PCLAS", None),
    ]);
    let yaml = rule(
        "[TSGRPID]",
        STYPE_COUNT,
        PCLAS_CHECK,
        &["TSGRPID", "TSPARMCD", "TSVAL", "$STYPE_INTERVENTIONAL"],
        "Group",
    );
    let report = eval_ts(&yaml, &[b0, b1, b2, b3]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(report.record_findings().is_empty());
    assert!(report.dataset_finding().is_none());

    let groups = report.group_findings();
    assert_eq!(groups.len(), 3);
    // First-failing-row order: `A` fails at row 2, `null` at 5, `""`
    // at 7 — the empty text key is its own group.
    assert_eq!(key(&groups[0])[0].1, &OutputValue::Text("A".to_string()));
    assert_eq!(contributor_rows(&groups[0]), vec![2, 6]);
    assert_eq!(key(&groups[1])[0].1, &OutputValue::Null);
    assert_eq!(contributor_rows(&groups[1]), vec![5]);
    assert_eq!(key(&groups[2])[0].1, &OutputValue::Text(String::new()));
    assert_eq!(contributor_rows(&groups[2]), vec![7]);
    for group in groups {
        assert_eq!(group.message(), "value mismatch");
    }
    // Each contributor keeps its own origin and output values.
    let first = &groups[0].contributors()[0];
    assert_eq!(first.origin().batch_ordinal, 2);
    assert_eq!(first.origin().row_in_batch, 0);
    let values: Vec<(&str, &OutputValue)> = first
        .values()
        .iter()
        .map(|v| (v.name(), v.value()))
        .collect();
    assert_eq!(
        values,
        vec![
            ("TSGRPID", &OutputValue::Text("A".to_string())),
            ("TSPARMCD", &OutputValue::Text("PCLAS".to_string())),
            ("TSVAL", &OutputValue::Null),
            ("$STYPE_INTERVENTIONAL", &OutputValue::Int64(1)),
        ]
    );
}

#[test]
fn group_without_operations_uses_the_record_scan() {
    let yaml = rule(
        "[TSGRPID]",
        "",
        "  all:\n    - name: TSVAL\n      operator: empty\n",
        &["TSPARMCD", "TSVAL"],
        "Group",
    );
    let report = eval_ts(
        &yaml,
        &[ts_batch(&[
            (Some("A"), "PCLAS", None),
            (Some("B"), "PCLAS", Some("x")),
            (Some("A"), "STYPE", None),
            (None, "PCLAS", None),
        ])],
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let groups = report.group_findings();
    assert_eq!(groups.len(), 2);
    assert_eq!(key(&groups[0])[0].1, &OutputValue::Text("A".to_string()));
    assert_eq!(contributor_rows(&groups[0]), vec![0, 2]);
    assert_eq!(key(&groups[1])[0].1, &OutputValue::Null);
    assert_eq!(contributor_rows(&groups[1]), vec![3]);
}

#[test]
fn record_sensitivity_keeps_row_findings_with_declared_grouping() {
    // The same declaration at `Sensitivity: Record` is inert — the
    // findings stay row-wise.
    let yaml = rule(
        "[TSGRPID]",
        STYPE_COUNT,
        PCLAS_CHECK,
        &["TSGRPID", "TSPARMCD", "TSVAL"],
        "Record",
    );
    let report = eval_ts(
        &yaml,
        &[ts_batch(&[
            (Some("A"), "STYPE", Some("INTERVENTIONAL")),
            (Some("A"), "PCLAS", None),
            (Some("A"), "PCLAS", None),
        ])],
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(report.group_findings().is_empty());
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row)
        .collect();
    assert_eq!(rows, vec![1, 2]);
}

#[test]
fn composite_key_keeps_declaration_order_and_distinguishes_empty() {
    let yaml = rule(
        "[TSGRPID, TSPARMCD]",
        "",
        "  all:\n    - name: TSVAL\n      operator: empty\n",
        &["TSVAL"],
        "Group",
    );
    let report = eval_ts(
        &yaml,
        &[ts_batch(&[
            (Some("A"), "PCLAS", None),
            (Some("A"), "STYPE", None),
            (Some(""), "PCLAS", None),
            (None, "PCLAS", None),
            (Some("A"), "PCLAS", Some("")),
        ])],
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let groups = report.group_findings();
    // ("A","PCLAS") rows 0 and 4 — "" TSVAL is empty — then
    // ("A","STYPE"), ("","PCLAS"), (null,"PCLAS") in first-fail order.
    assert_eq!(groups.len(), 4);
    let keys: Vec<Vec<(&str, &OutputValue)>> = groups
        .iter()
        .map(|g| g.key().iter().map(|v| (v.name(), v.value())).collect())
        .collect();
    assert_eq!(
        keys[0],
        vec![
            ("TSGRPID", &OutputValue::Text("A".to_string())),
            ("TSPARMCD", &OutputValue::Text("PCLAS".to_string())),
        ]
    );
    assert_eq!(contributor_rows(&groups[0]), vec![0, 4]);
    assert_eq!(contributor_rows(&groups[1]), vec![1]);
    assert_eq!(contributor_rows(&groups[2]), vec![2]);
    assert_eq!(contributor_rows(&groups[3]), vec![3]);
}

#[test]
fn typed_key_columns_bind_int_and_normalize_nan() {
    // An `Int64` key projects as an `Int64` output.
    let int_batch = batch(
        schema(&[
            ("TSGRPID", DataType::Int64, true),
            ("TSVAL", DataType::Int64, true),
        ]),
        vec![
            ("TSGRPID", int64(&[Some(1), Some(1), None, Some(2)])),
            ("TSVAL", int64(&[Some(0), None, None, Some(0)])),
        ],
    );
    let yaml = rule(
        "[TSGRPID]",
        "",
        "  all:\n    - name: TSVAL\n      operator: empty\n",
        &["TSVAL"],
        "Group",
    );
    let report = eval_ts(&yaml, &[int_batch]);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let groups = report.group_findings();
    // Only null TSVAL cells fail; the zero values are populated.
    assert_eq!(groups.len(), 2);
    assert_eq!(key(&groups[0])[0].1, &OutputValue::Int64(1));
    assert_eq!(contributor_rows(&groups[0]), vec![1]);
    assert_eq!(key(&groups[1])[0].1, &OutputValue::Null);
    assert_eq!(contributor_rows(&groups[1]), vec![2]);

    // A `Float64` key coalesces `NaN` into the missing group and
    // `±0` into one group, like the collected table keys do.
    let float_batch = batch(
        schema(&[
            ("TSGRPID", DataType::Float64, true),
            ("TSVAL", DataType::Int64, true),
        ]),
        vec![
            (
                "TSGRPID",
                float64(&[Some(1.5), Some(f64::NAN), None, Some(-0.0)]),
            ),
            ("TSVAL", int64(&[None, None, None, None])),
        ],
    );
    let report = eval_ts(&yaml, &[float_batch]);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let groups = report.group_findings();
    assert_eq!(groups.len(), 3);
    assert_eq!(key(&groups[0])[0].1, &OutputValue::Float64(1.5));
    assert_eq!(contributor_rows(&groups[0]), vec![0]);
    // `NaN` and a real null share the missing key while `-0.0` is
    // its own group (`float_bits` normalizes the zero sign).
    assert_eq!(key(&groups[1])[0].1, &OutputValue::Null);
    assert_eq!(contributor_rows(&groups[1]), vec![1, 2]);
    assert_eq!(key(&groups[2])[0].1, &OutputValue::Float64(0.0));
    assert_eq!(contributor_rows(&groups[2]), vec![3]);
}

#[test]
fn grouping_variable_binding_diagnostics() {
    // A missing key column is reporting metadata: zero rows, an
    // entirely passing scan, and an entirely skipped scan never
    // materialize a group finding, so the defect stays hidden.
    let yaml = rule(
        "[NOSUCH]",
        "",
        "  all:\n    - name: TSVAL\n      operator: empty\n",
        &[],
        "Group",
    );
    let report = eval_ts(&yaml, &[RecordBatch::new_empty(ts_schema())]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "empty_input"
    );

    let report = eval_ts(&yaml, &[ts_batch(&[(Some("A"), "P", Some("populated"))])]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    let without_check_column = batch(
        schema(&[("TSGRPID", DataType::Utf8, true)]),
        vec![("TSGRPID", utf8(&[Some("A")]))],
    );
    let report = eval_ts(&yaml, &[without_check_column]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "row_skipped"
    );

    // Once a row violates the Check, the missing grouping key is
    // required to materialize the finding and therefore surfaces.
    let report = eval_ts(&yaml, &[ts_batch(&[(Some("A"), "P", None)])]);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_attribute");
    assert!(diagnostic.message.contains("NOSUCH"));

    // `--GRPID` expands against the domain to `TSGRPID`.
    // The available key still groups contributors when the other column is absent.
    let yaml = rule(
        "[--GRPID, NOSUCH]",
        "",
        "  all:\n    - name: TSVAL\n      operator: empty\n",
        &[],
        "Group",
    );
    let report = eval_ts(
        &yaml,
        &[ts_batch(&[(Some("A"), "P", None), (Some("A"), "P", None)])],
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let groups = report.group_findings();
    assert_eq!(groups.len(), 1);
    let [(name, value)] = key(&groups[0])[..] else {
        panic!("a single-component key");
    };
    assert_eq!(name, "TSGRPID");
    assert_eq!(value, &OutputValue::Text("A".to_string()));

    // The prefixed and plain forms resolve to the same column.
    let yaml = rule(
        "[TSGRPID, --GRPID]",
        "",
        "  all:\n    - name: TSVAL\n      operator: empty\n",
        &[],
        "Group",
    );
    let report = eval_ts(&yaml, &[ts_batch(&[(Some("A"), "P", None)])]);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");

    // A wrongly-typed key column is incomplete.
    let bad_key: ArrayRef = std::sync::Arc::new(Date32Array::from(vec![Some(0)]));
    let bad = batch(
        schema(&[
            ("TSGRPID", DataType::Date32, true),
            ("TSVAL", DataType::Utf8, true),
        ]),
        vec![("TSGRPID", bad_key), ("TSVAL", utf8(&[None]))],
    );
    let yaml = rule(
        "[TSGRPID]",
        "",
        "  all:\n    - name: TSVAL\n      operator: empty\n",
        &[],
        "Group",
    );
    let report = eval_ts(&yaml, &[bad]);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

#[test]
fn grouping_variable_definition_errors() {
    // `Sensitivity: Group` requires a declared, nonempty, unique,
    // canonical name list. These are invalid definitions before input
    // resolution — not unsupported shapes or runtime data problems.
    for (grouping, path) in [
        ("", "Grouping_Variables"),
        ("[]", "Grouping_Variables"),
        ("[TSGRPID, TSGRPID]", "Grouping_Variables[1]"),
        ("[BAD NAME]", "Grouping_Variables[0]"),
        ("[$X]", "Grouping_Variables[0]"),
    ] {
        let yaml = rule(
            grouping,
            "",
            "  all:\n    - name: TSVAL\n      operator: empty\n",
            &[],
            "Group",
        );
        let report = eval_ts(&yaml, &[ts_batch(&[(Some("A"), "P", None)])]);
        assert_eq!(report.status(), ExecutionStatus::Error, "{grouping}");
        let diagnostic = report.diagnostic().expect("a definition diagnostic");
        assert_eq!(diagnostic.code, "invalid_definition", "{grouping}");
        assert_eq!(diagnostic.path.as_deref(), Some(path), "{grouping}");
    }
}

/// `Grouping_Variables` outside `Sensitivity: Group` is inert. The
/// same Dataset-sensitive row scan, typed count output, and packed
/// column output result whether the key declaration is present.
#[test]
fn dataset_grouping_variables_are_inert() {
    let check = "  all:\n    - name: TSVAL\n      operator: empty\n";
    let operations = "  - id: $ROWS\n    operator: record_count\n";
    let rows = ts_batch(&[
        (Some("A"), "PCLAS", None),
        (Some("A"), "PCLAS", Some("x")),
        (Some("B"), "STYPE", None),
    ]);
    let shape = |grouping: &str| {
        let yaml = rule(
            grouping,
            operations,
            check,
            &["TSPARMCD", "$ROWS"],
            "Dataset",
        );
        let report = eval_ts(&yaml, std::slice::from_ref(&rows));
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{grouping}: {:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        assert!(report.record_findings().is_empty());
        assert!(report.group_findings().is_empty());
        let finding = report.dataset_finding().expect("a dataset finding");
        let failing: Vec<usize> = finding
            .failing_rows()
            .iter()
            .map(|row| row.global_row)
            .collect();
        assert_eq!(finding.values().len(), 1, "{grouping}");
        assert_eq!(finding.scalar_values().len(), 1, "{grouping}");
        let count = match finding.scalar_values()[0].value() {
            OutputValue::Int64(count) => *count,
            other => panic!("expected a typed Int64 count, got {other:?}"),
        };
        (
            failing,
            finding.values()[0].name().to_string(),
            finding.values()[0].value().to_string(),
            finding.scalar_values()[0].name().to_string(),
            count,
        )
    };
    let plain = shape("");
    let grouped = shape("[TSGRPID]");
    assert_eq!(grouped, plain);
    assert_eq!(
        grouped,
        (
            vec![0, 2],
            "TSPARMCD".to_string(),
            "PCLAS, STYPE".to_string(),
            "$ROWS".to_string(),
            3,
        )
    );
}

/// A Basic match is orthogonal to Group reporting even when no
/// operation participates: the row scan and join run normally, then
/// the failing left rows coalesce under the declared key.
#[test]
fn group_sensitivity_composes_with_a_plain_match() {
    let yaml = rule(
        "[TSGRPID]",
        "",
        "  all:\n    - name: TSVAL\n      operator: empty\n",
        &["TSGRPID", "TSPARMCD", "TSVAL"],
        "Group",
    )
    .replace(
        "Check:",
        "Match Datasets:\n  - Name: DM\n    Keys: [TSGRPID]\nCheck:",
    );
    let target = DatasetEntry::new("ts.xpt").with_domain("TS");
    let entries = [target, dm_match_entry()];
    let target_rows = ts_batch(&[
        (Some("A"), "PCLAS", None),
        (Some("B"), "PCLAS", Some("x")),
        (Some("A"), "STYPE", None),
        (Some("C"), "PCLAS", None),
    ]);
    let dm_rows = table(
        schema(&[
            ("TSGRPID", DataType::Utf8, true),
            ("DTHFL", DataType::Utf8, true),
        ]),
        vec![
            ("TSGRPID", utf8(&[Some("A"), Some("B"), Some("C")])),
            ("DTHFL", utf8(&[Some("Y"), Some("Y"), Some("N")])),
        ],
    );
    let tables = HashMap::from([
        ("ts.xpt".to_string(), vec![target_rows]),
        ("dm-id".to_string(), dm_rows),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = eval_001078(&yaml, target, &entries, &tables, &calls);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.matched_dataset_id(), Some("dm-id"));
    let mut loads = calls.borrow().clone();
    loads.sort();
    assert_eq!(loads, vec!["dm-id".to_string(), "ts.xpt".to_string()]);

    let groups = report.group_findings();
    assert_eq!(groups.len(), 2);
    assert_eq!(
        key(&groups[0]),
        vec![("TSGRPID", &OutputValue::Text("A".to_string()))]
    );
    assert_eq!(contributor_rows(&groups[0]), vec![0, 2]);
    assert_eq!(
        contributor_origins(&groups[0]),
        vec![(0, "dm-id", 0), (2, "dm-id", 0)]
    );
    assert_eq!(
        finding_values(&groups[0].contributors()[0]),
        vec![
            ("TSGRPID", &OutputValue::Text("A".to_string())),
            ("TSPARMCD", &OutputValue::Text("PCLAS".to_string())),
            ("TSVAL", &OutputValue::Null),
        ]
    );
    assert_eq!(
        key(&groups[1]),
        vec![("TSGRPID", &OutputValue::Text("C".to_string()))]
    );
    assert_eq!(contributor_origins(&groups[1]), vec![(3, "dm-id", 2)]);
}

/// A joined Group scan follows the same latent-reporting contract:
/// an unbound grouping key stays hidden when every joined row passes,
/// and surfaces once a violation needs the key.
#[test]
fn matched_grouping_key_defect_is_latent_without_violations() {
    let yaml = rule(
        "[NOSUCH]",
        "",
        "  all:\n    - name: TSVAL\n      operator: empty\n",
        &[],
        "Group",
    )
    .replace(
        "Check:",
        "Match Datasets:\n  - Name: DM\n    Keys: [TSGRPID]\nCheck:",
    );
    let target = DatasetEntry::new("ts.xpt").with_domain("TS");
    let entries = [target, dm_match_entry()];
    let dm_rows = table(
        schema(&[
            ("TSGRPID", DataType::Utf8, true),
            ("DTHFL", DataType::Utf8, true),
        ]),
        vec![
            ("TSGRPID", utf8(&[Some("A")])),
            ("DTHFL", utf8(&[Some("Y")])),
        ],
    );

    let target_rows = ts_batch(&[(Some("A"), "PCLAS", Some("populated"))]);
    let tables = HashMap::from([
        ("ts.xpt".to_string(), vec![target_rows]),
        ("dm-id".to_string(), dm_rows.clone()),
    ]);
    let report = eval_001078(
        &yaml,
        entries[0],
        &entries,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    let target_rows = ts_batch(&[(Some("A"), "PCLAS", None)]);
    let tables = HashMap::from([
        ("ts.xpt".to_string(), vec![target_rows]),
        ("dm-id".to_string(), dm_rows),
    ]);
    let report = eval_001078(
        &yaml,
        entries[0],
        &entries,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "missing_attribute"
    );
}

/// An ungrouped count is a table scalar broadcast into the row scan;
/// it neither changes nor is changed by the Group reporting fold.
#[test]
fn group_sensitivity_composes_with_an_ungrouped_count() {
    let yaml = rule(
        "[TSGRPID]",
        "  - id: $COUNT\n    operator: record_count\n",
        "  all:\n    - name: $COUNT\n      operator: equal_to\n      value: 3\n    - name: TSVAL\n      operator: empty\n",
        &["TSGRPID", "TSVAL", "$COUNT"],
        "Group",
    );
    let report = eval_ts(
        &yaml,
        &[ts_batch(&[
            (Some("A"), "P", None),
            (Some("A"), "P", Some("x")),
            (None, "P", None),
        ])],
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let groups = report.group_findings();
    assert_eq!(groups.len(), 2);
    assert_eq!(
        key(&groups[0]),
        vec![("TSGRPID", &OutputValue::Text("A".to_string()))]
    );
    assert_eq!(contributor_rows(&groups[0]), vec![0]);
    assert_eq!(key(&groups[1]), vec![("TSGRPID", &OutputValue::Null)]);
    assert_eq!(contributor_rows(&groups[1]), vec![2]);
    for group in groups {
        for contributor in group.contributors() {
            assert_eq!(
                finding_values(contributor),
                vec![
                    ("TSGRPID", contributor.values()[0].value()),
                    ("TSVAL", contributor.values()[1].value()),
                    ("$COUNT", &OutputValue::Int64(3)),
                ]
            );
        }
    }
}

/// An ungrouped `distinct` collection is likewise orthogonal to the
/// Group reporting fold. The typed set is both consumed by the row
/// membership leaf and projected beside the failing rows.
#[test]
fn group_sensitivity_composes_with_an_ungrouped_distinct() {
    let yaml = rule(
        "[TSGRPID]",
        "  - id: $SET\n    operator: distinct\n    name: TSPARMCD\n",
        "  all:\n    - name: TSVAL\n      operator: is_not_contained_by\n      value: $SET\n",
        &["TSVAL", "$SET"],
        "Group",
    );
    let report = eval_ts(
        &yaml,
        &[ts_batch(&[
            (Some("A"), "PCLAS", Some("x")),
            (Some("A"), "STYPE", Some("PCLAS")),
            (Some("B"), "PCLAS", Some("STYPE")),
            (Some("B"), "STYPE", Some("z")),
        ])],
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let groups = report.group_findings();
    assert_eq!(groups.len(), 2);
    assert_eq!(
        key(&groups[0]),
        vec![("TSGRPID", &OutputValue::Text("A".to_string()))]
    );
    assert_eq!(contributor_rows(&groups[0]), vec![0]);
    assert_eq!(
        key(&groups[1]),
        vec![("TSGRPID", &OutputValue::Text("B".to_string()))]
    );
    assert_eq!(contributor_rows(&groups[1]), vec![3]);
    for (group, cell) in groups.iter().zip(["x", "z"]) {
        let [value, set] = group.contributors()[0].values() else {
            panic!("expected the row value and typed set output")
        };
        assert_eq!(value.name(), "TSVAL");
        assert_eq!(value.value(), &OutputValue::Text(cell.to_string()));
        assert_eq!(set.name(), "$SET");
        let OutputValue::StringList(list) = set.value() else {
            panic!("expected a typed string list")
        };
        assert_eq!(list.values(), ["PCLAS", "STYPE"]);
    }
}

fn metadata_loader_must_not_run(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("a metadata projection must not load a table")
}

/// A metadata rule body is also outside the Group reporting fold, so
/// an inert `Grouping_Variables` declaration neither is rejected nor
/// changes the variable findings. This key deliberately does not exist
/// in the metadata projection: only Group sensitivity may require it.
#[test]
fn metadata_grouping_variables_are_inert() {
    const DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.DS" Name="DS">
        <ItemRef ItemOID="IT.DS.COLV" OrderNumber="1"/>
      </ItemGroupDef>
      <ItemDef OID="IT.DS.COLV" Name="COLV">
        <def:Origin Type="Collected"/>
      </ItemDef>
    </MetaDataVersion>
  </Study>
</ODM>
"#;
    let define = DefineMetadata::from_xml(DEFINE_XML, None, None, &Budget::default())
        .expect("the define fixture parses");
    let references = ReferenceData::new().with_define(std::sync::Arc::new(define));
    let metadata = HashMap::from([("name".to_string(), "DS".to_string())]);
    let schema = std::sync::Arc::new(
        Schema::new(vec![Field::new("COLV", DataType::Utf8, true)]).with_metadata(metadata),
    );
    let check = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: 'COLV'\n      value_is_literal: true\n";
    let mut shapes = Vec::new();
    for grouping in ["", "[TSGRPID]"] {
        let grouping_yaml = if grouping.is_empty() {
            String::new()
        } else {
            format!("Grouping_Variables: {grouping}\n")
        };
        let yaml = format!(
            "Core:\n  Id: TESTGROUPMETA\n  Version: \"1\"\n  Status: Draft\n\
             Description: a test rule\n\
             Executability: Fully Executable\n\
             Authorities:\n  - Organization: CDISC\n\
             Rule Type: Variable Metadata Check against Define XML\n\
             Sensitivity: Record\n\
             {grouping_yaml}\
             Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
             Outcome:\n  Message: collected\n  Output Variables: [variable_name, define_variable_is_collected]\n\
             Check:\n{check}"
        );
        let submission = evaluate_rule_on_submission_with_references(
            &yaml,
            &[DatasetEntry::new("ds.xpt").with_schema(&schema)],
            &references,
            &Budget::default(),
            metadata_loader_must_not_run,
        )
        .unwrap();
        let report = select(submission, "ds.xpt");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{grouping}: {:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        assert!(report.record_findings().is_empty());
        assert!(report.group_findings().is_empty());
        let variables = report.variable_findings();
        assert_eq!(variables.len(), 1);
        assert_eq!(variables[0].variable_name(), "COLV");
        let values = variables[0].values();
        assert_eq!(values.len(), 2);
        assert_eq!(values[0].name(), "variable_name");
        assert_eq!(values[0].value(), &OutputValue::Text("COLV".to_string()));
        assert_eq!(values[1].name(), "define_variable_is_collected");
        assert_eq!(values[1].value(), &OutputValue::Boolean(true));
        shapes.push((
            variables[0].variable_name().to_string(),
            values[0].name().to_string(),
            values[1].name().to_string(),
        ));
    }
    assert_eq!(shapes[0], shapes[1]);
}

/// A count-only tree has no row whose grouping key can define a
/// Group finding. That remains a valid-but-unimplemented reporting
/// shape; it is not an invalid definition and must not scan input.
#[test]
fn group_scalar_count_shape_is_valid_but_unsupported() {
    let yaml = rule(
        "[TSGRPID]",
        "  - id: $COUNT\n    operator: record_count\n",
        "  all:\n    - name: $COUNT\n      operator: equal_to\n      value: 1\n",
        &["$COUNT"],
        "Group",
    );
    let report = eval_ts(&yaml, &[ts_batch(&[(Some("A"), "P", None)])]);
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    let diagnostic = report
        .diagnostic()
        .expect("a runtime unsupported diagnostic");
    assert_eq!(diagnostic.code, "unsupported");
    assert_eq!(diagnostic.path, None);
}

#[test]
fn pass_skip_and_empty_carry_no_groups() {
    let yaml = rule(
        "[TSGRPID]",
        "",
        "  all:\n    - name: TSVAL\n      operator: empty\n",
        &[],
        "Group",
    );
    // All rows pass.
    let report = eval_ts(&yaml, &[ts_batch(&[(Some("A"), "P", Some("x"))])]);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.group_findings().is_empty());
    // A zero-row typed input skips with the empty group shape.
    let report = eval_ts(&yaml, &[RecordBatch::new_empty(ts_schema())]);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.group_findings().is_empty());
}

#[test]
fn result_budget_rejection_releases_reservations() {
    // The grouped report's key copies must fit the result limit.
    let yaml = rule(
        "[TSGRPID]",
        "",
        "  all:\n    - name: TSVAL\n      operator: empty\n",
        &["TSPARMCD", "TSVAL"],
        "Group",
    );
    let batches = ts_batch(&[
        (Some("GROUP-AAAAAAAAAAAAAAAAAAAAAAAAAAAA"), "P", None),
        (Some("GROUP-BBBBBBBBBBBBBBBBBBBBBBBBBBBB"), "P", None),
    ]);
    let budget = Budget::new(None, Some(256));
    let report = evaluate_yaml(
        &yaml,
        "ts",
        std::slice::from_ref(&batches),
        "TS",
        None,
        &budget,
    );
    assert_ne!(report.status(), ExecutionStatus::Succeeded);
    drop(report);
    assert_eq!(budget.usage().1, 0);
}

#[test]
fn code_built_group_rule_matches_yaml() {
    let batches = ts_batch(&[
        (Some("A"), "P", None),
        (Some("B"), "P", Some("x")),
        (Some("A"), "P", None),
    ]);
    let target = DatasetEntry::new("ts.xpt").with_domain("TS");
    let yaml = rule(
        "[TSGRPID]",
        "",
        "  all:\n    - name: TSVAL\n      operator: empty\n",
        &["TSPARMCD", "TSVAL"],
        "Group",
    );
    let yaml_report =
        core_rs::evaluate_rule_on_submission(&yaml, &[target], &Budget::default(), |_| {
            Ok::<_, String>(Some(vec![batches.clone()]))
        })
        .unwrap();
    let built = Rule::record_data(
        Plan::all([Plan::empty("TSVAL")]),
        "value mismatch",
        Sensitivity::Group,
    )
    .with_grouping_variables(vec!["TSGRPID".to_string()])
    .with_output_variables(vec!["TSPARMCD".to_string(), "TSVAL".to_string()])
    .evaluate_on_submission(&[target], &Budget::default(), |_| {
        Ok::<_, String>(Some(vec![batches.clone()]))
    })
    .unwrap();
    let yaml_groups = yaml_report.reports()[0].group_findings();
    let built_groups = built.reports()[0].group_findings();
    assert_eq!(yaml_groups.len(), built_groups.len());
    for (yaml, built) in yaml_groups.iter().zip(built_groups) {
        let yaml_key: Vec<(&str, &OutputValue)> =
            yaml.key().iter().map(|v| (v.name(), v.value())).collect();
        let built_key: Vec<(&str, &OutputValue)> =
            built.key().iter().map(|v| (v.name(), v.value())).collect();
        assert_eq!(yaml_key, built_key);
        assert_eq!(contributor_rows(yaml), contributor_rows(built));
    }
}

/// The verbatim CORE-900003 rule at `Sensitivity: Group`: two
/// filtered grouped `record_count`s and a same-target grouped
/// `distinct` feed a `does_not_contain` set leaf keyed by
/// `TSGRPID`. Group `A` has `HLTSUBJI`/`N` but no `TDIGRP` — every
/// `A` row fails and coalesces into one finding across the batch
/// split; `B` carries `TDIGRP` and `C`'s `HLTSUBJI` is not `N`, so
/// neither groups.
const TS_TDIGRP_CONDITIONAL_RULE: &str =
    include_str!("../fixtures/composed/ts_tdigrp_conditional.yaml");

fn ts_domain_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ts-id")
        .with_domain("TS")
        .with_class("TRIAL DESIGN")
}

fn map_loader<'a>(
    tables: &'a std::collections::HashMap<String, Vec<RecordBatch>>,
    calls: &'a std::cell::RefCell<Vec<String>>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + 'a {
    move |id| {
        calls.borrow_mut().push(id.to_string());
        Ok(tables.get(id).cloned())
    }
}

#[test]
fn grouped_distinct_set_membership() {
    // `A`'s rows split across the batches: global rows 0 and 3.
    let b0 = ts_batch(&[
        (Some("A"), "HLTSUBJI", Some("N")),
        (Some("B"), "HLTSUBJI", Some("N")),
        (Some("C"), "HLTSUBJI", Some("Y")),
    ]);
    let b1 = ts_batch(&[
        (Some("A"), "EXCL", Some("x")),
        (Some("B"), "TDIGRP", Some("G1")),
        (Some("C"), "EXCL", Some("y")),
    ]);
    let inventory = [ts_domain_entry()];
    let tables = std::collections::HashMap::from([("ts-id".to_string(), vec![b0, b1])]);
    let calls = std::cell::RefCell::new(Vec::new());
    let reports = core_rs::evaluate_rule_on_submission(
        TS_TDIGRP_CONDITIONAL_RULE,
        &inventory,
        &Budget::default(),
        map_loader(&tables, &calls),
    )
    .unwrap();
    let report = select(reports, "ts-id");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(report.record_findings().is_empty());
    let groups = report.group_findings();
    assert_eq!(groups.len(), 1);
    assert_eq!(
        key(&groups[0]),
        vec![("TSGRPID", &OutputValue::Text("A".to_string()))]
    );
    assert_eq!(contributor_rows(&groups[0]), vec![0, 3]);
    let contributors = groups[0].contributors();
    assert_eq!(
        (
            contributors[0].origin().batch_ordinal,
            contributors[0].origin().row_in_batch
        ),
        (0, 0)
    );
    assert_eq!(
        (
            contributors[1].origin().batch_ordinal,
            contributors[1].origin().row_in_batch
        ),
        (1, 0)
    );
    // Both contributors project the declared outputs in order —
    // `A`'s group counts repeat on each row.
    let first: Vec<(&str, &OutputValue)> = contributors[0]
        .values()
        .iter()
        .map(|v| (v.name(), v.value()))
        .collect();
    assert_eq!(
        first,
        vec![
            ("TSGRPID", &OutputValue::Text("A".to_string())),
            ("TSVAL", &OutputValue::Text("N".to_string())),
            ("$HLTSUBJI_N", &OutputValue::Int64(1)),
            ("$TSPARMCD_TDIGRP", &OutputValue::Int64(0)),
        ]
    );
    let second: Vec<(&str, &OutputValue)> = contributors[1]
        .values()
        .iter()
        .map(|v| (v.name(), v.value()))
        .collect();
    assert_eq!(
        second,
        vec![
            ("TSGRPID", &OutputValue::Text("A".to_string())),
            ("TSVAL", &OutputValue::Text("x".to_string())),
            ("$HLTSUBJI_N", &OutputValue::Int64(1)),
            ("$TSPARMCD_TDIGRP", &OutputValue::Int64(0)),
        ]
    );
}

/// The code-built counterpart: the same two grouped counts, the
/// same-target grouped `distinct`, and the `does_not_contain` leaf
/// produce the same group finding.
#[test]
fn code_built_grouped_distinct() {
    let built = Rule::record_data(
        Plan::all([
            Plan::greater_than_or_equal_to(
                core_rs::Column::Name("$HLTSUBJI_N".to_string()),
                scalar_int64(Some(1)),
            ),
            Plan::does_not_contain_grouped_operation("$TS_TSPARMCD_VALUES", "TDIGRP"),
        ]),
        "FDA Conditionally Desired TSPARMCD = 'TDIGRP' is missing in the TS dataset when \
         TSPARMCD = 'HLTSUBJI' and TSVAL = 'N'.",
        Sensitivity::Group,
    )
    .with_id("CORE-900003")
    .with_operations(vec![
        core_rs::RuleOperation::record_count(
            "$HLTSUBJI_N",
            None,
            Some(vec!["TSGRPID".to_string()]),
        )
        .with_filter(vec![
            ("TSPARMCD".to_string(), "HLTSUBJI".to_string()),
            ("TSVAL".to_string(), "N".to_string()),
        ]),
        core_rs::RuleOperation::record_count(
            "$TSPARMCD_TDIGRP",
            None,
            Some(vec!["TSGRPID".to_string()]),
        )
        .with_filter(vec![("TSPARMCD".to_string(), "TDIGRP".to_string())]),
        core_rs::RuleOperation::distinct(
            "$TS_TSPARMCD_VALUES",
            "TSPARMCD",
            Some(vec!["TSGRPID".to_string()]),
        )
        .with_domain("TS"),
    ])
    .with_output_variables(vec![
        "TSGRPID".to_string(),
        "TSVAL".to_string(),
        "$HLTSUBJI_N".to_string(),
        "$TSPARMCD_TDIGRP".to_string(),
    ])
    .with_scope(
        core_rs::Scope::default()
            .with_classes_include(vec!["TRIAL DESIGN".to_string()])
            .with_domains_include(vec!["TS".to_string()]),
    )
    .with_grouping_variables(vec!["TSGRPID".to_string()]);

    let inventory = [ts_domain_entry()];
    let tables = std::collections::HashMap::from([(
        "ts-id".to_string(),
        vec![
            ts_batch(&[
                (Some("A"), "HLTSUBJI", Some("N")),
                (Some("B"), "HLTSUBJI", Some("N")),
                (Some("C"), "HLTSUBJI", Some("Y")),
            ]),
            ts_batch(&[
                (Some("A"), "EXCL", Some("x")),
                (Some("B"), "TDIGRP", Some("G1")),
                (Some("C"), "EXCL", Some("y")),
            ]),
        ],
    )]);
    let calls = std::cell::RefCell::new(Vec::new());
    let yaml_report = select(
        core_rs::evaluate_rule_on_submission(
            TS_TDIGRP_CONDITIONAL_RULE,
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ts-id",
    );
    let built_report = select(
        built
            .evaluate_on_submission(&inventory, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "ts-id",
    );
    assert_eq!(
        built_report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        built_report.diagnostic()
    );
    assert_eq!(yaml_report.outcome(), built_report.outcome());
    let shape = |report: &core_rs::RuleReport| -> Vec<(String, Vec<usize>)> {
        report
            .group_findings()
            .iter()
            .map(|finding| {
                let key = match finding.key()[0].value() {
                    OutputValue::Text(text) => text.clone(),
                    other => panic!("expected a text key, got {other:?}"),
                };
                (key, contributor_rows(finding))
            })
            .collect()
    };
    assert_eq!(shape(&yaml_report), vec![("A".to_string(), vec![0, 3])]);
    assert_eq!(shape(&yaml_report), shape(&built_report));
}

// ---------------------------------------------------------------------------
// CORE-900002: the joined grouped count — `Sensitivity: Group` beside a
// Basic `Match Datasets` and one grouped `record_count` whose `group`
// repeats the join keys
// ---------------------------------------------------------------------------

/// The pinned CORE-900002 rule (FB0609, verbatim): scoped `EVENTS`/`AE`
/// target, Basic `DM` match on `USUBJID`, one grouped `record_count`
/// (`domain: AE`, `filter: {AEOUT: FATAL, AESDTH: Y}`, `group:
/// [USUBJID]`), Grouping_Variables `[USUBJID]`, and the `DTHFL == 'Y'
/// && $ae_fatal_death_count == 0` violation check.
const DEATH_FLAG_AE_CONSISTENCY_RULE: &str =
    include_str!("../fixtures/composed/death_flag_ae_consistency.yaml");

/// The AE target — `EVENTS` keeps the verbatim scope.
fn ae_match_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ae-id")
        .with_domain("AE")
        .with_class("EVENTS")
}

/// The DM match source — out of scope, reached by match name only.
fn dm_match_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("dm-id")
        .with_name("DM")
        .with_domain("DM")
        .with_class("SPECIAL PURPOSE")
}

/// An out-of-scope entry whose loader must never run.
fn ts_excluded_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ts-id")
        .with_domain("TS")
        .with_class("TRIAL DESIGN")
}

fn ae_match_schema() -> std::sync::Arc<arrow_schema::Schema> {
    schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("AEOUT", DataType::Utf8, true),
        ("AESDTH", DataType::Utf8, true),
    ])
}

fn dm_match_schema() -> std::sync::Arc<arrow_schema::Schema> {
    schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DTHFL", DataType::Utf8, true),
    ])
}

/// `(USUBJID, AEOUT, AESDTH)` rows.
fn ae_match_batch(rows: &[(&str, &str, &str)]) -> RecordBatch {
    batch(
        ae_match_schema(),
        vec![
            (
                "USUBJID",
                utf8(&rows.iter().map(|row| Some(row.0)).collect::<Vec<_>>()),
            ),
            (
                "AEOUT",
                utf8(&rows.iter().map(|row| Some(row.1)).collect::<Vec<_>>()),
            ),
            (
                "AESDTH",
                utf8(&rows.iter().map(|row| Some(row.2)).collect::<Vec<_>>()),
            ),
        ],
    )
}

fn ae_match_table_from_rows(rows: &[(&str, &str, &str)]) -> Vec<RecordBatch> {
    vec![ae_match_batch(rows)]
}

/// `(USUBJID, DTHFL)` rows.
fn dm_match_table(rows: &[(&str, &str)]) -> Vec<RecordBatch> {
    table(
        dm_match_schema(),
        vec![
            (
                "USUBJID",
                utf8(&rows.iter().map(|row| Some(row.0)).collect::<Vec<_>>()),
            ),
            (
                "DTHFL",
                utf8(&rows.iter().map(|row| Some(row.1)).collect::<Vec<_>>()),
            ),
        ],
    )
}

/// The CORE-900002 scenario: `A` qualifies (FATAL/Y), `B` has two AE
/// rows across batches that all fail the count filter, `C` exists on
/// DM only, and `D` qualifies but flags `DTHFL = 'N'`.
fn ae_match_table() -> Vec<RecordBatch> {
    vec![
        ae_match_batch(&[("A", "FATAL", "Y"), ("B", "LIVING", "N")]),
        ae_match_batch(&[("B", "FATAL", "N"), ("D", "FATAL", "Y")]),
    ]
}

fn eval_001078<'a>(
    yaml: &str,
    selected: DatasetEntry<'_>,
    entries: &'a [DatasetEntry<'a>],
    tables: &'a HashMap<String, Vec<RecordBatch>>,
    calls: &'a RefCell<Vec<String>>,
) -> TestReport {
    TestReport::Selected(select(
        evaluate_rule_on_submission(yaml, entries, &Budget::default(), map_loader(tables, calls))
            .unwrap(),
        selected.id(),
    ))
}

/// `(left global_row, right dataset, right global_row)` triples of a
/// group finding's contributors.
fn contributor_origins(finding: &core_rs::GroupFinding) -> Vec<(usize, &str, usize)> {
    finding
        .contributors()
        .iter()
        .map(|finding| {
            let (id, origin) = finding
                .matched_origin()
                .expect("a joined count contributor keeps its matched origin");
            (finding.origin().global_row, id, origin.global_row)
        })
        .collect()
}

#[test]
fn verbatim_joined_grouped_count() {
    let inventory = [ae_match_entry(), dm_match_entry(), ts_excluded_entry()];
    let mut tables = HashMap::new();
    tables.insert("ae-id".to_string(), ae_match_table());
    tables.insert(
        "dm-id".to_string(),
        dm_match_table(&[("A", "Y"), ("B", "Y"), ("C", "Y"), ("D", "N")]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval_001078(
        DEATH_FLAG_AE_CONSISTENCY_RULE,
        ae_match_entry(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.matched_dataset_id(), Some("dm-id"));
    // Only the left and match tables loaded — the out-of-scope entry
    // never touched the loader.
    let mut loads = calls.borrow().clone();
    loads.sort();
    assert_eq!(loads, vec!["ae-id".to_string(), "dm-id".to_string()]);

    // `A` passes (count 1), `C` never fabricated a group, and `D`
    // passes on `DTHFL = 'N'` — only `B` groups, coalescing its two
    // failing AE rows from separate batches.
    let groups = report.group_findings();
    assert_eq!(groups.len(), 1);
    let group = &groups[0];
    assert_eq!(
        key(group),
        vec![("USUBJID", &OutputValue::Text("B".to_string()))]
    );
    assert_eq!(
        contributor_origins(group),
        vec![(1, "dm-id", 1), (2, "dm-id", 1)]
    );
    // Declared output order — the projected `$id` count before the
    // matched `DTHFL` column.
    for contributor in group.contributors() {
        assert_eq!(
            finding_values(contributor),
            vec![
                ("$ae_fatal_death_count", &OutputValue::Int64(0)),
                ("DTHFL", &OutputValue::Text("Y".to_string())),
            ]
        );
    }
}

/// The declared `(name, value)` output pairs of one record finding.
fn finding_values(finding: &core_rs::RecordFinding) -> Vec<(&str, &OutputValue)> {
    finding
        .values()
        .iter()
        .map(|value| (value.name(), value.value()))
        .collect()
}

/// The code-built CORE-900002 — a lone grouped `record_count_by`
//  whose `group` repeats the Basic match keys — reports the same
/// grouped findings.
#[test]
fn code_built_parity() {
    let built = Rule::record_data(
        Plan::all([
            Plan::equal_to(Column::Name("DTHFL".to_string()), scalar_utf8(Some("Y"))),
            Plan::equal_to(
                Column::Name("$ae_fatal_death_count".to_string()),
                scalar_int64(Some(0)),
            ),
        ]),
        "DTHFL in DM dataset is 'Y' but a record is missing in AE dataset",
        Sensitivity::Group,
    )
    .with_grouping_variables(vec!["USUBJID".to_string()])
    .with_basic_match(BasicMatch::new(
        "DM",
        vec![("USUBJID".to_string(), "USUBJID".to_string())],
        JoinType::Inner,
    ))
    .with_operations(vec![
        RuleOperation::record_count(
            "$ae_fatal_death_count",
            Some("AEOUT".to_string()),
            Some(vec!["USUBJID".to_string()]),
        )
        .with_domain("AE")
        .with_filter(vec![
            ("AEOUT".to_string(), "FATAL".to_string()),
            ("AESDTH".to_string(), "Y".to_string()),
        ]),
    ])
    .with_output_variables(vec![
        "$ae_fatal_death_count".to_string(),
        "DTHFL".to_string(),
    ])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["EVENTS".to_string()])
            .with_domains_include(vec!["AE".to_string()]),
    );

    let inventory = [ae_match_entry(), dm_match_entry()];
    let mut tables = HashMap::new();
    tables.insert("ae-id".to_string(), ae_match_table());
    tables.insert(
        "dm-id".to_string(),
        dm_match_table(&[("A", "Y"), ("B", "Y"), ("C", "Y"), ("D", "N")]),
    );
    let calls = RefCell::new(Vec::new());
    let built_report = select(
        built
            .evaluate_on_submission(&inventory, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "ae-id",
    );
    let yaml_report = eval_001078(
        DEATH_FLAG_AE_CONSISTENCY_RULE,
        ae_match_entry(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(built_report.status(), yaml_report.status());
    assert_eq!(built_report.outcome(), yaml_report.outcome());
    let shape = |report: &core_rs::RuleReport| -> Vec<(String, Vec<usize>)> {
        report
            .group_findings()
            .iter()
            .map(|finding| {
                let key = match finding.key()[0].value() {
                    OutputValue::Text(text) => text.clone(),
                    other => panic!("expected a text key, got {other:?}"),
                };
                (key, contributor_rows(finding))
            })
            .collect()
    };
    assert_eq!(shape(&built_report), shape(&yaml_report));
}

/// `(STUDYID, USUBJID, AEOUT, AESDTH)` AE rows used when the match
/// key deliberately differs from the grouped count key.
fn ae_study_table(rows: &[(&str, &str, &str, &str)]) -> Vec<RecordBatch> {
    table(
        schema(&[
            ("STUDYID", DataType::Utf8, true),
            ("USUBJID", DataType::Utf8, true),
            ("AEOUT", DataType::Utf8, true),
            ("AESDTH", DataType::Utf8, true),
        ]),
        vec![
            (
                "STUDYID",
                utf8(&rows.iter().map(|row| Some(row.0)).collect::<Vec<_>>()),
            ),
            (
                "USUBJID",
                utf8(&rows.iter().map(|row| Some(row.1)).collect::<Vec<_>>()),
            ),
            (
                "AEOUT",
                utf8(&rows.iter().map(|row| Some(row.2)).collect::<Vec<_>>()),
            ),
            (
                "AESDTH",
                utf8(&rows.iter().map(|row| Some(row.3)).collect::<Vec<_>>()),
            ),
        ],
    )
}

fn dm_study_table(rows: &[(&str, &str)]) -> Vec<RecordBatch> {
    table(
        schema(&[
            ("STUDYID", DataType::Utf8, true),
            ("DTHFL", DataType::Utf8, true),
        ]),
        vec![
            (
                "STUDYID",
                utf8(&rows.iter().map(|row| Some(row.0)).collect::<Vec<_>>()),
            ),
            (
                "DTHFL",
                utf8(&rows.iter().map(|row| Some(row.1)).collect::<Vec<_>>()),
            ),
        ],
    )
}

fn grouped_count_rule(grouping: &str, match_key: &str, operations: &str) -> String {
    rule(
        grouping,
        operations,
        "  all:\n    - name: $C\n      operator: equal_to\n      value: 0\n",
        &["$C", "DTHFL"],
        "Group",
    )
    .replace(
        "Check:",
        &format!("Match Datasets:\n  - Name: DM\n    Keys: [{match_key}]\nCheck:"),
    )
}

const FILTERED_GROUP_COUNT: &str = "  - id: $C\n    operator: record_count\n    domain: AE\n    filter:\n      AEOUT: FATAL\n      AESDTH: Y\n    group: [USUBJID]\n";

/// Match keys and the operation's `group` are independent inputs.
/// Here the join follows `STUDYID` while the count follows `USUBJID`:
/// subject `B` fails once through study `S1` and once through `S2`,
/// then coalesces into one `USUBJID = B` report group.
#[test]
fn joined_grouped_count_allows_independent_match_keys() {
    let yaml = grouped_count_rule("[USUBJID]", "STUDYID", FILTERED_GROUP_COUNT);
    let entries = [ae_match_entry(), dm_match_entry()];
    let tables = HashMap::from([
        (
            "ae-id".to_string(),
            ae_study_table(&[
                ("S1", "A", "FATAL", "Y"),
                ("S1", "B", "OTHER", "N"),
                ("S2", "B", "FATAL", "N"),
                ("S2", "C", "FATAL", "Y"),
            ]),
        ),
        (
            "dm-id".to_string(),
            dm_study_table(&[("S1", "Y"), ("S2", "N")]),
        ),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = eval_001078(&yaml, ae_match_entry(), &entries, &tables, &calls);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let mut loads = calls.borrow().clone();
    loads.sort();
    assert_eq!(loads, vec!["ae-id".to_string(), "dm-id".to_string()]);

    let groups = report.group_findings();
    assert_eq!(groups.len(), 1);
    assert_eq!(
        key(&groups[0]),
        vec![("USUBJID", &OutputValue::Text("B".to_string()))]
    );
    assert_eq!(
        contributor_origins(&groups[0]),
        vec![(1, "dm-id", 0), (2, "dm-id", 1)]
    );
    let contributors = groups[0].contributors();
    assert_eq!(
        finding_values(&contributors[0]),
        vec![
            ("$C", &OutputValue::Int64(0)),
            ("DTHFL", &OutputValue::Text("Y".to_string())),
        ]
    );
    assert_eq!(
        finding_values(&contributors[1]),
        vec![
            ("$C", &OutputValue::Int64(0)),
            ("DTHFL", &OutputValue::Text("N".to_string())),
        ]
    );
}

/// `Grouping_Variables` are a reporting fold, not a hidden constraint
/// on the operation keys. The count still follows `USUBJID`; the two
/// failing rows report under their independent `AEOUT` values.
#[test]
fn joined_grouped_count_allows_independent_reporting_keys() {
    let yaml = grouped_count_rule("[AEOUT]", "USUBJID", FILTERED_GROUP_COUNT);
    let entries = [ae_match_entry(), dm_match_entry()];
    let tables = HashMap::from([
        (
            "ae-id".to_string(),
            ae_match_table_from_rows(&[
                ("A", "FATAL", "Y"),
                ("B", "FATAL", "N"),
                ("B", "OTHER", "N"),
                ("C", "FATAL", "Y"),
            ]),
        ),
        (
            "dm-id".to_string(),
            dm_match_table(&[("A", "Y"), ("B", "Y"), ("C", "Y")]),
        ),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = eval_001078(&yaml, ae_match_entry(), &entries, &tables, &calls);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let groups = report.group_findings();
    assert_eq!(groups.len(), 2);
    assert_eq!(
        key(&groups[0]),
        vec![("AEOUT", &OutputValue::Text("FATAL".to_string()))]
    );
    assert_eq!(contributor_origins(&groups[0]), vec![(1, "dm-id", 1)]);
    assert_eq!(
        key(&groups[1]),
        vec![("AEOUT", &OutputValue::Text("OTHER".to_string()))]
    );
    assert_eq!(contributor_origins(&groups[1]), vec![(2, "dm-id", 1)]);
    for group in groups {
        assert_eq!(
            finding_values(&group.contributors()[0]),
            vec![
                ("$C", &OutputValue::Int64(0)),
                ("DTHFL", &OutputValue::Text("Y".to_string())),
            ]
        );
    }
    let mut loads = calls.borrow().clone();
    loads.sort();
    assert_eq!(loads, vec!["ae-id".to_string(), "dm-id".to_string()]);
}

/// A second, independent table scalar is evaluated and projected
/// beside the joined grouped count. It is neither a shape violation
/// nor silently dropped.
#[test]
fn joined_grouped_count_composes_with_an_ungrouped_count() {
    let operations = format!(
        "{FILTERED_GROUP_COUNT}  - id: $TOTAL\n    operator: record_count\n    domain: AE\n"
    );
    let yaml = grouped_count_rule("[USUBJID]", "USUBJID", &operations).replace(
        "    - name: $C\n      operator: equal_to\n      value: 0\n",
        "    - name: $C\n      operator: equal_to\n      value: 0\n    - name: $TOTAL\n      operator: equal_to\n      value: 3\n",
    );
    let yaml = yaml.replace(
        "  Output Variables: [$C, DTHFL]\n",
        "  Output Variables: [$C, $TOTAL, DTHFL]\n",
    );
    let entries = [ae_match_entry(), dm_match_entry()];
    let tables = HashMap::from([
        (
            "ae-id".to_string(),
            ae_match_table_from_rows(&[
                ("A", "FATAL", "Y"),
                ("B", "OTHER", "N"),
                ("B", "FATAL", "N"),
            ]),
        ),
        (
            "dm-id".to_string(),
            dm_match_table(&[("A", "Y"), ("B", "Y")]),
        ),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = eval_001078(&yaml, ae_match_entry(), &entries, &tables, &calls);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let groups = report.group_findings();
    assert_eq!(groups.len(), 1);
    assert_eq!(
        key(&groups[0]),
        vec![("USUBJID", &OutputValue::Text("B".to_string()))]
    );
    assert_eq!(
        contributor_origins(&groups[0]),
        vec![(1, "dm-id", 1), (2, "dm-id", 1)]
    );
    for contributor in groups[0].contributors() {
        assert_eq!(
            finding_values(contributor),
            vec![
                ("$C", &OutputValue::Int64(0)),
                ("$TOTAL", &OutputValue::Int64(3)),
                ("DTHFL", &OutputValue::Text("Y".to_string())),
            ]
        );
    }
    let mut loads = calls.borrow().clone();
    loads.sort();
    assert_eq!(loads, vec!["ae-id".to_string(), "dm-id".to_string()]);
}

/// A Basic join's `Grouping_Variables` live in the joined row space,
/// not only in the target table: an unqualified key absent from the
/// left resolves through the matched right table.
#[test]
fn joined_grouping_key_resolves_through_the_right_table() {
    let yaml = rule(
        "[LKEY, RKEY]",
        "",
        "  all:\n    - name: LVAL\n      operator: not_equal_to\n      value: RVAL\n",
        &["LKEY", "RKEY"],
        "Group",
    )
    .replace(
        "Check:",
        "Match Datasets:\n  - Name: PP\n    Keys: [ID]\nCheck:",
    );
    let left_entry = DatasetEntry::new("pc-id")
        .with_name("PC")
        .with_domain("PC")
        .with_class("FINDINGS");
    let right_entry = DatasetEntry::new("pp-id").with_name("PP").with_domain("PP");
    let entries = [left_entry.clone(), right_entry];
    let left_schema = schema(&[
        ("ID", DataType::Utf8, true),
        ("LKEY", DataType::Utf8, true),
        ("LVAL", DataType::Utf8, true),
    ]);
    let right_schema = schema(&[
        ("ID", DataType::Utf8, true),
        ("RKEY", DataType::Utf8, true),
        ("RVAL", DataType::Utf8, true),
    ]);
    let tables = HashMap::from([
        (
            "pc-id".to_string(),
            vec![batch(
                left_schema,
                vec![
                    ("ID", utf8(&[Some("A")])),
                    ("LKEY", utf8(&[Some("left-key")])),
                    ("LVAL", utf8(&[Some("bad")])),
                ],
            )],
        ),
        (
            "pp-id".to_string(),
            vec![batch(
                right_schema,
                vec![
                    ("ID", utf8(&[Some("A")])),
                    ("RKEY", utf8(&[Some("right-key")])),
                    ("RVAL", utf8(&[Some("good")])),
                ],
            )],
        ),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &entries,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "pc-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    let groups = report.group_findings();
    assert_eq!(groups.len(), 1);
    assert_eq!(
        key(&groups[0]),
        vec![
            ("LKEY", &OutputValue::Text("left-key".to_string())),
            ("RKEY", &OutputValue::Text("right-key".to_string())),
        ]
    );
    assert_eq!(contributor_origins(&groups[0]), vec![(0, "pp-id", 0)]);
}

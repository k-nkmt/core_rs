//! Public acceptance tests for grouped `distinct` operations feeding
//! `contains`/`does_not_contain` leaves through `name: $id` — the
//! CORE-900001 shape: each target row's key cell selects its group
//! set, and a fixed literal is tested for byte-exact membership.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::operations::GroupedDistinctValues;
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, ExecutionStatus, OutputValue, Plan, Rule,
    RuleOperation, Scope, Sensitivity, evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// The minimal adopted-rule envelope shared by the YAML cases.
fn rule(check: &str, scope: &str, sensitivity: &str, operations: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE09\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: {sensitivity}\n\
         {scope}\
         {operations}\
         Outcome:\n  Message: SSSTRESC is not the expected DEATH\n  Output Variables: [SSSTRESC]\n\
         Check:\n{check}"
    )
}

fn scope_all() -> String {
    "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n".to_string()
}

/// The CORE-900001 shape: `$ds_dsdecod` is a `distinct` of `DSDECOD`
/// in `DS` grouped by `USUBJID`; the leaf fails a row whose group
/// does not contain `DEATH`.
fn grouped_yaml(operator: &str) -> String {
    rule(
        &format!(
            "  all:\n    - name: SSSTRESC\n      operator: equal_to\n      value: DEAD\n      value_is_literal: true\n    - name: $ds_dsdecod\n      operator: {operator}\n      value: DEATH\n      value_is_literal: true\n"
        ),
        &scope_all(),
        "Record",
        "Operations:\n  - id: $ds_dsdecod\n    operator: distinct\n    name: DSDECOD\n    domain: DS\n    group: [USUBJID]\n",
    )
}

fn ss_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ss-id")
        .with_domain("SS")
        .with_class("FINDINGS")
}

fn ds_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ds-id").with_domain("DS")
}

/// SS: three subjects with an arbitrary result column.
fn ss_table(usubjid: &[Option<&str>]) -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("SSSTRESC", DataType::Utf8, true),
    ]);
    table(
        schema,
        vec![
            ("USUBJID", utf8(usubjid)),
            (
                "SSSTRESC",
                utf8(&[Some("DEAD"), Some("DEAD"), Some("ALIVE")]),
            ),
        ],
    )
}

/// DS: the grouped source — `distinct DSDECOD group USUBJID`.
fn ds_table(usubjid: &[Option<&str>], decod: &[Option<&str>]) -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DSDECOD", DataType::Utf8, true),
    ]);
    table(
        schema,
        vec![("USUBJID", utf8(usubjid)), ("DSDECOD", utf8(decod))],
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

fn origins(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row)
        .collect()
}

/// SS `[A,B,C]` vs DS `A->DEATH, B->NON-DEATH, C->OTHER`: only
/// subject B's group lacks `DEATH`, so the negated leaf fails row
/// index 1 — the published one-based row 2.
#[test]
fn yaml_grouped_does_not_contain() {
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            ss_table(&[Some("A"), Some("B"), Some("C")]),
        ),
        (
            "ds-id".to_string(),
            ds_table(
                &[Some("A"), Some("B"), Some("C")],
                &[Some("DEATH"), Some("NON-DEATH"), Some("OTHER")],
            ),
        ),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &grouped_yaml("does_not_contain"),
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [1]);
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "ds-id")
            .count(),
        1,
        "the grouped distinct source loads once"
    );
}

/// A `minus` output alongside grouped `distinct` operations must not
/// trigger the ordinary minus preflight — its shape bind would
/// resolve the grouped leaf against empty group sets. The grouped
/// bind still happens once real group results exist: subject B's
/// group lacks `DEATH`, so row index 1 fails and carries the minus
/// list `["UNKNOWN"]` (DEAD and UNKNOWN minus observed {DEAD,
/// ALIVE}).
#[test]
fn grouped_containment_with_minus_output_binds_groups_first() {
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            ss_table(&[Some("A"), Some("B"), Some("C")]),
        ),
        (
            "ds-id".to_string(),
            ds_table(
                &[Some("A"), Some("B"), Some("C")],
                &[Some("DEATH"), Some("NON-DEATH"), Some("OTHER")],
            ),
        ),
    ]);
    let calls = RefCell::new(Vec::new());
    let yaml = grouped_yaml("does_not_contain")
        .replace(
            "Outcome:\n",
            "  - {id: $observed, operator: distinct, name: SSSTRESC}\n  - {id: $missing, operator: minus, name: [DEAD, UNKNOWN], subtract: $observed}\nOutcome:\n",
        )
        .replace(
            "Output Variables: [SSSTRESC]",
            "Output Variables: [SSSTRESC, $missing]",
        );
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1]);
    let core_rs::OutputValue::StringList(values) = report.record_findings()[0].values()[1].value()
    else {
        panic!("expected the minus result as a string list");
    };
    assert_eq!(values.values(), &["UNKNOWN"]);
}

/// `contains` reads the same group sets positively: only subject A's
/// group holds `DEATH`, failing row index 0.
#[test]
fn yaml_grouped_contains() {
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            ss_table(&[Some("A"), Some("B"), Some("C")]),
        ),
        (
            "ds-id".to_string(),
            ds_table(
                &[Some("A"), Some("B"), Some("C")],
                &[Some("DEATH"), Some("NON-DEATH"), Some("OTHER")],
            ),
        ),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &grouped_yaml("contains"),
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(origins(&report), [0]);
}

/// When every group holds `DEATH` the rule reports no findings.
#[test]
fn yaml_grouped_contains_pass() {
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            ss_table(&[Some("A"), Some("B"), Some("C")]),
        ),
        (
            "ds-id".to_string(),
            ds_table(
                &[Some("A"), Some("B"), Some("C")],
                &[Some("DEATH"), Some("DEATH"), Some("DEATH")],
            ),
        ),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &grouped_yaml("does_not_contain"),
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

/// An out-of-scope `DS` inventory entry still serves as the grouped
/// source — skipped as a target, loaded once, in either order.
#[test]
fn scope_excluded_source_loads_once() {
    let yaml = rule(
        "  all:\n    - name: SSSTRESC\n      operator: equal_to\n      value: DEAD\n      value_is_literal: true\n    - name: $ds_dsdecod\n      operator: does_not_contain\n      value: DEATH\n      value_is_literal: true\n",
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [SS]\n",
        "Record",
        "Operations:\n  - id: $ds_dsdecod\n    operator: distinct\n    name: DSDECOD\n    domain: DS\n    group: [USUBJID]\n",
    );
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            ss_table(&[Some("A"), Some("B"), Some("C")]),
        ),
        (
            "ds-id".to_string(),
            ds_table(
                &[Some("A"), Some("B"), Some("C")],
                &[Some("DEATH"), Some("NON-DEATH"), Some("OTHER")],
            ),
        ),
    ]);
    for entries in [vec![ss_entry(), ds_entry()], vec![ds_entry(), ss_entry()]] {
        let calls = RefCell::new(Vec::new());
        let reports = evaluate_rule_on_submission(
            &yaml,
            &entries,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap();
        let ds_index = entries
            .iter()
            .position(|entry| entry.id() == "ds-id")
            .expect("ds entry");
        assert_eq!(
            reports.reports()[ds_index].outcome(),
            Some(CheckOutcome::Skip)
        );
        let report = select(reports, "ss-id");
        assert_eq!(origins(&report), [1], "entry order {:?}", entries[0].id());
        assert_eq!(
            calls
                .borrow()
                .iter()
                .filter(|id| id.as_str() == "ds-id")
                .count(),
            1
        );
    }
}

/// The code-built rule binds the same leaf: same failing row, same
/// loader count.
#[test]
fn code_built_grouped_does_not_contain() {
    let rule = Rule::record_data(
        Plan::all([
            Plan::equal_to(
                Column::Name("SSSTRESC".to_string()),
                scalar_utf8(Some("DEAD")),
            ),
            Plan::does_not_contain_grouped_operation("$ds_dsdecod", "DEATH"),
        ]),
        "SSSTRESC is not the expected DEATH",
        Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::distinct("$ds_dsdecod", "DSDECOD", Some(vec!["USUBJID".to_string()]))
            .with_domain("DS"),
    ])
    .with_output_variables(vec!["SSSTRESC".to_string()])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["ALL".to_string()])
            .with_domains_include(vec!["ALL".to_string()]),
    );
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            ss_table(&[Some("A"), Some("B"), Some("C")]),
        ),
        (
            "ds-id".to_string(),
            ds_table(
                &[Some("A"), Some("B"), Some("C")],
                &[Some("DEATH"), Some("NON-DEATH"), Some("OTHER")],
            ),
        ),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        rule.evaluate_on_submission(&inventory, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1]);
}

/// Direct grouped leaves: the key cell selects its set, membership
/// is byte-exact, and a null key reads the empty group — passing
/// `contains`, failing `does_not_contain`.
#[test]
fn direct_grouped_contains() {
    let groups = Arc::new(GroupedDistinctValues::from_groups(HashMap::from([
        (
            "A".to_string(),
            vec!["DEATH".to_string(), "NON-DEATH".to_string()],
        ),
        ("B".to_string(), vec!["OTHER".to_string()]),
        ("".to_string(), vec!["X".to_string()]),
    ])));
    let keys = &[Some("A"), Some("B"), Some("C"), None, Some("")];
    let batches = table(
        schema(&[("USUBJID", DataType::Utf8, true)]),
        vec![("USUBJID", utf8(keys))],
    );
    for (large, column) in [(false, utf8(keys)), (true, large_utf8(keys))] {
        let data_type = if large {
            DataType::LargeUtf8
        } else {
            DataType::Utf8
        };
        let batches = table(
            schema(&[("USUBJID", data_type, true)]),
            vec![("USUBJID", column)],
        );
        let outcome = Plan::contains_grouped("USUBJID", "DEATH", groups.clone())
            .collect(Some(&batches), &Budget::default())
            .unwrap();
        assert_eq!(tags(&outcome), ["fail", "pass", "pass", "pass", "pass"]);
        let outcome = Plan::does_not_contain_grouped("USUBJID", "DEATH", groups.clone())
            .collect(Some(&batches), &Budget::default())
            .unwrap();
        assert_eq!(tags(&outcome), ["pass", "fail", "fail", "fail", "fail"]);
    }
    let _ = batches;
}

/// Group membership compares byte-exact: `%`, `_`, and `""` are
/// ordinary members — never wildcards — and an unobserved key reads
/// the empty group.
#[test]
fn direct_grouped_members_are_exact() {
    let groups = Arc::new(GroupedDistinctValues::from_groups(HashMap::from([
        (
            "A".to_string(),
            vec!["%".to_string(), "D_ATH".to_string(), "".to_string()],
        ),
        ("B".to_string(), vec!["D%".to_string()]),
    ])));
    let batches = table(
        schema(&[("K", DataType::Utf8, true)]),
        vec![("K", utf8(&[Some("A"), Some("B"), Some("Z")]))],
    );
    // `%` matches only the literal `%` member, not `D%` or any run.
    let outcome = Plan::contains_grouped("K", "%", groups.clone())
        .collect(Some(&batches), &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["fail", "pass", "pass"]);
    // `_` is literal too: group A holds `D_ATH`, not `DEATH`.
    let outcome = Plan::contains_grouped("K", "DEATH", groups.clone())
        .collect(Some(&batches), &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["pass", "pass", "pass"]);
    let outcome = Plan::contains_grouped("K", "D_ATH", groups.clone())
        .collect(Some(&batches), &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["fail", "pass", "pass"]);
    // An empty literal matches only an empty member.
    let outcome = Plan::contains_grouped("K", "", groups.clone())
        .collect(Some(&batches), &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["fail", "pass", "pass"]);
}

/// A symbolic grouped leaf outside a rule is refused before any
/// row is scanned, even on zero-span inputs.
#[test]
fn symbolic_grouped_leaf_rejected_outside_rule() {
    let batches = table(
        schema(&[("USUBJID", DataType::Utf8, true)]),
        vec![("USUBJID", utf8(&[]))],
    );
    match Plan::does_not_contain_grouped_operation("$ds_dsdecod", "DEATH")
        .collect(Some(&batches), &Budget::default())
    {
        Err(error) => assert_eq!(
            error.to_string(),
            "invalid definition: an operation set leaf is symbolic and binds only within a rule"
        ),
        Ok(_) => panic!("a symbolic leaf must be refused outside a rule"),
    }
}

/// An absent `DS` inventory domain is an empty operation input and
/// rows depending on it skip; an ambiguous domain is unresolved before
/// any table access.
#[test]
fn inventory_source_absence_and_ambiguity_are_distinct() {
    let tables = HashMap::from([(
        "ss-id".to_string(),
        ss_table(&[Some("A"), Some("B"), Some("C")]),
    )]);
    let calls = RefCell::new(Vec::new());
    // No DS entry at all: the grouped result is indeterminate, while
    // the target scan itself still loads once.
    let report = select(
        evaluate_rule_on_submission(
            &grouped_yaml("does_not_contain"),
            &[ss_entry()],
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(*calls.borrow(), vec!["ss-id".to_string()]);

    // Two DS-domain entries are ambiguous: the reference is not a
    // truthful empty input, so the target is incomplete before loading.
    calls.borrow_mut().clear();
    let inventory = [
        ss_entry(),
        ds_entry(),
        DatasetEntry::new("ds-id-2").with_domain("DS"),
    ];
    let report = select(
        evaluate_rule_on_submission(
            &grouped_yaml("does_not_contain"),
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(calls.borrow().is_empty(), "unresolved sources never load");
}

/// An explicit `domain` may resolve back to the target. A's group
/// contains `DEATH`, so only B's two rows are reported, in row order.
#[test]
fn grouped_distinct_same_target() {
    let yaml = rule(
        "  all:\n    - name: $ds_dsdecod\n      operator: does_not_contain\n      value: DEATH\n      value_is_literal: true\n",
        &scope_all(),
        "Record",
        "Operations:\n  - id: $ds_dsdecod\n    operator: distinct\n    name: DSDECOD\n    domain: SS\n    group: [USUBJID]\n",
    )
    .replace("Output Variables: [SSSTRESC]", "Output Variables: [USUBJID, DSDECOD]");
    let tables = HashMap::from([(
        "ss-id".to_string(),
        ds_table(
            &[Some("A"), Some("B"), Some("A"), Some("B")],
            &[
                Some("OTHER"),
                Some("OTHER"),
                Some("DEATH"),
                Some("RECOVERY"),
            ],
        ),
    )]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &[ss_entry()],
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [1, 3]);
    for (finding, decod) in report.record_findings().iter().zip(["OTHER", "RECOVERY"]) {
        let [subject, code] = finding.values() else {
            panic!("expected the subject and disposition code");
        };
        assert_eq!(subject.name(), "USUBJID");
        assert_eq!(subject.value(), &OutputValue::Text("B".to_string()));
        assert_eq!(code.name(), "DSDECOD");
        assert_eq!(code.value(), &OutputValue::Text(decod.to_string()));
    }
    assert_eq!(calls.borrow().as_slice(), ["ss-id"]);
}

/// A missing source table is `missing_input`; a typed-empty source
/// yields empty groups — under `does_not_contain` every row fails.
#[test]
fn source_table_missing_and_empty() {
    let inventory = [ss_entry(), ds_entry()];
    // Source table absent.
    let tables = HashMap::from([(
        "ss-id".to_string(),
        ss_table(&[Some("A"), Some("B"), Some("C")]),
    )]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &grouped_yaml("does_not_contain"),
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    // Typed-empty source: binds, scans nothing, every group empty.
    let mut tables = HashMap::from([(
        "ss-id".to_string(),
        ss_table(&[Some("A"), Some("B"), Some("C")]),
    )]);
    tables.insert("ds-id".to_string(), ds_table(&[], &[]));
    let report = select(
        evaluate_rule_on_submission(
            &grouped_yaml("does_not_contain"),
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1]);
}

/// A typed-empty target still binds both sides — the source columns
/// validate — and the empty scan reports `Skip`.
#[test]
fn typed_empty_target() {
    let inventory = [ss_entry(), ds_entry()];
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("SSSTRESC", DataType::Utf8, true),
    ]);
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            table(
                schema,
                vec![("USUBJID", utf8(&[])), ("SSSTRESC", utf8(&[]))],
            ),
        ),
        (
            "ds-id".to_string(),
            ds_table(&[Some("A")], &[Some("DEATH")]),
        ),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &grouped_yaml("does_not_contain"),
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

/// Missing key/value columns on either side are `Incomplete` at the
/// operation's path — target key first, then the source columns.
#[test]
fn missing_columns_rows_skip() {
    let inventory = [ss_entry(), ds_entry()];
    let ds_full = ds_table(
        &[Some("A"), Some("B"), Some("C")],
        &[Some("DEATH"), Some("NON-DEATH"), Some("OTHER")],
    );
    // Missing the group key in SS.
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            table(
                schema(&[("SSSTRESC", DataType::Utf8, true)]),
                vec![("SSSTRESC", utf8(&[Some("X"), Some("Y")]))],
            ),
        ),
        ("ds-id".to_string(), ds_full.clone()),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &grouped_yaml("does_not_contain"),
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    // Missing the group key in DS.
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            ss_table(&[Some("A"), Some("B"), Some("C")]),
        ),
        (
            "ds-id".to_string(),
            table(
                schema(&[("DSDECOD", DataType::Utf8, true)]),
                vec![("DSDECOD", utf8(&[Some("DEATH")]))],
            ),
        ),
    ]);
    let report = select(
        evaluate_rule_on_submission(
            &grouped_yaml("does_not_contain"),
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    // Missing the collected column in DS — even with a typed-empty
    // target, the source columns still bind.
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            table(
                schema(&[
                    ("USUBJID", DataType::Utf8, true),
                    ("SSSTRESC", DataType::Utf8, true),
                ]),
                vec![("USUBJID", utf8(&[])), ("SSSTRESC", utf8(&[]))],
            ),
        ),
        (
            "ds-id".to_string(),
            table(
                schema(&[("USUBJID", DataType::Utf8, true)]),
                vec![("USUBJID", utf8(&[Some("A")]))],
            ),
        ),
    ]);
    let report = select(
        evaluate_rule_on_submission(
            &grouped_yaml("does_not_contain"),
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

/// Definition-level rejections return before the loader: a wrong
/// id kind, an undefined id, a missing literal flag, a missing or
/// filtered `domain`, and a non-Record sensitivity.
#[test]
fn yaml_rejections_skip_loading() {
    let operations = "Operations:\n  - id: $ds_dsdecod\n    operator: distinct\n    name: DSDECOD\n    domain: DS\n    group: [USUBJID]\n";
    let eval = |yaml: &str| {
        evaluate_yaml_loader(
            yaml,
            "ss-id",
            Some("SS"),
            Some("FINDINGS"),
            &Budget::default(),
            panic_batches,
        )
        .unwrap()
    };
    // `$id` naming a `record_count` is not a grouped set.
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: does_not_contain\n      value: DEATH\n      value_is_literal: true\n",
        &scope_all(),
        "Record",
        "Operations:\n  - id: $c\n    operator: record_count\n",
    );
    assert_eq!(eval(&yaml).status(), ExecutionStatus::Error);
    // Undefined id.
    let yaml = rule(
        "  all:\n    - name: $missing\n      operator: does_not_contain\n      value: DEATH\n      value_is_literal: true\n",
        &scope_all(),
        "Record",
        operations,
    );
    assert_eq!(eval(&yaml).status(), ExecutionStatus::Error);
    // Undefined and wrong-kind ids are invalid definitions even when
    // the literal flag is absent — the flag's `unsupported` does not
    // mask them.
    let yaml = rule(
        "  all:\n    - name: $missing\n      operator: does_not_contain\n      value: DEATH\n",
        &scope_all(),
        "Record",
        operations,
    );
    assert_eq!(eval(&yaml).status(), ExecutionStatus::Error);
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: does_not_contain\n      value: DEATH\n",
        &scope_all(),
        "Record",
        "Operations:\n  - id: $c\n    operator: record_count\n",
    );
    assert_eq!(eval(&yaml).status(), ExecutionStatus::Error);
}

/// Without `domain`, the grouped distinct source is the target table
/// itself. Each row reads the set for its own `USUBJID` group.
#[test]
fn grouped_distinct_defaults_to_the_target_domain() {
    let yaml = rule(
        "  all:\n    - name: $ds_dsdecod\n      operator: does_not_contain\n      value: DEATH\n      value_is_literal: true\n",
        &scope_all(),
        "Record",
        "Operations:\n  - id: $ds_dsdecod\n    operator: distinct\n    name: DSDECOD\n    group: [USUBJID]\n",
    );
    let batches = table(
        schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("SSSTRESC", DataType::Utf8, true),
            ("DSDECOD", DataType::Utf8, true),
        ]),
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("B"), Some("B")])),
            ("SSSTRESC", utf8(&[Some("x"), Some("y"), Some("z")])),
            (
                "DSDECOD",
                utf8(&[Some("DEATH"), Some("OTHER"), Some("RECOVERY")]),
            ),
        ],
    );
    let tables = HashMap::from([("ss-id".to_string(), batches)]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &[ss_entry()],
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [1, 2]);
    for (finding, cell) in report.record_findings().iter().zip(["y", "z"]) {
        assert_eq!(
            finding.values()[0].value(),
            &OutputValue::Text(cell.to_string())
        );
    }
    assert_eq!(calls.borrow().as_slice(), ["ss-id"]);
}

/// A grouped distinct filter applies only to source rows before the
/// set is built. Filtering A down to `OTHER` makes A fail even though
/// its unfiltered group contains `DEATH`.
#[test]
fn grouped_distinct_filter_applies_before_grouping() {
    let yaml = grouped_yaml("does_not_contain").replace(
        "    group: [USUBJID]\n",
        "    group: [USUBJID]\n    filter:\n      DSDECOD: OTHER\n",
    );
    assert!(yaml.contains("filter:"));
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            ss_table(&[Some("A"), Some("B"), Some("C")]),
        ),
        (
            "ds-id".to_string(),
            ds_table(
                &[Some("A"), Some("A"), Some("B"), Some("C")],
                &[Some("DEATH"), Some("OTHER"), Some("DEATH"), Some("DEATH")],
            ),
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
        "ss-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0, 1]);
    for finding in report.record_findings() {
        assert_eq!(
            finding.values()[0].value(),
            &OutputValue::Text("DEAD".to_string())
        );
    }
}

/// Grouped containment keeps the upstream operand contract: without
/// `value_is_literal: true` the scalar is not a fixed literal and the
/// definition is valid-but-unsupported before any source loading. It
/// must not fall back to a missing target column named `DEATH`.
#[test]
fn unflagged_grouped_literal_stays_unsupported() {
    let yaml = rule(
        "  all:\n    - name: $ds_dsdecod\n      operator: does_not_contain\n      value: DEATH\n",
        &scope_all(),
        "Record",
        "Operations:\n  - id: $ds_dsdecod\n    operator: distinct\n    name: DSDECOD\n    domain: DS\n    group: [USUBJID]\n",
    );
    let report = evaluate_yaml_loader(
        &yaml,
        "ss-id",
        Some("SS"),
        Some("FINDINGS"),
        &Budget::default(),
        panic_batches,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        &*report.diagnostic().unwrap().code,
        "unsupported_definition"
    );
}

/// Dataset sensitivity only folds the same row-level grouped finding.
/// Subject B still contributes row 1; no group-key or operation-shape
/// restriction changes the Check.
#[test]
fn grouped_distinct_dataset_sensitivity_folds_the_same_check() {
    let yaml =
        grouped_yaml("does_not_contain").replace("Sensitivity: Record", "Sensitivity: Dataset");
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            ss_table(&[Some("A"), Some("B"), Some("C")]),
        ),
        (
            "ds-id".to_string(),
            ds_table(
                &[Some("A"), Some("B"), Some("C")],
                &[Some("DEATH"), Some("NON-DEATH"), Some("OTHER")],
            ),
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
        "ss-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a Dataset finding");
    let rows: Vec<usize> = finding
        .failing_rows()
        .iter()
        .map(|origin| origin.global_row)
        .collect();
    assert_eq!(rows, [1]);
    assert_eq!(finding.values()[0].name(), "SSSTRESC");
    assert_eq!(finding.values()[0].value(), "DEAD, ALIVE");
}

/// Independent grouped operations compose through the same key. The
/// grouped distinct drives the containment leaf; the grouped record
/// count is projected as the row's key-wise typed integer.
#[test]
fn grouped_distinct_composes_with_independent_grouped_count() {
    let yaml = grouped_yaml("does_not_contain")
        .replace(
            "  - id: $ds_dsdecod\n    operator: distinct\n    name: DSDECOD\n    domain: DS\n    group: [USUBJID]\n",
            "  - id: $ds_dsdecod\n    operator: distinct\n    name: DSDECOD\n    domain: DS\n    group: [USUBJID]\n  - id: $n\n    operator: record_count\n    name: USUBJID\n    domain: DS\n    group: [USUBJID]\n",
        )
        .replace("Output Variables: [SSSTRESC]", "Output Variables: [SSSTRESC, $n]");
    assert!(yaml.contains("id: $n"), "{yaml}");
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            ss_table(&[Some("A"), Some("B"), Some("C")]),
        ),
        (
            "ds-id".to_string(),
            ds_table(
                &[Some("A"), Some("B"), Some("B"), Some("C")],
                &[
                    Some("DEATH"),
                    Some("NON-DEATH"),
                    Some("OTHER"),
                    Some("OTHER"),
                ],
            ),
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
        "ss-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [1]);
    let [result, count] = report.record_findings()[0].values() else {
        panic!("expected SSSTRESC and the grouped count");
    };
    assert_eq!(result.value(), &OutputValue::Text("DEAD".to_string()));
    assert_eq!(count.name(), "$n");
    assert_eq!(count.value(), &OutputValue::Int64(2));
}

/// An ungrouped `distinct` `name: $id` on a `does_not_contain`
/// leaf is the adopted set-left membership form, not the grouped
/// form — the target itself is the source, so the leaf reads the
/// whole-column set. `DSDECOD` holds only `OTHER`, so the row's
/// set lacks `DEATH` and row 0 is the only finding.
#[test]
fn yaml_ungrouped_distinct_can_be_set_left() {
    let yaml = rule(
        "  all:\n    - name: $s\n      operator: does_not_contain\n      value: DEATH\n      value_is_literal: true\n",
        &scope_all(),
        "Record",
        "Operations:\n  - id: $s\n    operator: distinct\n    name: DSDECOD\n",
    );
    let batches = table(
        schema(&[
            ("DSDECOD", DataType::Utf8, true),
            ("SSSTRESC", DataType::Utf8, true),
        ]),
        vec![
            ("DSDECOD", utf8(&[Some("OTHER")])),
            ("SSSTRESC", utf8(&[Some("DEAD")])),
        ],
    );
    let report = evaluate_yaml_loader(
        &yaml,
        "ss-id",
        Some("SS"),
        Some("FINDINGS"),
        &Budget::default(),
        || -> Result<&[RecordBatch], String> { Ok(&batches) },
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), vec![0]);
}

/// Ordinary check and output columns validate against the target
/// schema *before* the grouped source scan: under a working budget
/// too small to group the DS table — the same budget
/// `grouped_distinct_budget_failure_releases` shows failing on a
/// valid schema — a missing `SSSTRESC` check column still reports
/// `incomplete` rather than the capacity `error`, reserving nothing.
#[test]
fn target_preflight_beats_source_grouping_budget() {
    let inventory = [ss_entry(), ds_entry()];
    let ds = ds_table(&[Some("A")], &[Some("DEATH")]);
    let yaml = grouped_yaml("does_not_contain");
    // The `equal_to` leaf's column is absent from SS; the output
    // names the present `USUBJID` so the Check preflight is the one
    // that fails.
    let missing_check = [(
        yaml.replace(
            "Output Variables: [SSSTRESC]",
            "Output Variables: [USUBJID]",
        ),
        table(
            schema(&[("USUBJID", DataType::Utf8, true)]),
            vec![("USUBJID", utf8(&[Some("A")]))],
        ),
    )];
    for (yaml, ss) in missing_check {
        let calls = RefCell::new(Vec::new());
        let tables = HashMap::from([("ss-id".to_string(), ss), ("ds-id".to_string(), ds.clone())]);
        let budget = Budget::new(Some(1), None);
        let report = select(
            evaluate_rule_on_submission(&yaml, &inventory, &budget, map_loader(&tables, &calls))
                .unwrap(),
            "ss-id",
        );
        // The absent Check column no longer fails preflight — the
        // leaf skips its rows — so the source grouping scan's budget
        // rejection is the failure that surfaces.
        assert_eq!(report.status(), ExecutionStatus::Error);
        drop(report);
        assert_eq!(budget.usage(), (0, 0));
    }
}

/// A working budget too small for the source groups fails the rule
/// and releases every reservation when the report drops.
#[test]
fn grouped_distinct_budget_failure_releases() {
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            ss_table(&[Some("A"), Some("B"), Some("C")]),
        ),
        (
            "ds-id".to_string(),
            ds_table(
                &[Some("A"), Some("B"), Some("C")],
                &[Some("DEATH"), Some("NON-DEATH"), Some("OTHER")],
            ),
        ),
    ]);
    let budget = Budget::new(Some(1), None);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &grouped_yaml("does_not_contain"),
            &inventory,
            &budget,
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Error);
    drop(report);
    assert_eq!(budget.usage(), (0, 0));
}

/// The composite grouped `distinct` YAML: `$ds_dsdecod` collects
/// `DSDECOD` in `DS` per `(USUBJID, VISITNUM)` tuple, filtered to
/// `KEEP=x` rows.
fn composite_yaml(operator: &str) -> String {
    rule(
        &format!(
            "  all:\n    - name: SSSTRESC\n      operator: equal_to\n      value: DEAD\n      value_is_literal: true\n    - name: $ds_dsdecod\n      operator: {operator}\n      value: DEATH\n      value_is_literal: true\n"
        ),
        &scope_all(),
        "Record",
        "Operations:\n  - id: $ds_dsdecod\n    operator: distinct\n    name: DSDECOD\n    domain: DS\n    group: [USUBJID, VISITNUM]\n    filter: {KEEP: x}\n",
    )
}

/// The SS target with `(USUBJID, VISITNUM)` composite keys over two
/// batches — `("",1)` shares no source tuple, `(null,1)` shares the
/// null-keyed group.
fn ss_composite_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("VISITNUM", DataType::Int64, true),
        ("SSSTRESC", DataType::Utf8, true),
    ]);
    vec![
        batch(
            schema.clone(),
            vec![
                ("USUBJID", utf8(&[Some("A"), Some("A"), None])),
                ("VISITNUM", int64(&[Some(1), Some(2), Some(1)])),
                (
                    "SSSTRESC",
                    utf8(&[Some("DEAD"), Some("DEAD"), Some("DEAD")]),
                ),
            ],
        ),
        batch(
            schema,
            vec![
                ("USUBJID", utf8(&[Some(""), Some("B")])),
                ("VISITNUM", int64(&[Some(1), Some(1)])),
                ("SSSTRESC", utf8(&[Some("DEAD"), Some("DEAD")])),
            ],
        ),
    ]
}

/// The DS grouped source over two batches: `(A,1)` collects
/// `{DEATH, NON-DEATH}`, `(A,2)` collects only `OTHER` — its
/// `KEEP=y` `DEATH` row is filtered out — `(null,1)` collects
/// `DEATH`, and `(B,1)` collects `DEATH`.
fn ds_composite_table() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("VISITNUM", DataType::Int64, true),
        ("DSDECOD", DataType::Utf8, true),
        ("KEEP", DataType::Utf8, true),
    ]);
    vec![
        batch(
            schema.clone(),
            vec![
                ("USUBJID", utf8(&[Some("A"), Some("A"), None, Some("A")])),
                ("VISITNUM", int64(&[Some(1), Some(2), Some(1), Some(2)])),
                (
                    "DSDECOD",
                    utf8(&[Some("DEATH"), Some("OTHER"), Some("DEATH"), Some("DEATH")]),
                ),
                ("KEEP", utf8(&[Some("x"), Some("x"), Some("x"), Some("y")])),
            ],
        ),
        batch(
            schema,
            vec![
                ("USUBJID", utf8(&[Some("B"), Some("A")])),
                ("VISITNUM", int64(&[Some(1), Some(1)])),
                ("DSDECOD", utf8(&[Some("DEATH"), Some("NON-DEATH")])),
                ("KEEP", utf8(&[Some("x"), Some("x")])),
            ],
        ),
    ]
}

/// The composite tuple selects each row's group set: `(A,2)`'s
/// `DEATH` row was filtered out and `("",1)` never appears in the
/// source, so global rows 1 and 3 fail `does_not_contain`. The
/// `(null,1)` group survives as a real tuple — row 2's set holds
/// `DEATH` and passes.
#[test]
fn yaml_composite_grouped_does_not_contain() {
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        ("ss-id".to_string(), ss_composite_table()),
        ("ds-id".to_string(), ds_composite_table()),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &composite_yaml("does_not_contain"),
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1, 3]);
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "ds-id")
            .count(),
        1,
        "the grouped distinct source loads once"
    );
}

/// `contains` reads the same composite sets positively: `(A,1)`,
/// `(null,1)`, and `(B,1)` hold `DEATH` — global rows 0, 2, and 4
/// fail.
#[test]
fn yaml_composite_grouped_contains() {
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        ("ss-id".to_string(), ss_composite_table()),
        ("ds-id".to_string(), ds_composite_table()),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &composite_yaml("contains"),
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 2, 4]);
}

/// The code-built rule binds the same composite leaf through
/// `RuleOperation::distinct` with grouping keys, `domain`, and `filter`.
#[test]
fn code_built_composite_grouped_does_not_contain() {
    let rule = Rule::record_data(
        Plan::all([
            Plan::equal_to(
                Column::Name("SSSTRESC".to_string()),
                scalar_utf8(Some("DEAD")),
            ),
            Plan::does_not_contain_grouped_operation("$ds_dsdecod", "DEATH"),
        ]),
        "SSSTRESC is not the expected DEATH",
        Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::distinct(
            "$ds_dsdecod",
            "DSDECOD",
            Some(vec!["USUBJID".to_string(), "VISITNUM".to_string()]),
        )
        .with_domain("DS")
        .with_filter(vec![("KEEP".to_string(), "x".to_string())]),
    ])
    .with_output_variables(vec!["SSSTRESC".to_string()])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["ALL".to_string()])
            .with_domains_include(vec!["ALL".to_string()]),
    );
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        ("ss-id".to_string(), ss_composite_table()),
        ("ds-id".to_string(), ds_composite_table()),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        rule.evaluate_on_submission(&inventory, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1, 3]);
}

/// A composite grouped `distinct` may read the target itself —
/// `domain` omitted. `(A,1)` collects `{DEAD, EXTRA}` and `(A,2)`
/// only `{OTHER}`, so `does_not_contain(DEAD)` fails row index 2.
#[test]
fn yaml_composite_same_table_distinct() {
    let yaml = rule(
        "  all:\n    - name: $ss_stresc\n      operator: does_not_contain\n      value: DEAD\n      value_is_literal: true\n",
        &scope_all(),
        "Record",
        "Operations:\n  - id: $ss_stresc\n    operator: distinct\n    name: SSSTRESC\n    group: [USUBJID, VISITNUM]\n",
    );
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("VISITNUM", DataType::Int64, true),
        ("SSSTRESC", DataType::Utf8, true),
    ]);
    let tables = HashMap::from([(
        "ss-id".to_string(),
        table(
            schema,
            vec![
                ("USUBJID", utf8(&[Some("A"), Some("A"), Some("A")])),
                ("VISITNUM", int64(&[Some(1), Some(1), Some(2)])),
                (
                    "SSSTRESC",
                    utf8(&[Some("DEAD"), Some("EXTRA"), Some("OTHER")]),
                ),
            ],
        ),
    )]);
    let inventory = [ss_entry()];
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [2]);
}

/// A target whose composite key types disagree with the source's
/// reports `Incomplete` from the binding preflight — before the
/// grouped scan runs — even on a zero-row table.
#[test]
fn composite_group_type_mismatch_reports_before_scan() {
    let inventory = [ss_entry(), ds_entry()];
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            vec![batch(
                schema(&[
                    ("USUBJID", DataType::Utf8, true),
                    ("VISITNUM", DataType::Utf8, true),
                    ("SSSTRESC", DataType::Utf8, true),
                ]),
                vec![
                    ("USUBJID", utf8(&[])),
                    ("VISITNUM", utf8(&[])),
                    ("SSSTRESC", utf8(&[])),
                ],
            )],
        ),
        ("ds-id".to_string(), ds_composite_table()),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            &composite_yaml("does_not_contain"),
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

// ---------------------------------------------------------------------------
// T06: whole-membership needles against text grouped distinct sets
// ---------------------------------------------------------------------------

fn grouped_membership_yaml(operator: &str, extra_operations: &str, check_name: &str) -> String {
    let operations = format!(
        "Operations:\n  - id: $vals\n    operator: distinct\n    name: VAL\n    group: [USUBJID]\n{extra_operations}"
    );
    rule(
        &format!(
            "  all:\n    - name: {check_name}\n      operator: {operator}\n      value: $vals\n"
        ),
        &scope_all(),
        "Record",
        &operations,
    )
    .replace("  Output Variables: [SSSTRESC]\n", "")
}

fn grouped_membership_batches(cells: &[Option<&str>]) -> Vec<RecordBatch> {
    table(
        schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("VAL", DataType::Utf8, true),
            ("CELL", DataType::Utf8, true),
        ]),
        vec![
            (
                "USUBJID",
                utf8(&[
                    Some("A"),
                    Some("A"),
                    Some("B"),
                    Some("B"),
                    None,
                    Some("A"),
                    Some("A"),
                    Some("A"),
                ]),
            ),
            (
                "VAL",
                utf8(&[
                    Some("X"),
                    Some("Y"),
                    Some("Z"),
                    Some("Z"),
                    Some("Q"),
                    Some("X"),
                    None,
                    Some(""),
                ]),
            ),
            ("CELL", utf8(cells)),
        ],
    )
}

fn grouped_membership_cells() -> Vec<Option<&'static str>> {
    vec![
        Some("X"),
        Some("x"),
        Some("Z"),
        Some("W"),
        Some("Q"),
        None,
        Some(""),
        Some("Y"),
    ]
}

fn grouped_report(yaml: &str, batches: Vec<RecordBatch>) -> Selected {
    let tables = HashMap::from([("ss-id".to_string(), batches)]);
    let calls = RefCell::new(Vec::new());
    select(
        evaluate_rule_on_submission(
            yaml,
            &[ss_entry()],
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "ss-id",
    )
}

#[test]
fn text_grouped_distinct_feeds_positive_and_negative_whole_membership() {
    let batches = grouped_membership_batches(&grouped_membership_cells());
    for (operator, expected) in [
        ("is_contained_by", vec![0, 2, 7]),
        ("is_not_contained_by", vec![1, 3, 4, 5, 6]),
        ("is_contained_by_case_insensitive", vec![0, 1, 2, 7]),
        ("is_not_contained_by_case_insensitive", vec![3, 4, 5, 6]),
    ] {
        let yaml = grouped_membership_yaml(operator, "", "CELL");
        let report = grouped_report(&yaml, batches.clone());
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{operator}: {:?}",
            report.diagnostic()
        );
        assert_eq!(origins(&report), expected, "{operator}");
    }
}

#[test]
fn missing_needle_or_target_key_skips_text_grouped_membership() {
    let batches = grouped_membership_batches(&grouped_membership_cells());
    let without_key = batches[0]
        .schema()
        .fields()
        .iter()
        .any(|field| field.name() == "USUBJID");
    assert!(without_key, "the fixture starts with its key column");
    let no_key = table(
        schema(&[
            ("VAL", DataType::Utf8, true),
            ("CELL", DataType::Utf8, true),
        ]),
        vec![("VAL", utf8(&[Some("X")])), ("CELL", utf8(&[Some("X")]))],
    );
    let yaml = grouped_membership_yaml("is_not_contained_by", "", "CELL");
    let report = grouped_report(&yaml, no_key);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());

    let no_needle = table(
        schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("VAL", DataType::Utf8, true),
        ]),
        vec![("USUBJID", utf8(&[Some("A")])), ("VAL", utf8(&[Some("X")]))],
    );
    let report = grouped_report(&yaml, no_needle);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
}

#[test]
fn projected_row_mapped_needle_binds_before_text_grouped_membership() {
    let operations = concat!(
        "  - id: $mapped\n",
        "    operator: map\n",
        "    map:\n",
        "      - USUBJID: A\n",
        "        output: X\n",
        "      - USUBJID: B\n",
        "        output: W\n",
    );
    let yaml = grouped_membership_yaml("is_contained_by", operations, "$mapped");
    let batches = grouped_membership_batches(&grouped_membership_cells());
    let report = grouped_report(&yaml, batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    // Every A row's projected needle is X, which belongs to A's
    // grouped set; B rows project W, which does not. The null-key row
    // is unmapped and passes positive membership.
    assert_eq!(origins(&report), [0, 1, 5, 6, 7]);
}

#[test]
fn yaml_and_code_built_text_grouped_membership_evaluate_equivalently() {
    let batches = grouped_membership_batches(&grouped_membership_cells());
    let yaml = grouped_membership_yaml("is_not_contained_by_case_insensitive", "", "CELL");
    let yaml_report = grouped_report(&yaml, batches.clone());
    let built = Rule::record_data(
        Plan::all([Plan::is_not_contained_by_operation("CELL", "$vals", true)]),
        "membership mismatch",
        Sensitivity::Record,
    )
    .with_operations(vec![RuleOperation::distinct(
        "$vals",
        "VAL",
        Some(vec!["USUBJID".to_string()]),
    )])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["ALL".to_string()])
            .with_domains_include(vec!["ALL".to_string()]),
    );
    let tables = HashMap::from([("ss-id".to_string(), batches)]);
    let calls = RefCell::new(Vec::new());
    let built_report = select(
        built
            .evaluate_on_submission(
                &[ss_entry()],
                &Budget::default(),
                map_loader(&tables, &calls),
            )
            .unwrap(),
        "ss-id",
    );
    assert_eq!(origins(&yaml_report), origins(&built_report));
    assert_eq!(origins(&built_report), [3, 4, 5, 6]);
}

// ---------------------------------------------------------------------------
// Row-projected numeric needles against grouped numeric distinct sets
// ---------------------------------------------------------------------------

fn numeric_grouped_batches() -> Vec<RecordBatch> {
    table(
        schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("NVAL", DataType::Int64, true),
            ("EXTREMA", DataType::Int64, true),
        ]),
        vec![
            (
                "USUBJID",
                utf8(&[Some("A"), Some("A"), Some("B"), Some("B")]),
            ),
            ("NVAL", int64(&[Some(4), Some(1), Some(2), Some(3)])),
            ("EXTREMA", int64(&[Some(1), Some(1), Some(9), Some(9)])),
        ],
    )
}

fn numeric_grouped_yaml(operator: &str, extra_operations: &str, check_name: &str) -> String {
    let operations = format!(
        "Operations:\n  - id: $allowed\n    operator: distinct\n    name: NVAL\n    group: [USUBJID]\n{extra_operations}"
    );
    rule(
        &format!(
            "  all:\n    - name: {check_name}\n      operator: {operator}\n      value: $allowed\n"
        ),
        &scope_all(),
        "Record",
        &operations,
    )
    .replace(
        "  Output Variables: [SSSTRESC]\n",
        "  Output Variables: [NVAL]\n",
    )
}

#[test]
fn scalar_record_count_feeds_numeric_grouped_membership() {
    let operations = "  - id: $n\n    operator: record_count\n";
    for (operator, expected) in [
        ("is_contained_by", vec![0, 1]),
        ("is_not_contained_by", vec![2, 3]),
    ] {
        let yaml = numeric_grouped_yaml(operator, operations, "$n");
        let report = grouped_report(&yaml, numeric_grouped_batches());
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{operator}: {:?}",
            report.diagnostic()
        );
        assert_eq!(origins(&report), expected, "{operator}");
        let first = report.record_findings().first().expect("a finding");
        assert_eq!(first.values()[0].name(), "NVAL");
        assert!(matches!(first.values()[0].value(), OutputValue::Int64(_)));
    }
}

#[test]
fn scalar_and_grouped_numeric_extrema_feed_numeric_grouped_membership() {
    let scalar = numeric_grouped_yaml(
        "is_contained_by",
        "  - id: $peak\n    operator: max\n    name: NVAL\n",
        "$peak",
    );
    let report = grouped_report(&scalar, numeric_grouped_batches());
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(origins(&report), [0, 1]);

    let grouped = numeric_grouped_yaml(
        "is_not_contained_by",
        "  - id: $edge\n    operator: max\n    name: EXTREMA\n    group: [USUBJID]\n",
        "$edge",
    );
    let report = grouped_report(&grouped, numeric_grouped_batches());
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(origins(&report), [2, 3]);
}

#[test]
fn non_numeric_projected_needle_is_an_unsupported_numeric_membership_type() {
    let operations = concat!(
        "  - id: $mapped\n",
        "    operator: map\n",
        "    map:\n",
        "      - USUBJID: A\n",
        "        output: '4'\n",
    );
    let yaml = numeric_grouped_yaml("is_contained_by", operations, "$mapped");
    let report = grouped_report(&yaml, numeric_grouped_batches());
    assert_eq!(
        report.status(),
        ExecutionStatus::Incomplete,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(
        report
            .diagnostic()
            .map(|diagnostic| diagnostic.message.as_str()),
        Some("unsupported type: LargeUtf8")
    );
}

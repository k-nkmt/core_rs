//! List operations inside a rule: `minus`/`intersect` over literal
//! lists and earlier operation results, `study_domains`,
//! `get_column_order_from_dataset`, and `get_countries` source ops,
//! the set-left `contains`/`does_not_contain` leaves that read those
//! results, and the `$id` `non_empty`/`empty` presence leaves that
//! turn a `Dataset` Check into a list-scalar evaluation.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, DatasetScalarValue, ExecutionStatus, ListOperand,
    OutputValue, Plan, Rule, RuleOperation, Sensitivity, StringOperand,
    evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

// ---------------------------------------------------------------------------
// YAML builders
// ---------------------------------------------------------------------------

const SCOPE_ALL: &str = "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n";

/// A complete `Record Data` rule; `check` and `operations` are raw
/// YAML fragments.
fn rule_with_ops(sensitivity: &str, check: &str, operations: &str, outputs: &str) -> String {
    rule_with_scope(sensitivity, SCOPE_ALL, check, operations, outputs)
}

fn rule_with_scope(
    sensitivity: &str,
    scope: &str,
    check: &str,
    operations: &str,
    outputs: &str,
) -> String {
    format!(
        "Core:\n  Id: TESTRULE-LIST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: {sensitivity}\n\
         {scope}\
         Outcome:\n  Message: list rule\n  Output Variables:\n{outputs}\
         Check:\n{check}\
         Operations:\n{operations}"
    )
}

/// The CORE-900001 shape: `distinct` twice over TSPARMCD — once
/// filtered to `TSVAL = ""` — a `minus` of the wanted list against
/// everything collected, and an `intersect` of the empty-valued
/// params against wanted. The Check is two `$id` `non_empty` leaves.
fn wanted_rule() -> String {
    rule_with_ops(
        "Dataset",
        PRESENCE_CHECK,
        concat!(
            "  - id: $collected\n    name: TSPARMCD\n    operator: distinct\n",
            "  - id: $missing\n    name:\n      - B\n      - C\n      - A\n      - D\n    operator: minus\n    subtract: $collected\n",
            "  - id: $empty_vals\n    name: TSPARMCD\n    operator: distinct\n    filter:\n      TSVAL: \"\"\n",
            "  - id: $empty\n    name: $empty_vals\n    operator: intersect\n    subtract:\n      - B\n      - C\n      - A\n      - D\n",
        ),
        "    - $missing\n    - $empty\n",
    )
}

const PRESENCE_CHECK: &str = "  any:\n    - name: $missing\n      operator: non_empty\n    - name: $empty\n      operator: non_empty\n";

fn ts_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("TSPARMCD", DataType::Utf8, true),
        ("TSVAL", DataType::Utf8, true),
    ])
}

fn ts_batch(parmcd: &[Option<&str>], tsval: &[Option<&str>]) -> RecordBatch {
    batch(
        ts_schema(),
        vec![("TSPARMCD", utf8(parmcd)), ("TSVAL", utf8(tsval))],
    )
}

fn eval_ts(yaml: &str, batches: &[RecordBatch]) -> TestReport {
    evaluate_yaml(yaml, "ts.xpt", batches, "TS", None, &Budget::default())
}

/// The list payload of one scalar output value.
fn list_of(value: &DatasetScalarValue) -> Vec<String> {
    let OutputValue::StringList(list) = value.value() else {
        panic!("output {:?} is not a StringList", value.name())
    };
    list.values().to_vec()
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn failing_rows(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect()
}

type Tables = HashMap<String, Vec<RecordBatch>>;

fn loader(tables: &Tables) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + '_ {
    move |id| Ok(tables.get(id).cloned())
}

// ---------------------------------------------------------------------------
// CORE-900001: `minus` + `intersect` + `distinct` filter, `$id` presence
// ---------------------------------------------------------------------------

#[test]
fn wanted_vs_collected_yaml_and_built_agree() {
    let report = eval_ts(
        &wanted_rule(),
        &[ts_batch(
            &[Some("A"), Some("B"), Some("C"), Some("X")],
            &[None, Some(""), Some("x"), Some("")],
        )],
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    // The synthetic evaluation row never reports an origin.
    assert_eq!(finding.failing_rows(), &[]);
    let values = finding.scalar_values();
    assert_eq!(values[0].name(), "$missing");
    assert_eq!(list_of(&values[0]), strings(&["D"]));
    assert_eq!(values[1].name(), "$empty");
    assert_eq!(list_of(&values[1]), strings(&["B"]));

    // The code-built twin reaches the same result.
    let rule = Rule::record_data(
        Plan::any([Plan::non_empty("$missing"), Plan::non_empty("$empty")]),
        "list rule",
        Sensitivity::Dataset,
    )
    .with_output_variables(vec!["$missing".into(), "$empty".into()])
    .with_operations(vec![
        RuleOperation::distinct("$collected", "TSPARMCD", None),
        RuleOperation::minus_lists(
            "$missing",
            ListOperand::Values(strings(&["B", "C", "A", "D"]).into()),
            ListOperand::Operation("$collected".into()),
            true,
        ),
        RuleOperation::distinct("$empty_vals", "TSPARMCD", None)
            .with_filter(vec![("TSVAL".into(), String::new())]),
        RuleOperation::intersect(
            "$empty",
            ListOperand::Operation("$empty_vals".into()),
            ListOperand::Values(strings(&["B", "C", "A", "D"]).into()),
            true,
        ),
    ]);
    let submission = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ts.xpt").with_domain("TS")],
            &Budget::default(),
            |_| {
                Ok::<_, String>(Some(vec![ts_batch(
                    &[Some("A"), Some("B"), Some("C"), Some("X")],
                    &[None, Some(""), Some("x"), Some("")],
                )]))
            },
        )
        .unwrap();
    let built = &submission.reports()[0];
    assert_eq!(built.status(), ExecutionStatus::Succeeded);
    let finding = built.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.failing_rows(), &[]);
    let values = finding.scalar_values();
    assert_eq!(list_of(&values[0]), strings(&["D"]));
    assert_eq!(list_of(&values[1]), strings(&["B"]));
}

#[test]
fn all_wanted_collected_is_a_pass() {
    // Every wanted param is collected with a nonempty value: both
    // lists end up empty and the Check passes.
    let report = eval_ts(
        &wanted_rule(),
        &[ts_batch(
            &[Some("A"), Some("B"), Some("C"), Some("D")],
            &[Some("1"), Some("2"), Some("3"), Some("4")],
        )],
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());
}

#[test]
fn typed_empty_table_still_yields_the_dataset_finding() {
    // A zero-row TSPARMCD/TSVAL table: every wanted param is missing,
    // the list-scalar Check fails once, and the single finding has no
    // row origins.
    let report = eval_ts(&wanted_rule(), &[ts_batch(&[], &[])]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.failing_rows(), &[]);
    let values = finding.scalar_values();
    assert_eq!(list_of(&values[0]), strings(&["B", "C", "A", "D"]));
    assert_eq!(list_of(&values[1]), Vec::<String>::new());
}

#[test]
fn case_insensitive_minus_and_intersect() {
    let yaml = wanted_rule()
        .replace(
            "operator: minus\n",
            "operator: minus\n    case_sensitive: false\n",
        )
        .replace(
            "operator: intersect\n",
            "operator: intersect\n    case_sensitive: false\n",
        );
    let report = eval_ts(
        &yaml,
        &[ts_batch(&[Some("a"), Some("b")], &[Some("1"), Some("")])],
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let finding = report.dataset_finding().expect("a dataset finding");
    let values = finding.scalar_values();
    // `a`/`b` fold to the wanted `A`/`B`; kept values report folded.
    assert_eq!(list_of(&values[0]), strings(&["C", "D"]));
    assert_eq!(list_of(&values[1]), strings(&["B"]));
}

#[test]
fn intersect_operand_must_be_earlier() {
    // A `$id` operand names an earlier operation only — a forward
    // reference is a definition error raised before any table load.
    let yaml = rule_with_ops(
        "Dataset",
        PRESENCE_CHECK,
        concat!(
            "  - id: $missing\n    name:\n      - B\n    operator: minus\n    subtract: $collected\n",
            "  - id: $collected\n    name: TSPARMCD\n    operator: distinct\n",
        ),
        "    - $missing\n",
    );
    let report = eval_ts(&yaml, &[ts_batch(&[Some("B")], &[Some("")])]);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("invalid_definition")
    );
}

#[test]
fn operand_of_wrong_kind_is_a_definition_error() {
    // A `record_count` result is not a list operand.
    let yaml = rule_with_ops(
        "Dataset",
        PRESENCE_CHECK,
        concat!(
            "  - id: $count\n    operator: record_count\n",
            "  - id: $missing\n    name:\n      - B\n    operator: minus\n    subtract: $count\n",
        ),
        "    - $missing\n",
    );
    let report = eval_ts(&yaml, &[ts_batch(&[Some("B")], &[Some("")])]);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("invalid_definition")
    );
}

/// List-valued and scalar `$id` outputs compose in one Dataset
/// finding. `$missing` derives from the loaded TS rows while `$vc`
/// comes from submission-variable metadata, so their values and
/// source provenance are independently observable.
#[test]
fn list_and_scalar_outputs_project_together() {
    let yaml = rule_with_scope(
        "Dataset",
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [TS]\n",
        "  all:\n    - name: TSPARMCD\n      operator: exists\n",
        concat!(
            "  - id: $collected\n",
            "    name: TSPARMCD\n",
            "    operator: distinct\n",
            "  - id: $missing\n",
            "    name:\n",
            "      - B\n",
            "    operator: minus\n",
            "    subtract: $collected\n",
            "  - id: $vc\n",
            "    name: STUDYID\n",
            "    operator: variable_count\n",
        ),
        "    - $missing\n    - $vc\n",
    );
    let fields = ts_schema();
    let entry = DatasetEntry::new("ts.xpt")
        .with_domain("TS")
        .with_class("TRIAL DESIGN")
        .with_schema(fields.as_ref());
    let study_fields = schema(&[("STUDYID", DataType::Utf8, true)]);
    let metadata_only = DatasetEntry::new("dm.xpt")
        .with_domain("DM")
        .with_class("TRIAL DESIGN")
        .with_schema(study_fields.as_ref());
    let tables: HashMap<String, Vec<RecordBatch>> = HashMap::from([(
        "ts.xpt".to_string(),
        vec![ts_batch(&[Some("A")], &[Some("x")])],
    )]);
    let calls = RefCell::new(Vec::new());
    let submission =
        evaluate_rule_on_submission(&yaml, &[entry, metadata_only], &Budget::default(), |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<Option<Vec<RecordBatch>>, String>(tables.get(id).cloned())
        })
        .unwrap();
    assert_eq!(
        submission.reports()[1].outcome(),
        Some(CheckOutcome::Skip),
        "DM contributes schema metadata while remaining out of scope"
    );
    let report = select(submission, "ts.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(report.record_findings().is_empty());
    let finding = report
        .dataset_finding()
        .expect("a Dataset check must produce a dataset finding");
    let scalars = finding.scalar_values();
    assert_eq!(scalars.len(), 2);
    assert_eq!(scalars[0].name(), "$missing");
    let OutputValue::StringList(missing) = scalars[0].value() else {
        panic!("$missing must project as a string list")
    };
    assert_eq!(missing.values(), ["B"]);
    assert_eq!(scalars[0].source_dataset_id(), Some("ts.xpt"));
    assert_eq!(scalars[1].name(), "$vc");
    assert_eq!(scalars[1].value(), &OutputValue::Int64(1));
    assert_eq!(
        scalars[1].source_dataset_id(),
        None,
        "variable_count reads submission metadata rather than one source table"
    );
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "ts.xpt")
            .count(),
        1,
        "the only table-backed source loads once"
    );
}

/// Scalar count comparisons and list-presence leaves compose under
/// one Dataset `all`. The fail case satisfies both leaves; each pass
/// control falsifies exactly one leaf, so neither conjunct can be a
/// constant or accidental consequence of the other.
#[test]
fn count_leaves_compose_with_list_presence() {
    let operations = concat!(
        "  - id: $count\n    operator: record_count\n",
        "  - id: $collected\n    name: TSPARMCD\n    operator: distinct\n",
        "  - id: $missing\n    name:\n      - B\n    operator: minus\n    subtract: $collected\n",
    );
    let yaml = rule_with_ops(
        "Dataset",
        concat!(
            "  all:\n",
            "    - name: $count\n      operator: equal_to\n      value: 1\n",
            "    - name: $missing\n      operator: non_empty\n",
        ),
        operations,
        "    - $count\n    - $missing\n",
    );
    let run_case = |batches: Vec<RecordBatch>| {
        let entry = DatasetEntry::new("ts.xpt")
            .with_domain("TS")
            .with_class("TRIAL DESIGN");
        let tables: HashMap<String, Vec<RecordBatch>> =
            HashMap::from([("ts.xpt".to_string(), batches)]);
        let calls = RefCell::new(Vec::new());
        let submission = evaluate_rule_on_submission(&yaml, &[entry], &Budget::default(), |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<Option<Vec<RecordBatch>>, String>(tables.get(id).cloned())
        })
        .unwrap();
        (select(submission, "ts.xpt"), calls.into_inner())
    };

    let fail_batches = vec![ts_batch(&[Some("A")], &[Some("x")])];
    let count_false_batches = vec![ts_batch(&[Some("A"), Some("A")], &[Some("x"), Some("x")])];
    let presence_false_batches = vec![ts_batch(&[Some("B")], &[Some("x")])];
    let cases = [
        (fail_batches, CheckOutcome::Fail),
        (count_false_batches, CheckOutcome::Pass),
        (presence_false_batches, CheckOutcome::Pass),
    ];
    let mut reports = Vec::new();
    for (batches, expected) in cases {
        let (report, calls) = run_case(batches);
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(expected));
        assert_eq!(
            calls.iter().filter(|id| id.as_str() == "ts.xpt").count(),
            1,
            "each case loads the target exactly once"
        );
        reports.push(report);
    }

    let report = &reports[0];
    assert!(report.record_findings().is_empty());
    let finding = report
        .dataset_finding()
        .expect("the failing Dataset case must project scalar outputs");
    let scalars = finding.scalar_values();
    assert_eq!(scalars.len(), 2);
    assert_eq!(scalars[0].name(), "$count");
    assert_eq!(scalars[0].value(), &OutputValue::Int64(1));
    assert_eq!(scalars[0].source_dataset_id(), Some("ts.xpt"));
    assert_eq!(scalars[1].name(), "$missing");
    let OutputValue::StringList(missing) = scalars[1].value() else {
        panic!("$missing must project as a string list")
    };
    assert_eq!(missing.values(), ["B"]);
    assert_eq!(scalars[1].source_dataset_id(), Some("ts.xpt"));

    // The same scalar/list composition still validates operand types:
    // an integer count cannot compare with a text literal.
    let mismatched = rule_with_ops(
        "Dataset",
        concat!(
            "  all:\n",
            "    - name: $count\n      operator: equal_to\n      value: \"1\"\n      value_is_literal: true\n",
            "    - name: $missing\n      operator: non_empty\n",
        ),
        operations,
        "    - $count\n",
    );
    let entry = DatasetEntry::new("ts.xpt")
        .with_domain("TS")
        .with_class("TRIAL DESIGN");
    let calls = RefCell::new(Vec::new());
    let submission = evaluate_rule_on_submission(&mismatched, &[entry], &Budget::default(), |id| {
        calls.borrow_mut().push(id.to_string());
        Ok::<Option<Vec<RecordBatch>>, String>(None)
    })
    .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Error);
    assert!(submission.reports().is_empty());
    assert!(calls.borrow().is_empty(), "type rejection precedes loading");
    let diagnostic = submission
        .diagnostic()
        .expect("a rejected definition carries a diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0]"));
    assert_eq!(
        diagnostic.message,
        "comparison sides do not type-fit: integer values vs text values"
    );
}

/// A defined `distinct` set is a first-class Dataset output beside
/// the list results it feeds. The wanted values `[B, C]` are all
/// collected, so `$missing` is empty; `$empty` is non-empty solely
/// because it intersects those wanted values with the collected set,
/// making that leaf — not `$missing` — the observed failure cause.
#[test]
fn list_presence_composes_with_set_output() {
    let yaml = rule_with_ops(
        "Dataset",
        PRESENCE_CHECK,
        concat!(
            "  - id: $collected\n    name: TSPARMCD\n    operator: distinct\n",
            "  - id: $missing\n    name:\n      - B\n      - C\n    operator: minus\n    subtract: $collected\n",
            "  - id: $empty\n    name:\n      - B\n      - C\n    operator: intersect\n    subtract: $collected\n",
        ),
        "    - $missing\n    - $empty\n    - $collected\n",
    );
    let entry = DatasetEntry::new("ts.xpt")
        .with_domain("TS")
        .with_class("TRIAL DESIGN");
    let tables: HashMap<String, Vec<RecordBatch>> = HashMap::from([(
        "ts.xpt".to_string(),
        vec![ts_batch(
            &[Some("C"), Some("B"), Some("A")],
            &[Some("x"), Some(""), Some("x")],
        )],
    )]);
    let calls = RefCell::new(Vec::new());
    let submission = evaluate_rule_on_submission(&yaml, &[entry], &Budget::default(), |id| {
        calls.borrow_mut().push(id.to_string());
        Ok::<Option<Vec<RecordBatch>>, String>(tables.get(id).cloned())
    })
    .unwrap();
    let report = select(submission, "ts.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(report.record_findings().is_empty());
    let finding = report
        .dataset_finding()
        .expect("the failing Dataset check must project all list outputs");
    let scalars = finding.scalar_values();
    assert_eq!(scalars.len(), 3);
    assert_eq!(scalars[0].name(), "$missing");
    let OutputValue::StringList(missing) = scalars[0].value() else {
        panic!("$missing must project as a string list")
    };
    assert!(missing.values().is_empty());
    assert_eq!(scalars[1].name(), "$empty");
    let OutputValue::StringList(empty) = scalars[1].value() else {
        panic!("$empty must project as a string list")
    };
    assert_eq!(empty.values(), ["B", "C"]);
    assert_eq!(scalars[2].name(), "$collected");
    let OutputValue::StringList(collected) = scalars[2].value() else {
        panic!("$collected must project as a string list")
    };
    assert_eq!(
        collected.values(),
        ["A", "B", "C"],
        "distinct output ordering is byte-wise sorted by contract"
    );
    for scalar in scalars {
        assert_eq!(scalar.source_dataset_id(), Some("ts.xpt"));
    }
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "ts.xpt")
            .count(),
        1,
        "the target loads once"
    );
}

// ---------------------------------------------------------------------------
// `study_domains` + set-left `does_not_contain` (CORE-900002 shape)
// ---------------------------------------------------------------------------

fn study_domains_rule(scope: &str) -> String {
    rule_with_scope(
        "Record",
        scope,
        concat!(
            "  all:\n",
            "    - name: RACE\n      operator: equal_to\n      value: MULTIPLE\n      value_is_literal: true\n",
            "    - name: $domains\n      operator: does_not_contain\n      value: SUPPDM\n      value_is_literal: true\n",
        ),
        "  - id: $domains\n    operator: study_domains\n",
        "    - RACE\n",
    )
}

fn race_table() -> Vec<RecordBatch> {
    vec![batch(
        schema(&[("RACE", DataType::Utf8, true)]),
        vec![("RACE", utf8(&[Some("MULTIPLE"), Some("WHITE")]))],
    )]
}

#[test]
fn missing_domain_fails_only_the_matching_row() {
    let yaml = study_domains_rule(SCOPE_ALL);
    let entries = [
        DatasetEntry::new("dm.xpt").with_domain("DM"),
        DatasetEntry::new("ae.xpt").with_domain("AE"),
    ];
    let tables: Tables = HashMap::from([("dm.xpt".to_string(), race_table())]);
    let report =
        evaluate_rule_on_submission(&yaml, &entries, &Budget::default(), loader(&tables)).unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let dm = select(report, "dm.xpt");
    assert_eq!(failing_rows(&dm), vec![0]);
}

#[test]
fn submitted_domain_suppresses_the_finding_even_out_of_scope() {
    // A scope-limited rule: the SUPPDM entry is out of scope — it
    // reports `Skip` — but `study_domains` still reads the whole
    // inventory, so its domain suppresses the DM finding.
    let yaml = study_domains_rule(
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [DM]\n",
    );
    let entries = [
        DatasetEntry::new("dm.xpt").with_domain("DM"),
        DatasetEntry::new("suppdm.xpt")
            .with_domain("SUPPDM")
            .with_kind(core_rs::DatasetKind::Supplemental)
            .with_parent_domain("DM"),
    ];
    let tables: Tables = HashMap::from([("dm.xpt".to_string(), race_table())]);
    let report =
        evaluate_rule_on_submission(&yaml, &entries, &Budget::default(), loader(&tables)).unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let reports = report.reports();
    let dm = reports
        .iter()
        .find(|report| report.dataset_id() == "dm.xpt")
        .expect("the dm report");
    assert_eq!(dm.status(), ExecutionStatus::Succeeded);
    assert!(dm.record_findings().is_empty());
    let supp = reports
        .iter()
        .find(|report| report.dataset_id() == "suppdm.xpt")
        .expect("the suppdm report");
    assert_eq!(supp.status(), ExecutionStatus::Succeeded);
    assert_eq!(supp.outcome(), Some(CheckOutcome::Skip));
}

#[test]
fn missing_domain_is_out_of_scope() {
    // An entry without a domain attribute is no `DM` — a definite
    // exclusion reported instead of evaluating, never an error.
    let yaml = study_domains_rule(
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [DM]\n",
    );
    let entries = [
        DatasetEntry::new("dm.xpt").with_domain("DM"),
        DatasetEntry::new("nodomain.xpt"),
    ];
    let tables: Tables = HashMap::from([("dm.xpt".to_string(), race_table())]);
    let report =
        evaluate_rule_on_submission(&yaml, &entries, &Budget::default(), loader(&tables)).unwrap();
    let excluded = report
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "nodomain.xpt")
        .expect("the excluded report");
    assert_eq!(excluded.status(), ExecutionStatus::Succeeded);
    assert_eq!(excluded.outcome(), Some(CheckOutcome::Skip));
    let diagnostic = excluded.diagnostic().expect("out-of-scope diagnostic");
    assert_eq!(diagnostic.code, "out_of_scope");
    assert_eq!(diagnostic.path.as_deref(), Some("Scope.Domains"));
}

#[test]
fn study_domains_reads_a_one_entry_submission_as_the_inventory() {
    // The single DM entry is the whole study inventory: SUPPDM is
    // absent, so the first RACE row fails the membership leaf.
    let yaml = study_domains_rule(SCOPE_ALL);
    let report = evaluate_yaml(
        &yaml,
        "dm.xpt",
        &race_table(),
        "DM",
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(failing_rows(&report), vec![0]);
}

// ---------------------------------------------------------------------------
// `get_countries` membership leaves (CORE-900004 / CORE-900005 / CORE-900003)
// ---------------------------------------------------------------------------

fn countries_rule(codelist: Option<&str>, check_column: &str) -> String {
    let codelist = codelist
        .map(|name| format!("    codelist: {name:?}\n"))
        .unwrap_or_default();
    rule_with_ops(
        "Record",
        &format!(
            "  all:\n    - name: $countries\n      operator: does_not_contain\n      value: {check_column}\n"
        ),
        &format!(
            "  - id: $countries\n    operator: get_countries\n    attribute_name: alpha_3\n{codelist}"
        ),
        &format!("    - {check_column}\n"),
    )
}

fn country_table(values: &[Option<&str>]) -> Vec<RecordBatch> {
    vec![batch(
        schema(&[("COUNTRY", DataType::Utf8, true)]),
        vec![("COUNTRY", utf8(values))],
    )]
}

#[test]
fn genc_codelist_rejects_non_genc_members() {
    // CORE-900004: GENC accepts USA and the GENC-only AX2; ISO-only
    // KOR, the non-code "US", and null fail.
    let yaml = countries_rule(Some("GENC"), "COUNTRY");
    let report = evaluate_yaml(
        &yaml,
        "dm.xpt",
        &country_table(&[Some("USA"), Some("KOR"), Some("AX2"), Some("US"), None]),
        "DM",
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(failing_rows(&report), vec![1, 3, 4]);
}

#[test]
fn unknown_codelist_falls_back_to_combined() {
    // CORE-900005 declares `ISO 3166-1` — not a bundled codelist key —
    // so the combined list evaluates: KOR and AX2 both pass.
    let yaml = countries_rule(Some("ISO 3166-1"), "COUNTRY");
    let report = evaluate_yaml(
        &yaml,
        "dm.xpt",
        &country_table(&[Some("USA"), Some("KOR"), Some("AX2"), Some("US"), None]),
        "DM",
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(failing_rows(&report), vec![3, 4]);
}

#[test]
fn fcntry_leaf_only_tests_fcntry_rows() {
    // CORE-900003: the `does_not_contain` leaf sits beside a
    // `TSPARMCD == 'FCNTRY'` guard, so the TRT row's KOR never reads
    // the list.
    let yaml = rule_with_ops(
        "Record",
        concat!(
            "  all:\n",
            "    - name: TSPARMCD\n      operator: equal_to\n      value: FCNTRY\n      value_is_literal: true\n",
            "    - name: $countries\n      operator: does_not_contain\n      value: TSVAL\n",
        ),
        "  - id: $countries\n    operator: get_countries\n    attribute_name: alpha_3\n    codelist: \"GENC\"\n",
        "    - TSPARMCD\n    - TSVAL\n",
    );
    let report = evaluate_yaml(
        &yaml,
        "ts.xpt",
        &[ts_batch(
            &[Some("FCNTRY"), Some("TRT")],
            &[Some("KOR"), Some("KOR")],
        )],
        "TS",
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(failing_rows(&report), vec![0]);
}

// ---------------------------------------------------------------------------
// `get_column_order_from_dataset`
// ---------------------------------------------------------------------------

#[test]
fn column_order_lists_the_target_schema() {
    let yaml = rule_with_ops(
        "Dataset",
        "  all:\n    - name: $order\n      operator: non_empty\n",
        "  - id: $order\n    operator: get_column_order_from_dataset\n",
        "    - $order\n",
    );
    let report = eval_ts(&yaml, &[ts_batch(&[Some("A")], &[Some("")])]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.failing_rows(), &[]);
    assert_eq!(
        list_of(&finding.scalar_values()[0]),
        strings(&["TSPARMCD", "TSVAL"])
    );
}

// ---------------------------------------------------------------------------
// The built `Operator` twin of the set-left leaf
// ---------------------------------------------------------------------------

#[test]
fn built_set_left_literal_and_column_forms() {
    // The same CORE-900002 shape through the code API: the literal
    // leaf skips column resolution entirely.
    let rule = Rule::record_data(
        Plan::all([
            Plan::equal_to(Column::Name("RACE".into()), scalar_utf8(Some("MULTIPLE"))),
            Plan::does_not_contain_operation_list(
                "$domains",
                StringOperand::Literal("SUPPDM".into()),
            )
            .expect("a literal operand binds"),
        ]),
        "list rule",
        Sensitivity::Record,
    )
    .with_output_variables(vec!["RACE".into()])
    .with_operations(vec![RuleOperation::study_domains("$domains")]);
    let entries = [
        DatasetEntry::new("dm.xpt").with_domain("DM"),
        DatasetEntry::new("ae.xpt").with_domain("AE"),
    ];
    let races = race_table();
    let submission = rule
        .evaluate_on_submission(&entries, &Budget::default(), |id| {
            Ok::<_, String>((id == "dm.xpt").then(|| races.clone()))
        })
        .unwrap();
    let dm = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "dm.xpt")
        .expect("the dm report");
    assert_eq!(failing_rows(dm), vec![0]);
}

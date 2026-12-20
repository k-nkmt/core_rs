//! `Variable Metadata Check` collection checks: the CORE-900001
//! (`expected_variables`), CORE-900002 (`required_variables`), and
//! CORE-900006 (library/dataset column order) shapes — whole-schema
//! list comparisons evaluated off the declared `Operations` and the
//! submitted schema alone, the loader never touched.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::{DataType, Field, Schema};
use core_rs::{
    Budget, CheckOutcome, CtMetadata, CtPackageId, DatasetEntry, DatasetKind, DefineMetadata,
    ExecutionStatus, LibraryMetadata, OutputValue, ReferenceData,
    evaluate_rule_on_submission_with_references,
};
use std::sync::Arc;

fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("a collection check must not load a table")
}

fn rule_yaml(operations: &str, outcome: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: LIBTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Variable Metadata Check\n\
         Sensitivity: Dataset\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {operations}\
         {outcome}\
         Check:\n{check}"
    )
}

/// A `Variable Metadata Check` at Record sensitivity — the same
/// skeleton as [`rule_yaml`].
fn record_rule_yaml(operations: &str, outcome: &str, check: &str) -> String {
    rule_yaml(operations, outcome, check).replace("Sensitivity: Dataset", "Sensitivity: Record")
}

/// A `Record Data` rule skeleton for the `standard_domains` list —
/// the loader supplies the table.
fn record_data_rule_yaml(operations: &str, outcome: &str, check: &str) -> String {
    rule_yaml(operations, outcome, check)
        .replace(
            "Rule Type: Variable Metadata Check",
            "Rule Type: Record Data",
        )
        .replace("Sensitivity: Dataset", "Sensitivity: Record")
}

/// A small real-shaped SDTMIG: LB under Findings, two Required and
/// one Expected variable in ordinal order, and a Trial Design TA.
const IG_JSON: &str = r#"{
    "version": "3.4",
    "_links": {"self": {"href": "/mdr/sdtmig/3-4"}, "model": {"href": "/mdr/sdtm/2-0"}},
    "classes": [
        {
            "name": "Findings",
            "ordinal": "1",
            "datasets": [
                {
                    "name": "LB",
                    "ordinal": "1",
                    "datasetVariables": [
                        {"name": "STUDYID", "ordinal": "1", "core": "Req"},
                        {"name": "LBTESTCD", "ordinal": "2", "core": "Req"},
                        {"name": "LBORRES", "ordinal": "3", "core": "Exp"},
                        {"name": "LBSPEC", "ordinal": "4", "core": "Perm"}
                    ]
                }
            ]
        },
        {
            "name": "Trial Design",
            "ordinal": "2",
            "datasets": [
                {
                    "name": "TA",
                    "ordinal": "1",
                    "datasetVariables": [
                        {"name": "STUDYID", "ordinal": "1", "core": "Req"}
                    ]
                }
            ]
        }
    ]
}"#;

/// The linked model: `GENERAL OBSERVATIONS` carries the two
/// Identifiers and a Timing `--DTC`; Findings carries a `--TESTCD`.
const MODEL_JSON: &str = r#"{
    "version": "2.0",
    "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
    "classes": [
        {
            "name": "General Observations",
            "ordinal": "1",
            "classVariables": [
                {"name": "STUDYID", "ordinal": "1", "role": "Identifier"},
                {"name": "USUBJID", "ordinal": "2", "role": "Identifier"},
                {"name": "--DTC", "ordinal": "3", "role": "Timing"}
            ]
        },
        {
            "name": "Findings",
            "ordinal": "2",
            "classVariables": [
                {"name": "--TESTCD", "ordinal": "1", "role": "Topic"}
            ]
        },
        {"name":"Associated Persons","ordinal":"3","classVariables":[{"name":"APID","ordinal":"1"},{"name":"--EXTRA","ordinal":"2"},{"name":"STUDYID","ordinal":"3"}]}
    ]
}"#;

fn library() -> Arc<LibraryMetadata> {
    Arc::new(
        LibraryMetadata::from_json("sdtmig", "3.4", IG_JSON, None, &Budget::default())
            .expect("the fixture parses"),
    )
}

fn library_with_model() -> Arc<LibraryMetadata> {
    Arc::new(
        LibraryMetadata::from_json(
            "sdtmig",
            "3.4",
            IG_JSON,
            Some(MODEL_JSON),
            &Budget::default(),
        )
        .expect("the fixture parses"),
    )
}

fn references() -> ReferenceData {
    ReferenceData::new().with_library(library())
}

fn model_references() -> ReferenceData {
    ReferenceData::new().with_library(library_with_model())
}

fn lb_schema(names: &[&str]) -> Arc<Schema> {
    Arc::new(Schema::new(
        names
            .iter()
            .map(|name| Field::new(*name, DataType::Utf8, true))
            .collect::<Vec<_>>(),
    ))
}

fn entry<'a>(id: &'a str, schema: &'a Arc<Schema>) -> DatasetEntry<'a> {
    DatasetEntry::new(id).with_schema(schema).with_domain("LB")
}

/// The single list output of a dataset finding, by output name.
fn list_output<'a>(
    report: &'a core_rs::RuleReport,
    name: &str,
) -> &'a Arc<core_rs::operations::StringList> {
    let finding = report.dataset_finding().expect("a dataset finding");
    let value = finding
        .scalar_values()
        .iter()
        .find(|value| value.name() == name)
        .unwrap_or_else(|| panic!("an output named {name}"))
        .value();
    let OutputValue::StringList(list) = value else {
        panic!("output {name} is a list");
    };
    list
}

const EXPECTED_OPS: &str =
    "Operations:\n  - id: $expected_variables\n    operator: expected_variables\n";
const EXPECTED_CHECK: &str = "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $expected_variables\n";
const EXPECTED_OUTCOME: &str =
    "Outcome:\n  Message: expected variable missing\n  Output Variables: [$expected_variables]\n";

const REQUIRED_OPS: &str =
    "Operations:\n  - id: $required_variables\n    operator: required_variables\n";
const REQUIRED_CHECK: &str = "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $required_variables\n";
const REQUIRED_OUTCOME: &str =
    "Outcome:\n  Message: required variable missing\n  Output Variables: [$required_variables]\n";

const PERMISSIBLE_OPS: &str =
    "Operations:\n  - id: $permissible_variables\n    operator: permissible_variables\n";
const PERMISSIBLE_CHECK: &str = "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $permissible_variables\n";
const PERMISSIBLE_OUTCOME: &str = "Outcome:\n  Message: permissible variable missing\n  Output Variables: [$permissible_variables]\n";

/// The CORE-900001 shape: an absent expected variable fails, and the
/// `$id` output projects the Library list itself.
#[test]
fn expected_variables_missing_lists_the_expected_set() {
    let yaml = rule_yaml(EXPECTED_OPS, EXPECTED_OUTCOME, EXPECTED_CHECK);
    let schema = lb_schema(&["STUDYID", "LBTESTCD"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        list_output(&report, "$expected_variables").values(),
        &["LBORRES"]
    );

    // Every expected variable present: the check passes.
    let schema = lb_schema(&["STUDYID", "LBTESTCD", "LBORRES"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());
}

/// The CORE-900002 shape: an empty schema misses both required
/// variables — the list keeps Library order.
#[test]
fn required_variables_missing_in_order() {
    let yaml = rule_yaml(REQUIRED_OPS, REQUIRED_OUTCOME, REQUIRED_CHECK);
    let schema = lb_schema(&[]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        list_output(&report, "$required_variables").values(),
        &["STUDYID", "LBTESTCD"]
    );

    let schema = lb_schema(&["STUDYID", "LBTESTCD", "LBORRES"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

/// A YAML `permissible_variables` item feeds the same collection
/// membership Check: the missing `Perm` variable fails and the `$id`
/// output projects the Library list itself.
#[test]
fn permissible_variables_collection_check_consumes_the_list() {
    let yaml = rule_yaml(PERMISSIBLE_OPS, PERMISSIBLE_OUTCOME, PERMISSIBLE_CHECK);
    let schema = lb_schema(&["STUDYID", "LBTESTCD"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        list_output(&report, "$permissible_variables").values(),
        &["LBSPEC"]
    );

    let schema = lb_schema(&["STUDYID", "LBTESTCD", "LBSPEC"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // A custom target needs the model half of the Library reference;
    // without it the operation is incomplete rather than an empty list.
    let custom_schema = lb_schema(&["STUDYID"]);
    let custom_entry = DatasetEntry::new("xy.xpt")
        .with_schema(&custom_schema)
        .with_domain("XY")
        .with_class("Findings");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[custom_entry],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "xy.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|diagnostic| diagnostic.code),
        Some("missing_reference")
    );
}

/// The CORE-900006 shape: the submitted order must be an ordered
/// subsequence of the Library order restricted to the shared names —
/// both `$id` outputs project in their own order.
#[test]
fn column_order_not_ordered_subset_fails() {
    let yaml = rule_yaml(
        "Operations:\n  - id: $column_order_from_library\n    operator: get_column_order_from_library\n  - id: $column_order_from_dataset\n    operator: get_column_order_from_dataset\n  - id: $library_with_dataset_only\n    name: $column_order_from_library\n    operator: intersect\n    subtract: $column_order_from_dataset\n",
        "Outcome:\n  Message: variables are not in the specified order\n  Output Variables: [$column_order_from_dataset, $library_with_dataset_only]\n",
        "  all:\n    - name: $column_order_from_dataset\n      operator: is_not_ordered_subset_of\n      value: $library_with_dataset_only\n",
    );
    let schema = lb_schema(&["LBORRES", "STUDYID", "LBTESTCD"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        list_output(&report, "$column_order_from_dataset").values(),
        &["LBORRES", "STUDYID", "LBTESTCD"]
    );
    assert_eq!(
        list_output(&report, "$library_with_dataset_only").values(),
        &["STUDYID", "LBTESTCD", "LBORRES"]
    );

    // Library order is an ordered subset of itself: the check passes.
    let schema = lb_schema(&["STUDYID", "LBTESTCD", "LBORRES"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

/// A missing Library reference reports `Incomplete` at the operation
/// before any schema read — and a scope-excluded entry skips before
/// the reference is consulted at all.
#[test]
fn missing_library_reports_before_scope_skip() {
    let yaml = rule_yaml(REQUIRED_OPS, REQUIRED_OUTCOME, REQUIRED_CHECK);
    let schema = lb_schema(&["STUDYID", "LBTESTCD", "LBORRES"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &ReferenceData::default(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_library");

    // Scope decides from the entry's own metadata — a domain outside
    // the Include skips without touching the reference or the loader.
    let yaml = yaml.replace(
        "Domains:\n    Include: [ALL]",
        "Domains:\n    Include: [ZZ]",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &ReferenceData::default(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().map(|d| d.code), Some("out_of_scope"));
}

/// Wrong-kind and undefined `$` operands are definition errors
/// reported before any schema or body work; a known-but-unadopted id
/// leaves the rule unsupported.
#[test]
fn malformed_collection_operands_reject() {
    // `record_count` is an adopted scalar op — not a list result.
    let yaml = rule_yaml(
        "Operations:\n  - id: $count\n    operator: record_count\n",
        REQUIRED_OUTCOME,
        "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $count\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &lb_schema(&[]))],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("invalid_definition")
    );

    // An undefined `$id` is likewise a hard definition error.
    let yaml = rule_yaml(
        "",
        REQUIRED_OUTCOME,
        "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $missing\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &lb_schema(&[]))],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("invalid_definition")
    );

    // Omitting `name` is not malformed: the Library operation
    // projects the whole expected-variable list. On an empty schema
    // the collection comparison fails and the `$id` output is that
    // list itself, in Library declaration order.
    let yaml = rule_yaml(
        "Operations:\n  - id: $expected\n    operator: expected_variables\n",
        "Outcome:\n  Message: m\n  Output Variables: [$expected]\n",
        "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $expected\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &lb_schema(&[]))],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(list_output(&report, "$expected").values(), &["LBORRES"]);

    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry(
            "lb.xpt",
            &lb_schema(&["STUDYID", "LBTESTCD", "LBORRES"]),
        )],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());
}

/// A collection leaf composes with ordinary per-variable metadata rows:
/// the collection reads the original schema while the row leaf reads the
/// projected variable metadata.
#[test]
fn collection_check_combines_with_variable_rows() {
    let mixed = rule_yaml(
        REQUIRED_OPS,
        "Outcome:\n  Message: required variable missing\n  Output Variables: [variable_name, $required_variables]\n",
        "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $required_variables\n    - name: variable_label\n      operator: empty\n",
    );
    for (names, expected) in [
        (vec!["STUDYID", "LBORRES"], CheckOutcome::Fail),
        (vec!["STUDYID", "LBTESTCD", "LBORRES"], CheckOutcome::Pass),
    ] {
        let fields = names
            .iter()
            .map(|name| {
                let field = Field::new(*name, DataType::Utf8, true);
                if *name == "STUDYID" {
                    field.with_metadata(std::collections::HashMap::from([(
                        "label".to_string(),
                        "Study".to_string(),
                    )]))
                } else {
                    field
                }
            })
            .collect::<Vec<_>>();
        let schema = Arc::new(Schema::new(fields));
        let report = evaluate_rule_on_submission_with_references(
            &mixed,
            &[entry("lb.xpt", &schema)],
            &references(),
            &Budget::default(),
            never,
        )
        .unwrap();
        let report = select(report, "lb.xpt");
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(expected));
        if expected == CheckOutcome::Pass {
            assert!(report.dataset_finding().is_none());
        } else {
            let finding = report.dataset_finding().expect("a dataset finding");
            let variables = finding.variable_findings();
            assert_eq!(variables.len(), 1);
            assert_eq!(variables[0].variable_name(), "LBORRES");
            assert_eq!(variables[0].variable_order_number(), 2);
            assert_eq!(
                list_output(&report, "$required_variables").values(),
                &["STUDYID", "LBTESTCD"]
            );
        }
    }
}

/// A collection-only Check does not project per-variable output columns.
#[test]
fn collection_only_rejects_variable_output() {
    let schema = lb_schema(&["STUDYID", "LBTESTCD", "LBORRES"]);
    let named_output = rule_yaml(
        REQUIRED_OPS,
        "Outcome:\n  Message: m\n  Output Variables: [variable_name]\n",
        REQUIRED_CHECK,
    );
    let report = evaluate_rule_on_submission_with_references(
        &named_output,
        &[entry("lb.xpt", &schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unsupported");
    assert_eq!(diagnostic.path.as_deref(), Some("Outcome.Output Variables"));
}

/// The CORE-900003 shape: a `get_model_column_order` list feeds a
/// Record-sensitivity `is_not_contained_by` leaf on `variable_name` —
/// the flagged variable projects its name and the allowed list.
#[test]
fn model_column_order_membership_flags_extra_variable() {
    let yaml = record_rule_yaml(
        "Operations:\n  - id: $allowed_variables\n    operator: get_model_column_order\n",
        "Outcome:\n  Message: variable not allowed\n  Output Variables: [variable_name, $allowed_variables]\n",
        "  all:\n    - name: variable_name\n      operator: is_not_contained_by\n      value: $allowed_variables\n",
    );
    let schema = lb_schema(&["STUDYID", "LBTESTCD", "EXTRA"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &model_references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.variable_findings();
    assert_eq!(findings.len(), 1);
    let finding = &findings[0];
    assert_eq!(finding.variable_name(), "EXTRA");
    assert_eq!(finding.variable_order_number(), 3);
    assert_eq!(finding.values()[0].name(), "variable_name");
    assert_eq!(
        finding.values()[0].value(),
        &OutputValue::Text("EXTRA".to_string())
    );
    assert_eq!(finding.values()[1].name(), "$allowed_variables");
    let OutputValue::StringList(list) = finding.values()[1].value() else {
        panic!("$allowed_variables is a list output");
    };
    // Identifiers, the Findings class variables, then Timing — the
    // model order with the domain prefix expanded.
    assert_eq!(list.values(), &["STUDYID", "USUBJID", "LBTESTCD", "LBDTC"]);

    // Every schema name allowed: the check passes.
    let schema = lb_schema(&["STUDYID", "LBTESTCD", "LBDTC"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &model_references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

#[test]
fn ap_model_order_uses_parent_variables_then_ap_class() {
    let yaml = record_rule_yaml(
        "Operations:\n  - id: $allowed_variables\n    operator: get_model_column_order\n",
        "Outcome:\n  Message: variable not allowed\n  Output Variables: [variable_name, $allowed_variables]\n",
        "  all:\n    - name: variable_name\n      operator: is_not_contained_by\n      value: $allowed_variables\n",
    );
    let schema = lb_schema(&["STUDYID", "LBTESTCD", "APID", "APEXTRA", "APLBTESTCD"]);
    let refs = model_references();
    for kind in [
        DatasetKind::AssociatedPersons,
        DatasetKind::AssociatedPersonsSplit,
    ] {
        let entry = DatasetEntry::new("aplb.xpt")
            .with_schema(&schema)
            .with_domain("APLB")
            .with_kind(kind)
            .with_parent_domain("LB");
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[entry],
            &refs,
            &Budget::default(),
            never,
        )
        .unwrap();
        let report = select(report, "aplb.xpt");
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        let findings = report.variable_findings();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].variable_name(), "APLBTESTCD");
        let OutputValue::StringList(list) = findings[0].values()[1].value() else {
            panic!("$allowed_variables is a list output");
        };
        assert_eq!(
            list.values(),
            &["STUDYID", "USUBJID", "LBTESTCD", "LBDTC", "APID", "APEXTRA"]
        );
    }
    let missing = DatasetEntry::new("aplb.xpt")
        .with_schema(&schema)
        .with_domain("APLB")
        .with_kind(DatasetKind::AssociatedPersons);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[missing],
        &refs,
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "aplb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_attribute");
}

const TIMING_OPS: &str = "Operations:\n  - id: $dataset_variables\n    operator: get_column_order_from_dataset\n  - id: $model_timing_variables\n    operator: get_model_filtered_variables\n    key_name: role\n    key_value: Timing\n";
const TIMING_CHECK: &str = "  all:\n    - name: $dataset_variables\n      operator: shares_no_elements_with\n      value: $model_timing_variables\n";
const TIMING_OUTCOME: &str =
    "Outcome:\n  Message: timing variables\n  Output Variables: [$model_timing_variables]\n";

/// The CORE-900004 shape: the dataset column order against the
/// model's Timing-filtered variables — a shared name passes, none
/// fails, and the timing list projects.
#[test]
fn model_timing_collection_compares_schema_order() {
    let yaml = rule_yaml(TIMING_OPS, TIMING_OUTCOME, TIMING_CHECK);
    let schema = lb_schema(&["STUDYID", "LBTESTCD", "LBDTC"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &model_references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    let schema = lb_schema(&["STUDYID", "LBTESTCD"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &model_references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        list_output(&report, "$model_timing_variables").values(),
        &["LBDTC"]
    );
}

/// A model-filtered read without the model reports `Incomplete`
/// before any loader call.
#[test]
fn model_filtered_variables_without_model_is_incomplete() {
    let yaml = rule_yaml(TIMING_OPS, TIMING_OUTCOME, TIMING_CHECK);
    let schema = lb_schema(&["STUDYID", "LBTESTCD", "LBDTC"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

/// The pinned operation schema admits only `key_name: role`;
/// `core` and a missing `key_name` are definition errors before any
/// schema or table work.
#[test]
fn model_filtered_variables_bad_keys() {
    let yaml = rule_yaml(
        "Operations:\n  - id: $dataset_variables\n    operator: get_column_order_from_dataset\n  - id: $model_timing_variables\n    operator: get_model_filtered_variables\n    key_name: core\n    key_value: Timing\n",
        TIMING_OUTCOME,
        TIMING_CHECK,
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &lb_schema(&[]))],
        &model_references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("invalid_definition")
    );

    let yaml = rule_yaml(
        "Operations:\n  - id: $dataset_variables\n    operator: get_column_order_from_dataset\n  - id: $model_timing_variables\n    operator: get_model_filtered_variables\n    key_value: Timing\n",
        TIMING_OUTCOME,
        TIMING_CHECK,
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &lb_schema(&[]))],
        &model_references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("invalid_definition")
    );
}

/// The simpler `standard_domains` shape: a Record Data membership
/// leaf over the class-filtered domain list — TA is a Trial Design
/// domain; LB and XY are not. The read is not domain-bound, so the
/// target entry needs no domain.
#[test]
fn standard_domains_record_membership() {
    let yaml = record_data_rule_yaml(
        "Operations:\n  - id: $trial_domains\n    operator: standard_domains\n    domain_class: \"TRIAL DESIGN\"\n",
        "Outcome:\n  Message: not a trial design domain\n  Output Variables: [DOMAIN]\n",
        "  all:\n    - name: DOMAIN\n      operator: is_not_contained_by\n      value: $trial_domains\n",
    );
    let schema = schema(&[("DOMAIN", DataType::Utf8, false)]);
    let batches = vec![batch(
        schema,
        vec![("DOMAIN", utf8(&[Some("TA"), Some("LB"), Some("XY")]))],
    )];
    let entry = DatasetEntry::new("domains.xpt");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &references(),
        &Budget::default(),
        |_: &str| Ok::<Option<Vec<RecordBatch>>, String>(Some(batches.clone())),
    )
    .unwrap();
    let report = select(report, "domains.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row + 1)
        .collect();
    assert_eq!(rows, [2, 3]);

    // A missing Library reports before the loader is consulted.
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("domains.xpt")],
        &ReferenceData::default(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "domains.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_library"));
}

/// The reduced CORE-900005 shape: a `SUPP--`-scoped Record Data
/// check whose `get_parent_model_column_order` resolves the
/// declared `parent_domain`'s model variables — QNAM rows fail
/// only when they name a parent-model variable.
const PARENT_MODEL_OPS: &str =
    "Operations:\n  - id: $model_variables\n    operator: get_parent_model_column_order\n";
const PARENT_MODEL_CHECK: &str =
    "  all:\n    - name: QNAM\n      operator: is_contained_by\n      value: $model_variables\n";

fn parent_model_rule(outcome_vars: &str) -> String {
    record_data_rule_yaml(
        PARENT_MODEL_OPS,
        &format!(
            "Outcome:\n  Message: QNAM is an SDTM variable name\n  Output Variables: [{outcome_vars}]\n"
        ),
        PARENT_MODEL_CHECK,
    )
    .replace(
        "Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]",
        "Classes:\n    Include: [RELATIONSHIP]\n  Domains:\n    Include: [SUPP--]",
    )
}

/// A SUPPLB entry: declared `Supplemental` kind, `RELATIONSHIP`
/// class, `LB` parent — the rule's scope needs all four attributes.
fn supplb<'a>(parent: Option<&'a str>) -> DatasetEntry<'a> {
    let mut entry = DatasetEntry::new("supplb.xpt")
        .with_domain("SUPPLB")
        .with_class("RELATIONSHIP")
        .with_kind(DatasetKind::Supplemental);
    if let Some(parent) = parent {
        entry = entry.with_parent_domain(parent);
    }
    entry
}

fn qnam_table() -> Vec<RecordBatch> {
    let fields = schema(&[("QNAM", DataType::Utf8, true)]);
    vec![batch(
        fields,
        vec![(
            "QNAM",
            utf8(&[
                Some("LBTESTCD"),
                Some("SPONSORVAR"),
                Some("LBDTC"),
                Some("USUBJID"),
                None,
            ]),
        )],
    )]
}

#[test]
fn parent_model_column_order_supp_membership() {
    let yaml = parent_model_rule("QNAM");
    let batches = qnam_table();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[supplb(Some("LB"))],
        &model_references(),
        &Budget::default(),
        |_: &str| Ok::<Option<Vec<RecordBatch>>, String>(Some(batches.clone())),
    )
    .unwrap();
    let report = select(report, "supplb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    // LBTESTCD, LBDTC, and USUBJID name LB's model variables —
    // the parent's model list decides, not the child's own domain.
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row + 1)
        .collect();
    assert_eq!(rows, [1, 3, 4]);
}

/// `Output Variables: [$model_variables]` projects the resolved
/// list itself — model order, `--` names expanded to the parent.
#[test]
fn parent_model_column_order_list_output() {
    let yaml = parent_model_rule("$model_variables");
    let batches = qnam_table();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[supplb(Some("LB"))],
        &model_references(),
        &Budget::default(),
        |_: &str| Ok::<Option<Vec<RecordBatch>>, String>(Some(batches.clone())),
    )
    .unwrap();
    let report = select(report, "supplb.xpt");
    let finding = &report.record_findings()[0];
    let OutputValue::StringList(list) = finding.values()[0].value() else {
        panic!("$model_variables projects a list");
    };
    assert_eq!(list.values(), &["STUDYID", "USUBJID", "LBTESTCD", "LBDTC"]);
}

/// The parent attribute is required before the table loads: absent
/// or empty `parent_domain` is `missing_attribute`; a missing
/// Library is `missing_library` — both ahead of the loader.
#[test]
fn parent_model_column_order_missing_inputs() {
    let yaml = parent_model_rule("QNAM");
    for parent in [None, Some("")] {
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[supplb(parent)],
            &model_references(),
            &Budget::default(),
            never,
        )
        .unwrap();
        let report = select(report, "supplb.xpt");
        assert_eq!(
            report.status(),
            ExecutionStatus::Incomplete,
            "parent: {parent:?}"
        );
        assert_eq!(
            report.diagnostic().map(|d| d.code),
            Some("missing_attribute")
        );
        assert_eq!(
            report.diagnostic().map(|d| d.path.as_deref()),
            Some(Some("Operations[0]"))
        );
    }

    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[supplb(Some("LB"))],
        &ReferenceData::default(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "supplb.xpt");
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_library"));
}

/// Both positive contexts retain parent semantics: Variable Metadata
/// reads the submitted schema, while Record Data reads the submitted rows.
#[test]
fn parent_model_column_order_composes_with_dataset_reports() {
    let metadata_yaml = rule_yaml(
        PARENT_MODEL_OPS,
        "Outcome:\n  Message: parent model variable\n  Output Variables: [variable_name]\n",
        "  all:\n    - name: variable_name\n      operator: is_contained_by\n      value: $model_variables\n",
    );
    let fields = lb_schema(&["LBTESTCD", "QNAM", "USUBJID"]);
    let references = model_references();
    let submission = evaluate_rule_on_submission_with_references(
        &metadata_yaml,
        &[supplb(Some("LB")).with_schema(&fields)],
        &references,
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(submission, "supplb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().unwrap();
    assert_eq!(
        finding
            .variable_findings()
            .iter()
            .map(|finding| (finding.variable_name(), finding.variable_order_number()))
            .collect::<Vec<_>>(),
        [("LBTESTCD", 1), ("USUBJID", 3)]
    );

    let data_yaml = parent_model_rule("$model_variables")
        .replace("Sensitivity: Record", "Sensitivity: Dataset");
    let batches = qnam_table();
    let calls = std::cell::Cell::new(0);
    let submission = evaluate_rule_on_submission_with_references(
        &data_yaml,
        &[supplb(Some("LB"))],
        &references,
        &Budget::default(),
        |id| {
            assert_eq!(id, "supplb.xpt");
            calls.set(calls.get() + 1);
            Ok::<_, String>(Some(batches.clone()))
        },
    )
    .unwrap();
    let report = select(submission, "supplb.xpt");
    assert_eq!(calls.get(), 1);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        report
            .dataset_finding()
            .unwrap()
            .failing_rows()
            .iter()
            .map(|row| row.global_row)
            .collect::<Vec<_>>(),
        [0, 2, 3]
    );
    assert_eq!(
        list_output(&report, "$model_variables").values(),
        &["STUDYID", "USUBJID", "LBTESTCD", "LBDTC"]
    );
}

// ---------------------------------------------------------------------------
// Capability-based collection consumption: every `(Set, TextList)`
// producer feeds the whole-schema comparison, not just the Library
// lists and `minus`/`intersect`/`get_column_order_from_dataset`.
// ---------------------------------------------------------------------------

/// SDTM 2024-09-27: `C85494` PKUNIT carries `"mg"` and `"g"`.
const PKUNIT_CT: &str = r#"{
    "version": "2024-09-27",
    "codelists": [
        {
            "conceptId": "C85494",
            "submissionValue": "PKUNIT",
            "extensible": "true",
            "terms": [
                {"conceptId": "C28253", "submissionValue": "mg"},
                {"conceptId": "C48155", "submissionValue": "g"}
            ]
        }
    ]
}"#;

fn ct_package(package_id: &str, json: &str) -> Arc<CtMetadata> {
    Arc::new(
        CtMetadata::from_json(package_id, json, &Budget::default()).expect("the fixture parses"),
    )
}

fn pkunit_references() -> ReferenceData {
    ReferenceData::new()
        .with_ct_package(ct_package("sdtmct-2024-09-27", PKUNIT_CT))
        .unwrap()
}

/// A minimal Define-XML 2.1 document: one extensible `CodeListItem`
/// duplicating a published CT term, one ordinary item.
const EXTENDED_DEFINE_XML: &str = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.1">
<ItemGroupDef OID="IG.AE" Name="AE">
  <ItemRef ItemOID="IT.AETERM" Mandatory="No" OrderNumber="1" Role="Result Qualifier"/>
</ItemGroupDef>
<ItemDef OID="IT.AETERM" Name="AETERM" DataType="text">
  <CodeListRef CodeListOID="CL.NVTESTCD"/>
</ItemDef>
<CodeList OID="CL.NVTESTCD" Name="Nervous System Test Code" DataType="text">
  <CodeListItem CodedValue="INTP" OrderNumber="1" def:ExtendedValue="Yes">
    <Alias Context="nci:ExtCodeID" Name="C22222"/>
  </CodeListItem>
  <CodeListItem CodedValue="ORD" OrderNumber="2"/>
  <Alias Context="nci:ExtCodeID" Name="C22222"/>
</CodeList>
</MetaDataVersion></Study></ODM>"#;

/// CT package whose `C22222` NVTESTCD carries the duplicated `INTP`
/// term — and a variant carrying only the disjoint `OTHER`.
const NVTESTCD_CT_WITH_INTP: &str = r#"{
    "version": "2024-09-27",
    "codelists": [
        {
            "conceptId": "C22222",
            "submissionValue": "NVTESTCD",
            "extensible": "true",
            "terms": [{"conceptId": "C1", "submissionValue": "INTP"}]
        }
    ]
}"#;

const NVTESTCD_CT_WITHOUT_INTP: &str = r#"{
    "version": "2024-09-27",
    "codelists": [
        {
            "conceptId": "C22222",
            "submissionValue": "NVTESTCD",
            "extensible": "true",
            "terms": [{"conceptId": "C2", "submissionValue": "OTHER"}]
        }
    ]
}"#;

fn extended_define() -> Arc<DefineMetadata> {
    Arc::new(
        DefineMetadata::from_xml(EXTENDED_DEFINE_XML, None, None, &Budget::default())
            .expect("the fixture parses"),
    )
}

/// A collection leaf consumes a `dataset_names` result: the
/// uppercased, deduplicated submission names compare against the
/// schema's field names exactly like a Library list.
#[test]
fn collection_leaf_consumes_dataset_names() {
    let yaml = rule_yaml(
        "Operations:\n  - id: $names\n    operator: dataset_names\n",
        "Outcome:\n  Message: dataset name missing\n  Output Variables: [$names]\n",
        "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $names\n",
    );
    fn named_entries<'a>(schema: &'a Arc<Schema>) -> [DatasetEntry<'a>; 2] {
        [
            DatasetEntry::new("lb.xpt")
                .with_schema(schema)
                .with_name("LB"),
            DatasetEntry::new("dm.xpt")
                .with_schema(schema)
                .with_name("dm"),
        ]
    }
    // Every submission name present as a variable: the check passes.
    let full = lb_schema(&["STUDYID", "LB", "DM"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &named_entries(&full),
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // `DM` absent from the schema: the check fails and the `$id`
    // output carries the whole submission list — uppercased, in
    // first-occurrence order — not a fabricated variable list.
    let short = lb_schema(&["STUDYID", "LB"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &named_entries(&short),
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(list_output(&report, "$names").values(), &["LB", "DM"]);
}

/// Both sides of a collection leaf can be operation lists. Neither the
/// leaf nor its inputs reads the target schema, so schema-less entries
/// still evaluate and the loader remains untouched.
#[test]
fn operation_list_only_collection_does_not_require_schema() {
    let yaml = rule_yaml(
        "Operations:
  - id: $names
    operator: dataset_names
  - id: $missing
    name: [LB, DM]
    operator: minus
    subtract: $names
",
        "Outcome:
  Message: required dataset missing
  Output Variables: [$names, $missing]
",
        "  all:
    - name: $names
      operator: not_contains_all
      value: $missing
",
    );

    let entries = [
        DatasetEntry::new("lb.xpt").with_name("LB"),
        DatasetEntry::new("dm.xpt").with_name("dm"),
    ];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &entries,
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    let entries = [DatasetEntry::new("lb.xpt").with_name("LB")];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &entries,
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(list_output(&report, "$names").values(), &["LB"]);
    assert_eq!(list_output(&report, "$missing").values(), &["DM"]);
}

/// A collection leaf consumes a `study_domains` result: the
/// inventory's domain codes in first-appearance order, verbatim.
#[test]
fn collection_leaf_consumes_study_domains() {
    let yaml = rule_yaml(
        "Operations:\n  - id: $domains\n    operator: study_domains\n",
        "Outcome:\n  Message: domain variable missing\n  Output Variables: [$domains]\n",
        "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $domains\n",
    );
    fn domained_entries<'a>(schema: &'a Arc<Schema>) -> [DatasetEntry<'a>; 2] {
        [
            DatasetEntry::new("lb.xpt")
                .with_schema(schema)
                .with_domain("LB"),
            DatasetEntry::new("dm.xpt")
                .with_schema(schema)
                .with_domain("DM"),
        ]
    }
    let full = lb_schema(&["STUDYID", "LB", "DM"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &domained_entries(&full),
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    let short = lb_schema(&["STUDYID", "LB"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &domained_entries(&short),
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(list_output(&report, "$domains").values(), &["LB", "DM"]);
}

/// A collection leaf consumes a `get_countries` result — the
/// bundled alpha-3 list reads no input at all, so the schema alone
/// decides the outcome.
#[test]
fn collection_leaf_consumes_countries() {
    let yaml = rule_yaml(
        "Operations:\n  - id: $countries\n    operator: get_countries\n    attribute_name: alpha_3\n",
        "Outcome:\n  Message: no country variable\n  Output Variables: [$countries]\n",
        "  all:\n    - name: variable_name\n      operator: shares_no_elements_with\n      value: $countries\n",
    );
    // One shared alpha-3 code passes the leaf.
    let schema = lb_schema(&["STUDYID", "USA"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // No shared code: the check fails and the bundled list projects.
    let schema = lb_schema(&["STUDYID", "LBTESTCD"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let countries = list_output(&report, "$countries").values();
    assert!(countries.len() > 200);
    assert!(countries.iter().any(|code| code == "USA"));
}

/// A collection leaf consumes a `get_codelist_attributes` result:
/// the conditioned CT read needs only its package reference.
#[test]
fn collection_leaf_consumes_ct_list() {
    let yaml = rule_yaml(
        "Operations:\n  - id: $units\n    operator: get_codelist_attributes\n    ct_attribute: Term Signification\n    name: PKUNIT\n    ct_conditions:\n      - Codelist Code: C85494\n",
        "Outcome:\n  Message: unit variable missing\n  Output Variables: [$units]\n",
        "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $units\n",
    );
    // Both conditioned terms present as variables: the check passes.
    let schema = lb_schema(&["STUDYID", "mg", "g"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &pkunit_references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // `g` missing: the check fails and the term list projects in
    // package order.
    let schema = lb_schema(&["STUDYID", "mg"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &pkunit_references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(list_output(&report, "$units").values(), &["mg", "g"]);
}

/// A collection leaf consumes a `valid_codelist_dates` result: the
/// catalog read needs only the declared catalog — sorted,
/// deduplicated, family-filtered like the row-scan binding.
#[test]
fn collection_leaf_consumes_valid_codelist_dates() {
    let yaml = rule_yaml(
        "Operations:\n  - id: $dates\n    operator: valid_codelist_dates\n    ct_package_types: [SDTM]\n",
        "Outcome:\n  Message: date variable missing\n  Output Variables: [$dates]\n",
        "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $dates\n",
    );
    let package_id = |text: &str| CtPackageId::parse(text).expect("the literal id parses");
    let references = ReferenceData::new().with_ct_catalog(vec![
        package_id("sdtmct-2024-09-27"),
        package_id("adamct-2024-06-14"),
        package_id("sdtmct-2023-12-21"),
    ]);
    // Both SDTM publication dates present as variables: the check
    // passes — the ADaM package never contributes.
    let schema = lb_schema(&["STUDYID", "2023-12-21", "2024-09-27"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &references,
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // One date absent: the check fails and the output carries the
    // deduplicated, chronologically sorted SDTM dates.
    let schema = lb_schema(&["STUDYID", "2024-09-27"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &references,
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        list_output(&report, "$dates").values(),
        &["2023-12-21", "2024-09-27"]
    );
}

/// A collection leaf consumes a `define_extended_terms_in_ct`
/// result: the extended-term scan needs only the Define-XML and CT
/// references — never a table or a schema-carried input.
#[test]
fn collection_leaf_consumes_define_extended_terms() {
    let yaml = rule_yaml(
        "Operations:\n  - id: $extended\n    operator: define_extended_terms_in_ct\n",
        "Outcome:\n  Message: extended term duplicated\n  Output Variables: [$extended]\n",
        "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $extended\n",
    );
    // The extension duplicates a published term: the formatted hit
    // list never appears among variable names, so the leaf fails
    // and projects the scan's own result text.
    let refs = ReferenceData::new()
        .with_define(extended_define())
        .with_ct_package(ct_package("sdtmct-2024-09-27", NVTESTCD_CT_WITH_INTP))
        .unwrap();
    let schema = lb_schema(&["STUDYID", "AETERM"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("ae.xpt", &schema)],
        &refs,
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        list_output(&report, "$extended").values(),
        &["Nervous System Test Code (C22222): INTP"]
    );

    // No published term duplicated: the empty result passes the
    // leaf vacuously.
    let refs = ReferenceData::new()
        .with_define(extended_define())
        .with_ct_package(ct_package("sdtmct-2024-09-27", NVTESTCD_CT_WITHOUT_INTP))
        .unwrap();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("ae.xpt", &schema)],
        &refs,
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

/// An operation of any other grain or type is still `unsupported`
/// on a collection-only Check — the capability gate, not the
/// producer name, decides.
#[test]
fn collection_rejects_non_list_operation() {
    // `record_count` is an adopted scalar operation: fine in the
    // abstract, never consumable by a whole-schema list comparison.
    let yaml = rule_yaml(
        "Operations:\n  - id: $required_variables\n    operator: required_variables\n  - id: $count\n    operator: record_count\n",
        REQUIRED_OUTCOME,
        REQUIRED_CHECK,
    );
    let schema = lb_schema(&["STUDYID", "LBTESTCD", "LBORRES"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unsupported");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[1]"));
}

/// Producer input failures are semantic input diagnostics at the
/// operation's own path — never a rejection — exactly like the
/// Library-list and schema reads already admitted.
#[test]
fn collection_producer_input_failures_are_semantic() {
    // `dataset_names` over an entry without a submission name:
    // `missing_attribute`, not `unsupported`.
    let yaml = rule_yaml(
        "Operations:\n  - id: $names\n    operator: dataset_names\n",
        "Outcome:\n  Message: m\n  Output Variables: [$names]\n",
        "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $names\n",
    );
    let schema = lb_schema(&["STUDYID"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("lb.xpt").with_schema(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_attribute");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));

    // `study_domains` over an entry without a domain:
    // `missing_attribute` the same way.
    let yaml = rule_yaml(
        "Operations:\n  - id: $domains\n    operator: study_domains\n",
        "Outcome:\n  Message: m\n  Output Variables: [$domains]\n",
        "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $domains\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("lb.xpt").with_schema(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_attribute");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));

    // `get_codelist_attributes` without any CT package:
    // `missing_reference`, not `unsupported`.
    let yaml = rule_yaml(
        "Operations:\n  - id: $units\n    operator: get_codelist_attributes\n    ct_attribute: Term Signification\n    name: PKUNIT\n    ct_conditions:\n      - Codelist Code: C85494\n",
        "Outcome:\n  Message: m\n  Output Variables: [$units]\n",
        "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $units\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &ReferenceData::default(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_reference");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));

    // `define_extended_terms_in_ct` without a Define-XML document:
    // `missing_reference` the same way.
    let yaml = rule_yaml(
        "Operations:\n  - id: $extended\n    operator: define_extended_terms_in_ct\n",
        "Outcome:\n  Message: m\n  Output Variables: [$extended]\n",
        "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $extended\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &ReferenceData::default(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_reference");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}

/// Simultaneous input failures surface in operation declaration
/// order whichever producer raises them: the earliest operation's
/// own diagnostic wins.
#[test]
fn collection_input_failures_surface_in_declaration_order() {
    let check = "  all:\n    - name: variable_name\n      operator: not_contains_all\n      value: $units\n";
    let outcome = "Outcome:\n  Message: m\n  Output Variables: [$units]\n";
    let ct_item = "  - id: $units\n    operator: get_codelist_attributes\n    ct_attribute: Term Signification\n    name: PKUNIT\n    ct_conditions:\n      - Codelist Code: C85494\n";
    let library_item = "  - id: $required_variables\n    operator: required_variables\n";
    // Neither CT package nor Library is provided: the CT read
    // declared first reports its own `missing_reference`.
    let yaml = rule_yaml(
        &format!("Operations:\n{ct_item}{library_item}"),
        outcome,
        check,
    );
    let schema = lb_schema(&["STUDYID"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &ReferenceData::default(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_reference");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));

    // Swapped declaration order: the Library read now leads and its
    // `missing_library` surfaces instead.
    let yaml = rule_yaml(
        &format!("Operations:\n{library_item}{ct_item}"),
        outcome,
        check,
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &schema)],
        &ReferenceData::default(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_library");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}

// ---------------------------------------------------------------------------
// Positive-complement collection operators
// ---------------------------------------------------------------------------

/// Evaluates a `variable_name`/`$required_variables` collection leaf
/// for `operator` against the given schema column names. Required
/// variables of LB are `[STUDYID, LBTESTCD]`.
fn required_collection_outcome(operator: &str, names: &[&str]) -> Option<CheckOutcome> {
    let yaml = rule_yaml(
        REQUIRED_OPS,
        REQUIRED_OUTCOME,
        &format!(
            "  all:\n    - name: variable_name\n      operator: {operator}\n      value: $required_variables\n"
        ),
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("lb.xpt", &lb_schema(names))],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    report.outcome()
}

/// `contains_all` fails when the schema covers every required
/// variable — partial coverage passes.
#[test]
fn collection_contains_all() {
    assert_eq!(
        required_collection_outcome("contains_all", &["STUDYID", "LBTESTCD", "LBORRES"]),
        Some(CheckOutcome::Fail)
    );
    assert_eq!(
        required_collection_outcome("contains_all", &["STUDYID", "LBORRES"]),
        Some(CheckOutcome::Pass)
    );
    assert_eq!(
        required_collection_outcome("contains_all", &["LBORRES"]),
        Some(CheckOutcome::Pass)
    );
}

/// `shares_at_least_one_element_with` fails when any required name
/// appears in the schema.
#[test]
fn collection_shares_at_least_one_element_with() {
    assert_eq!(
        required_collection_outcome("shares_at_least_one_element_with", &["STUDYID", "LBORRES"]),
        Some(CheckOutcome::Fail)
    );
    assert_eq!(
        required_collection_outcome("shares_at_least_one_element_with", &["LBORRES"]),
        Some(CheckOutcome::Pass)
    );
}

/// `shares_exactly_one_element_with` fails only for a single shared
/// distinct member — zero or two shared names pass.
#[test]
fn collection_shares_exactly_one_element_with() {
    assert_eq!(
        required_collection_outcome("shares_exactly_one_element_with", &["STUDYID", "LBORRES"]),
        Some(CheckOutcome::Fail)
    );
    assert_eq!(
        required_collection_outcome("shares_exactly_one_element_with", &["STUDYID", "LBTESTCD"]),
        Some(CheckOutcome::Pass)
    );
    assert_eq!(
        required_collection_outcome("shares_exactly_one_element_with", &["LBORRES"]),
        Some(CheckOutcome::Pass)
    );
}

/// `is_ordered_subset_of` fails when the schema order is an ordered
/// subsequence of the Library declaration order — a reversed pair
/// passes.
#[test]
fn collection_is_ordered_subset_of() {
    assert_eq!(
        required_collection_outcome("is_ordered_subset_of", &["STUDYID", "LBTESTCD"]),
        Some(CheckOutcome::Fail)
    );
    assert_eq!(
        required_collection_outcome("is_ordered_subset_of", &["STUDYID"]),
        Some(CheckOutcome::Fail)
    );
    assert_eq!(
        required_collection_outcome("is_ordered_subset_of", &["LBTESTCD", "STUDYID"]),
        Some(CheckOutcome::Pass)
    );
}

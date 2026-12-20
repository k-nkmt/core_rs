//! `Variable Metadata Check against Library Metadata`: the submitted
//! variable rows resolved against a loaded `LibraryMetadata` — the
//! CORE-900001 label-join and CORE-900002 dtype-join shapes over a
//! small real-shaped SDTMIG/model pair, plus the IG/model/class
//! lookup order, `--` wildcard, missing inputs, and the direct
//! `Plan::collect_library_variables` path.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::{DataType, Field, Schema};
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, ExecutionStatus, LibraryMetadata, Operand,
    OutputValue, Plan, ReferenceData, Rule, Sensitivity, evaluate_rule_on_submission,
    evaluate_rule_on_submission_with_references,
};
use std::collections::HashMap;
use std::sync::Arc;

fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("a metadata projection must not load a table")
}

fn rule_yaml(sensitivity: &str, outcome: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: LIBTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Variable Metadata Check against Library Metadata\n\
         Sensitivity: {sensitivity}\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {outcome}\
         Check:\n{check}"
    )
}

/// A small real-shaped SDTMIG: EC under Interventions (ECDOSE,
/// ECROUTE labelled "Route of Administration") and LB under Findings
/// (VISITNUM declared `Num`).
const IG_JSON: &str = r#"{
    "version": "3.4",
    "_links": {
        "self": {"href": "/mdr/sdtmig/3-4"},
        "model": {"href": "/mdr/sdtm/2-0"}
    },
    "classes": [
        {
            "name": "Interventions",
            "ordinal": "1",
            "datasets": [
                {
                    "name": "EC",
                    "ordinal": "1",
                    "datasetVariables": [
                        {"name": "ECDOSE", "ordinal": "1", "label": "Dose", "simpleDatatype": "Num"},
                        {
                            "name": "ECROUTE",
                            "ordinal": "2",
                            "label": "Route of Administration",
                            "simpleDatatype": "Char",
                            "role": "Variable Qualifier",
                            "core": "Exp"
                        }
                    ]
                }
            ]
        },
        {
            "name": "Findings",
            "ordinal": "2",
            "datasets": [
                {
                    "name": "LB",
                    "ordinal": "1",
                    "datasetVariables": [
                        {
                            "name": "VISITNUM",
                            "ordinal": "1",
                            "label": "Visit Number",
                            "simpleDatatype": "Num",
                            "role": "Topic",
                            "core": "Req"
                        },
                        {
                            "name": "VISITDY",
                            "ordinal": "2",
                            "label": "Planned Study Day of Visit",
                            "simpleDatatype": "Num"
                        }
                    ]
                }
            ]
        }
    ]
}"#;

/// The linked model: Findings carries the `--SEQ` class variable and
/// `General Observations` carries an Identifier and a non-adopted
/// role.
const MODEL_JSON: &str = r#"{
    "version": "2.0",
    "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
    "classes": [
        {
            "name": "Findings",
            "ordinal": "1",
            "classVariables": [
                {
                    "name": "--SEQ",
                    "ordinal": "1",
                    "label": "Sequence Number",
                    "simpleDatatype": "Num",
                    "role": "Identifier"
                }
            ]
        },
        {
            "name": "General Observations",
            "ordinal": "2",
            "classVariables": [
                {"name": "--GRPID", "ordinal": "1", "role": "Identifier"},
                {"name": "--OVAL", "ordinal": "2", "role": "Result Qualifier"}
            ]
        }
    ]
}"#;

fn library() -> Arc<LibraryMetadata> {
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

/// A `domain`-tagged schema whose fields carry `(name, dtype,
/// label)`.
fn variable_schema(domain: &str, fields: &[(&str, DataType, Option<&str>)]) -> Arc<Schema> {
    Arc::new(
        Schema::new(
            fields
                .iter()
                .map(|(name, data_type, label)| {
                    let field = Field::new(*name, data_type.clone(), true);
                    match label {
                        Some(label) => field.with_metadata(HashMap::from([(
                            "label".to_string(),
                            label.to_string(),
                        )])),
                        None => field,
                    }
                })
                .collect::<Vec<_>>(),
        )
        .with_metadata(HashMap::from([("domain".to_string(), domain.to_string())])),
    )
}

/// The CORE-900001 `all` body: joined, library-labelled rows whose
/// submitted and library labels disagree.
const CORE_398_CHECK: &str = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: library_variable_name\n    - name: library_variable_label\n      operator: non_empty\n    - name: variable_label\n      operator: not_equal_to\n      value: library_variable_label\n";

const CORE_398_OUTCOME: &str = "Outcome:\n  Message: label mismatch\n  Output Variables: [variable_name, variable_label, library_variable_label]\n";

/// The CORE-900002 `all` body: joined rows whose submitted `Char`/
/// `Num` dtype disagrees with the library's.
const CORE_1082_CHECK: &str = "  all:\n    - name: variable_data_type\n      operator: not_equal_to\n      value: library_variable_data_type\n";

const CORE_1082_OUTCOME: &str = "Outcome:\n  Message: dtype mismatch\n  Output Variables: [variable_name, variable_data_type, library_variable_data_type]\n";

/// The CORE-900001 shape under `Sensitivity: Dataset` — the EC
/// schema labels `ECROUTE` differently from the library, so one
/// dataset finding carries the mismatch at schema position 1.
#[test]
fn library_label_join_reports_dataset_finding() {
    let yaml = rule_yaml("Dataset", CORE_398_OUTCOME, CORE_398_CHECK);
    let schema = variable_schema(
        "EC",
        &[
            ("ECDOSE", DataType::Float64, Some("Dose")),
            ("ECROUTE", DataType::Utf8, Some("Route of Something")),
            ("ECDODGE", DataType::Utf8, Some("Dodge")),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ec.xpt")
            .with_schema(&schema)
            .with_domain("EC")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ec.xpt");

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.variable_findings().len(), 1);
    let variable = &finding.variable_findings()[0];
    assert_eq!(variable.variable_name(), "ECROUTE");
    assert_eq!(variable.variable_order_number(), 2);
    let values: Vec<&OutputValue> = variable
        .values()
        .iter()
        .map(|value| value.value())
        .collect();
    assert_eq!(
        values,
        [
            &OutputValue::Text("ECROUTE".into()),
            &OutputValue::Text("Route of Something".into()),
            &OutputValue::Text("Route of Administration".into()),
        ]
    );

    // The same schema with the matching library label passes.
    let schema = variable_schema(
        "EC",
        &[("ECROUTE", DataType::Utf8, Some("Route of Administration"))],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ec.xpt")
            .with_schema(&schema)
            .with_domain("EC")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ec.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

/// The same check through the code-built `Rule` factory — a column
/// comparison over the projected names.
#[test]
fn code_built_library_check_matches_yaml() {
    let check = Plan::all([
        eq_name("variable_name", "library_variable_name"),
        Plan::non_empty("library_variable_label"),
        Plan::not_equal_to(
            Column::Name("variable_label".to_string()),
            Operand::Column(Column::Name("library_variable_label".to_string())),
        ),
    ]);
    let rule =
        Rule::variable_metadata_against_library(check, "label mismatch", Sensitivity::Record)
            .with_output_variables(vec![
                "variable_name".to_string(),
                "variable_label".to_string(),
                "library_variable_label".to_string(),
            ]);
    let schema = variable_schema(
        "EC",
        &[("ECROUTE", DataType::Utf8, Some("Route of Something"))],
    );
    let report = rule
        .evaluate_on_submission_with_references(
            &[DatasetEntry::new("ec.xpt")
                .with_schema(&schema)
                .with_domain("EC")],
            &references(),
            &Budget::default(),
            never,
        )
        .unwrap();
    let report = select(report, "ec.xpt");
    let findings = report.variable_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].variable_name(), "ECROUTE");
}

/// The CORE-900002 shape under `Sensitivity: Record`: `VISITNUM`
/// submitted `Char` disagrees with the library's `Num`; an
/// unknown `LBDURATION` keeps null library attributes and also
/// fails the `not_equal_to`.
#[test]
fn library_dtype_join_reports_record_findings() {
    let yaml = rule_yaml("Record", CORE_1082_OUTCOME, CORE_1082_CHECK);
    let schema = variable_schema(
        "LB",
        &[
            ("VISITNUM", DataType::Utf8, None),
            ("LBDURATION", DataType::Utf8, None),
            ("VISITDY", DataType::Float64, None),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("lb.xpt")
            .with_schema(&schema)
            .with_domain("LB")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");

    let findings = report.variable_findings();
    assert_eq!(findings.len(), 2);
    // Schema order is preserved; the numeric VISITDY joins to the
    // library's `Num` and passes.
    assert_eq!(findings[0].variable_name(), "VISITNUM");
    assert_eq!(findings[0].variable_order_number(), 1);
    let first: Vec<&OutputValue> = findings[0]
        .values()
        .iter()
        .map(|value| value.value())
        .collect();
    assert_eq!(
        first,
        [
            &OutputValue::Text("VISITNUM".into()),
            &OutputValue::Text("Char".into()),
            &OutputValue::Text("Num".into()),
        ]
    );
    assert_eq!(findings[1].variable_name(), "LBDURATION");
    let second: Vec<&OutputValue> = findings[1]
        .values()
        .iter()
        .map(|value| value.value())
        .collect();
    assert_eq!(
        second,
        [
            &OutputValue::Text("LBDURATION".into()),
            &OutputValue::Text("Char".into()),
            &OutputValue::Null,
        ]
    );
}

/// A custom XY domain has no IG/model domain record: with a Findings
/// class the submitted `XYSEQ` joins through the model's `--SEQ`
/// wildcard, and the finding reports the submitted name plus the
/// wildcard's `Num` dtype.
#[test]
fn model_class_wildcard_resolves_custom_domain() {
    let yaml = rule_yaml("Record", CORE_1082_OUTCOME, CORE_1082_CHECK);
    let schema = variable_schema("XY", &[("XYSEQ", DataType::Utf8, None)]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("xy.xpt")
            .with_schema(&schema)
            .with_domain("XY")
            .with_class("Findings")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "xy.xpt");

    let findings = report.variable_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].variable_name(), "XYSEQ");
    let values: Vec<&OutputValue> = findings[0]
        .values()
        .iter()
        .map(|value| value.value())
        .collect();
    assert_eq!(
        values,
        [
            &OutputValue::Text("XYSEQ".into()),
            &OutputValue::Text("Char".into()),
            &OutputValue::Text("Num".into()),
        ]
    );
}

/// The same XYSEQ submitted numerically joins `--SEQ`'s `Num` and
/// passes; a non-observational class (or no class) leaves every
/// library attribute null, so the wildcard name is never resolved.
/// `Plan::empty` fails a row whose cell is empty, so `pass` marks a
/// resolved name.
#[test]
fn model_class_wildcard_lookup_order() {
    let numeric = variable_schema("XY", &[("XYSEQ", DataType::Int64, None)]);
    let outcome = Plan::empty("library_variable_name")
        .collect_library_variables(
            &numeric,
            "XY",
            Some("Findings"),
            &library(),
            &Budget::default(),
        )
        .unwrap();
    assert_eq!(tags(&outcome), ["pass"]);

    // The numeric XYSEQ matches `--SEQ`'s Num; a Utf8 XYSEQ is Char
    // vs Num and is flagged.
    let dtype_check = || {
        Plan::not_equal_to(
            Column::Name("variable_data_type".to_string()),
            Operand::Column(Column::Name("library_variable_data_type".to_string())),
        )
    };
    let outcome = dtype_check()
        .collect_library_variables(
            &numeric,
            "XY",
            Some("Findings"),
            &library(),
            &Budget::default(),
        )
        .unwrap();
    assert_eq!(tags(&outcome), ["pass"]);
    let text = variable_schema("XY", &[("XYSEQ", DataType::Utf8, None)]);
    let outcome = dtype_check()
        .collect_library_variables(
            &text,
            "XY",
            Some("Findings"),
            &library(),
            &Budget::default(),
        )
        .unwrap();
    assert_eq!(tags(&outcome), ["fail"]);

    // A non-observational class selects no model class, so the join
    // misses entirely.
    for class in [Some("Special Purpose"), None] {
        let outcome = Plan::empty("library_variable_name")
            .collect_library_variables(&numeric, "XY", class, &library(), &Budget::default())
            .unwrap();
        assert_eq!(tags(&outcome), ["fail"], "class {class:?}");
    }

    // Under a selected observational class, the General Observations
    // fallback adopts Identifier or Timing roles: `--GRPID` joins,
    // `--OVAL` does not. Without one — `None` or a non-observational
    // class — nothing resolves.
    let schema = variable_schema(
        "XY",
        &[
            ("XYGRPID", DataType::Utf8, None),
            ("XYOVAL", DataType::Utf8, None),
            ("XYBRTHDT", DataType::Utf8, None),
        ],
    );
    let outcome = Plan::empty("library_variable_name")
        .collect_library_variables(
            &schema,
            "XY",
            Some("Findings"),
            &library(),
            &Budget::default(),
        )
        .unwrap();
    assert_eq!(tags(&outcome), ["pass", "fail", "fail"]);
    for class in [None, Some("Special Purpose")] {
        let outcome = Plan::empty("library_variable_name")
            .collect_library_variables(&schema, "XY", class, &library(), &Budget::default())
            .unwrap();
        assert_eq!(tags(&outcome), ["fail", "fail", "fail"], "class {class:?}");
    }
}

/// A missing `LibraryMetadata` reference is `Incomplete` before the
/// schema is read; a missing schema or domain is `Incomplete` too —
/// all without touching the loader.
#[test]
fn missing_inputs_are_incomplete() {
    let yaml = rule_yaml("Record", CORE_1082_OUTCOME, CORE_1082_CHECK);
    let schema = variable_schema("LB", &[("VISITNUM", DataType::Float64, None)]);
    let entry = || {
        DatasetEntry::new("lb.xpt")
            .with_schema(&schema)
            .with_domain("LB")
    };

    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry()],
        &ReferenceData::default(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_library"));

    // Schema absent: the domain is supplied but the projection has
    // no schema.
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("lb.xpt").with_domain("LB")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_schema"));

    // Domain absent.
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
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("missing_attribute")
    );
}

/// A scope-excluded dataset reports `Skip` before any reference
/// resolution — the check runs without a library at all and the
/// loader is never called.
#[test]
fn scope_excludes_before_library() {
    let yaml = rule_yaml("Record", CORE_1082_OUTCOME, CORE_1082_CHECK).replace(
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]",
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [LB]",
    );
    let schema = variable_schema("EC", &[("ECROUTE", DataType::Utf8, Some("x"))]);
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ec.xpt")
            .with_schema(&schema)
            .with_domain("EC")],
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ec.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().map(|d| d.code), Some("out_of_scope"));
}

/// Library-joined variable rows consume any `(Set, TextList)`
/// producer, not only a Library-list operator: `minus` derives the
/// membership list here, `ECROUTE` alone is contained in it, and the
/// `$id` output projects that shared list beside the joined metadata
/// finding.
#[test]
fn minus_text_list_feeds_library_joined_membership_by_capability() {
    let outcome = "Outcome:\n  Message: filtered membership\n  Output Variables: [variable_name, $filtered]\n";
    let check = "  all:\n    - name: variable_name\n      operator: is_contained_by\n      value: $filtered\n";
    let yaml = rule_yaml("Record", outcome, check).replace(
        "Outcome:\n",
        "Operations:\n  - id: $library_order\n    operator: get_column_order_from_library\n  - id: $filtered\n    operator: minus\n    name: $library_order\n    subtract: [ECDOSE]\nOutcome:\n",
    );
    let schema = variable_schema(
        "EC",
        &[
            ("ECDOSE", DataType::Float64, None),
            ("ECROUTE", DataType::Utf8, None),
            ("ECDODGE", DataType::Utf8, None),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ec.xpt")
            .with_schema(&schema)
            .with_domain("EC")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ec.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.variable_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].variable_name(), "ECROUTE");
    let OutputValue::StringList(list) = findings[0].values()[1].value() else {
        panic!("the minus output is a shared string list");
    };
    assert_eq!(list.values(), &["ECROUTE".to_string()]);
}

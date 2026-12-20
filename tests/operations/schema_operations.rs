//! `variable_exists`, `variable_count`, `study_domains`, and
//! `get_column_order_from_dataset` — the standalone schema-result
//! APIs plus their adopted rule shapes: a `variable_exists` Boolean
//! inside a Domain Presence Check (the CORE-900001 shape) and a
//! `variable_count` integer bound into a Dataset-sensitivity Record
//! Data check (the CORE-900002 shape).

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, DomainCondition, ExecutionStatus,
    MetadataInputError, OutputValue, Plan, Rule, RuleOperation, Scope, Sensitivity,
    evaluate_rule_on_submission,
};
use std::cell::Cell;

// ---------------------------------------------------------------------------
// Standalone operations
// ---------------------------------------------------------------------------

#[test]
fn variable_exists_reads_schema_names() {
    let fields = schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("AETERM", DataType::Utf8, true),
    ]);
    let entry = DatasetEntry::new("ae")
        .with_domain("AE")
        .with_schema(&fields);
    assert_eq!(
        core_rs::operations::variable_exists(entry, "AETERM"),
        Ok(true)
    );
    assert_eq!(
        core_rs::operations::variable_exists(entry, "aeterm"),
        Ok(false)
    );
    assert_eq!(
        core_rs::operations::variable_exists(entry, "--TERM"),
        Ok(true)
    );
    assert_eq!(
        core_rs::operations::variable_exists(entry, "--USUBJID"),
        Ok(false)
    );

    // A `--` name needs the entry's domain; a domain-less entry
    // reports MissingDomain, a schema-less one MissingSchema.
    let no_domain = DatasetEntry::new("ae").with_schema(&fields);
    assert_eq!(
        core_rs::operations::variable_exists(no_domain, "--TERM"),
        Err(MetadataInputError::MissingDomain)
    );
    let no_schema = DatasetEntry::new("ae").with_domain("AE");
    assert_eq!(
        core_rs::operations::variable_exists(no_schema, "AETERM"),
        Err(MetadataInputError::MissingSchema)
    );
}

#[test]
fn variable_count_wildcard_and_literal() {
    let ae_fields = schema(&[("AEXLNKID", DataType::Utf8, true)]);
    let fa_fields = schema(&[("FALNKID", DataType::Utf8, true)]);
    let dm_fields = schema(&[("STUDYID", DataType::Utf8, true)]);
    let entries = [
        DatasetEntry::new("ae")
            .with_name("aex")
            .with_domain("AE")
            .with_schema(&ae_fields),
        DatasetEntry::new("fa")
            .with_name("FA")
            .with_domain("FA")
            .with_schema(&fa_fields),
        DatasetEntry::new("dm")
            .with_name("DM")
            .with_domain("DM")
            .with_schema(&dm_fields),
    ];
    // `--LNKID` expands per entry against the ASCII-uppercased
    // physical submission name — AEX and FA match, DM does not.
    assert_eq!(
        core_rs::operations::variable_count(&entries, Some("FA"), "--LNKID"),
        Ok(2)
    );
    // A domain-prefixed name strips to the same suffix wildcard —
    // ASCII-case-insensitively on the prefix.
    assert_eq!(
        core_rs::operations::variable_count(&entries, Some("FA"), "faLNKID"),
        Ok(2)
    );
    // An unrelated domain prefix stays a literal name; a literal
    // name counts without any domain at all.
    assert_eq!(
        core_rs::operations::variable_count(&entries, Some("AE"), "FALNKID"),
        Ok(1)
    );
    assert_eq!(
        core_rs::operations::variable_count(&entries, None, "STUDYID"),
        Ok(1)
    );
    // A wildcard needs each entry's submission name.
    let nameless = [DatasetEntry::new("xx").with_schema(&fa_fields)];
    assert_eq!(
        core_rs::operations::variable_count(&nameless, None, "--LNKID"),
        Err(MetadataInputError::MissingName)
    );
    // Every listed entry's schema is required.
    let no_schema = [
        DatasetEntry::new("fa")
            .with_name("FA")
            .with_schema(&fa_fields),
        DatasetEntry::new("ae").with_name("AEX").with_domain("AE"),
    ];
    assert_eq!(
        core_rs::operations::variable_count(&no_schema, Some("FA"), "--LNKID"),
        Err(MetadataInputError::MissingSchema)
    );
}

#[test]
fn study_domains_first_appearance() {
    let entries = [
        DatasetEntry::new("ae").with_domain("AE"),
        DatasetEntry::new("fa").with_domain("FA"),
        DatasetEntry::new("ae2").with_domain("AE"),
        DatasetEntry::new("empty").with_domain(""),
    ];
    let result = core_rs::operations::study_domains(&entries, &Budget::default()).unwrap();
    assert_eq!(
        result.values(),
        &["AE".to_string(), "FA".to_string(), "".to_string()][..]
    );

    let missing = [
        DatasetEntry::new("ae").with_domain("AE"),
        DatasetEntry::new("xx"),
    ];
    assert_eq!(
        core_rs::operations::study_domains(&missing, &Budget::default()),
        Err(MetadataInputError::MissingDomain)
    );
}

#[test]
fn column_order_from_schema() {
    let fields = schema(&[
        ("studyid", DataType::Utf8, true),
        ("faLNKID", DataType::Utf8, true),
        ("AEDTC", DataType::Utf8, true),
    ]);
    let result =
        core_rs::operations::get_column_order_from_dataset(&fields, &Budget::default()).unwrap();
    assert_eq!(
        result.values(),
        &[
            "STUDYID".to_string(),
            "FALNKID".to_string(),
            "AEDTC".to_string()
        ][..]
    );
}

// ---------------------------------------------------------------------------
// Domain Presence: `variable_exists` (the CORE-900001 shape)
// ---------------------------------------------------------------------------

/// A Domain Presence Check with a `variable_exists` operation — the
/// CORE-900001 shape: `MIDS` present on the target AND `TM` absent.
const DOMAIN_PRESENCE_VARIABLE_EXISTS: &str = r#"Core:
  Id: CORE-900001
  Version: "1"
  Status: Draft
Description: MIDS present but TM absent
Executability: Fully Executable
Authorities:
- Organization: CDISC
Rule Type: Domain Presence Check
Sensitivity: Dataset
Scope:
  Classes:
    Include: [ALL]
  Domains:
    Include: [ALL]
Outcome:
  Message: MIDS is present but TM is not
  Output Variables: [$MIDS_VARIABLE_PRESENT, TM]
Operations:
- id: $MIDS_VARIABLE_PRESENT
  operator: variable_exists
  name: MIDS
Check:
  all:
    - name: $MIDS_VARIABLE_PRESENT
      operator: equal_to
      value: true
    - name: TM
      operator: not_exists
"#;

/// A panic loader — Domain Presence never fetches a table.
fn forbidden_loader(
    calls: &Cell<usize>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + '_ {
    move |id| {
        calls.set(calls.get() + 1);
        panic!("Domain Presence must not fetch tables (called for {id})")
    }
}

/// Scalar output triples `(name, value, source_dataset_id)`.
fn scalars(report: &core_rs::RuleReport) -> Vec<(String, OutputValue, Option<String>)> {
    report
        .dataset_finding()
        .expect("a dataset finding")
        .scalar_values()
        .iter()
        .map(|value| {
            (
                value.name().to_string(),
                match value.value() {
                    OutputValue::Text(text) => OutputValue::Text(text.clone()),
                    OutputValue::Int64(number) => OutputValue::Int64(*number),
                    OutputValue::Boolean(boolean) => OutputValue::Boolean(*boolean),
                    OutputValue::Null => OutputValue::Null,
                    other => panic!("unexpected output value {other:?}"),
                },
                value.source_dataset_id().map(str::to_string),
            )
        })
        .collect()
}

/// The built counterpart of `DOMAIN_PRESENCE_VARIABLE_EXISTS`.
fn domain_presence_rule() -> Rule {
    Rule::domain_presence(
        DomainCondition::all([
            DomainCondition::operation_equals("$MIDS_VARIABLE_PRESENT", true),
            DomainCondition::not_exists("TM"),
        ]),
        "MIDS is present but TM is not",
    )
    .with_id("CORE-900001")
    .with_output_variables(vec!["$MIDS_VARIABLE_PRESENT".to_string(), "TM".to_string()])
    .with_operations(vec![RuleOperation::variable_exists(
        "$MIDS_VARIABLE_PRESENT",
        "MIDS",
    )])
}

/// The inventory for the CORE-900001 shape: `ae-id` carries MIDS.
fn mids_entries<'a>(ae_fields: &'a arrow_schema::Schema) -> [DatasetEntry<'a>; 1] {
    [DatasetEntry::new("ae-id")
        .with_domain("AE")
        .with_class("FINDINGS")
        .with_file_name("ae.xpt")
        .with_schema(ae_fields)]
}

#[test]
fn domain_presence_variable_exists_fails() {
    let ae_fields = schema(&[
        ("MIDS", DataType::Utf8, true),
        ("AETERM", DataType::Utf8, true),
    ]);
    let entries = mids_entries(&ae_fields);
    let calls = Cell::new(0);
    let report = select(
        evaluate_rule_on_submission(
            DOMAIN_PRESENCE_VARIABLE_EXISTS,
            &entries,
            &Budget::default(),
            forbidden_loader(&calls),
        )
        .unwrap(),
        "ae-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        scalars(&report),
        vec![
            (
                "$MIDS_VARIABLE_PRESENT".to_string(),
                OutputValue::Boolean(true),
                Some("ae-id".to_string()),
            ),
            ("TM".to_string(), OutputValue::Null, None),
        ]
    );
    assert_eq!(calls.get(), 0);
}

#[test]
fn domain_presence_variable_exists_matches_built() {
    let ae_fields = schema(&[("MIDS", DataType::Utf8, true)]);
    let entries = mids_entries(&ae_fields);
    let calls = Cell::new(0);
    let report = select(
        domain_presence_rule()
            .evaluate_on_submission(&entries, &Budget::default(), forbidden_loader(&calls))
            .unwrap(),
        "ae-id",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        scalars(&report),
        vec![
            (
                "$MIDS_VARIABLE_PRESENT".to_string(),
                OutputValue::Boolean(true),
                Some("ae-id".to_string()),
            ),
            ("TM".to_string(), OutputValue::Null, None),
        ]
    );
    assert_eq!(calls.get(), 0);
}

#[test]
fn domain_presence_variable_exists_passes() {
    // The column is absent — the `equal_to` leaf fails and no
    // finding is raised.
    let ae_fields = schema(&[("AETERM", DataType::Utf8, true)]);
    let entries = mids_entries(&ae_fields);
    let calls = Cell::new(0);
    let report = select(
        evaluate_rule_on_submission(
            DOMAIN_PRESENCE_VARIABLE_EXISTS,
            &entries,
            &Budget::default(),
            forbidden_loader(&calls),
        )
        .unwrap(),
        "ae-id",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());
    assert_eq!(calls.get(), 0);
}

#[test]
fn domain_presence_variable_exists_errors() {
    // The target schema is absent — incomplete before any load.
    let entries = [DatasetEntry::new("ae-id")
        .with_domain("AE")
        .with_class("FINDINGS")
        .with_file_name("ae.xpt")];
    let calls = Cell::new(0);
    let report = select(
        evaluate_rule_on_submission(
            DOMAIN_PRESENCE_VARIABLE_EXISTS,
            &entries,
            &Budget::default(),
            forbidden_loader(&calls),
        )
        .unwrap(),
        "ae-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().unwrap().code,
        "missing_schema".to_string()
    );
    assert_eq!(calls.get(), 0);

    // A `--` name on a domain-less entry is missing the domain.
    let yaml = DOMAIN_PRESENCE_VARIABLE_EXISTS.replace("name: MIDS", "name: --MIDS");
    let fields = schema(&[("MIDS", DataType::Utf8, true)]);
    let entries = [DatasetEntry::new("ae-id").with_schema(&fields)];
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &entries,
            &Budget::default(),
            forbidden_loader(&calls),
        )
        .unwrap(),
        "ae-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().unwrap().code,
        "missing_attribute".to_string()
    );
    assert_eq!(calls.get(), 0);
}

#[test]
fn domain_presence_explicit_source() {
    // `domain: DM` reads the variable off the DM entry, not the
    // target.
    let yaml =
        DOMAIN_PRESENCE_VARIABLE_EXISTS.replace("  name: MIDS", "  name: MIDS\n  domain: DM");
    let dm_fields = schema(&[("MIDS", DataType::Utf8, true)]);
    let empty_fields = schema(&[]);
    let entries = [
        DatasetEntry::new("ae-id")
            .with_domain("AE")
            .with_class("FINDINGS")
            .with_file_name("ae.xpt")
            .with_schema(&empty_fields),
        DatasetEntry::new("dm-id")
            .with_domain("DM")
            .with_class("SPECIAL PURPOSE")
            .with_file_name("dm.xpt")
            .with_schema(&dm_fields),
    ];
    let calls = Cell::new(0);
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &entries,
            &Budget::default(),
            forbidden_loader(&calls),
        )
        .unwrap(),
        "ae-id",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(scalars(&report)[0].2, Some("dm-id".to_string()));
    assert_eq!(calls.get(), 0);

    // The same rule with no DM entry — the source does not resolve.
    let entries = &entries[..1];
    let report = select(
        evaluate_rule_on_submission(&yaml, entries, &Budget::default(), forbidden_loader(&calls))
            .unwrap(),
        "ae-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().unwrap().code,
        "unresolved_reference".to_string()
    );
    assert_eq!(calls.get(), 0);
}

#[test]
fn domain_presence_projects_schema_count_without_loading() {
    let yaml = DOMAIN_PRESENCE_VARIABLE_EXISTS
        .replace("variable_exists", "variable_count")
        .replace(
            "    - name: $MIDS_VARIABLE_PRESENT\n      operator: equal_to\n      value: true\n",
            "    - name: TM\n      operator: not_exists\n",
        );
    let ae_fields = schema(&[("MIDS", DataType::Utf8, true)]);
    let entries = mids_entries(&ae_fields);
    let calls = Cell::new(0);
    let submission = evaluate_rule_on_submission(
        &yaml,
        &entries,
        &Budget::default(),
        forbidden_loader(&calls),
    )
    .unwrap();
    let report = select(submission, "ae-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        scalars(&report),
        vec![
            (
                "$MIDS_VARIABLE_PRESENT".to_string(),
                OutputValue::Int64(1),
                None,
            ),
            ("TM".to_string(), OutputValue::Null, None),
        ]
    );
    assert_eq!(calls.get(), 0);
}

#[test]
fn domain_presence_reference_inputs_preflight_before_evaluation() {
    let yaml = DOMAIN_PRESENCE_VARIABLE_EXISTS.replace(
        "  operator: variable_exists
  name: MIDS",
        "  operator: domain_is_custom",
    );
    let fields = schema(&[("AETERM", DataType::Utf8, true)]);
    let entries = [DatasetEntry::new("ae-id")
        .with_domain("AE")
        .with_class("FINDINGS")
        .with_schema(&fields)];
    let calls = Cell::new(0);
    let report = select(
        evaluate_rule_on_submission(
            &yaml,
            &entries,
            &Budget::default(),
            forbidden_loader(&calls),
        )
        .unwrap(),
        "ae-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_library"));
    assert_eq!(
        report.diagnostic().and_then(|d| d.path.as_deref()),
        Some("Operations[0]")
    );
    assert_eq!(calls.get(), 0);
}

// ---------------------------------------------------------------------------
// Record Data: `variable_count` (the CORE-900002 shape)
// ---------------------------------------------------------------------------

/// A Record Data rule with a `variable_count` operation — the
/// CORE-900002 shape: `--LNKID` present on the target but counted in
/// fewer than two datasets.
const VARIABLE_COUNT_RULE: &str = r#"Core:
  Id: CORE-900002
  Version: "1"
  Status: Draft
Description: --LNKID present in one domain but not another
Executability: Fully Executable
Authorities:
- Organization: CDISC
Rule Type: Record Data
Sensitivity: Dataset
Scope:
  Classes:
    Include: [ALL]
  Domains:
    Include: [FA]
Outcome:
  Message: --LNKID is present in one domain but not present in another domain
  Output Variables: [--LNKID, $LNKID_variable_count]
Operations:
- id: $LNKID_variable_count
  operator: variable_count
  name: --LNKID
Check:
  all:
    - name: --LNKID
      operator: exists
    - name: $LNKID_variable_count
      operator: less_than
      value: 2
"#;

/// The built counterpart of `VARIABLE_COUNT_RULE`.
fn variable_count_rule() -> Rule {
    Rule::record_data(
        Plan::all([
            Plan::exists("--LNKID"),
            Plan::less_than(
                Column::Name("$LNKID_variable_count".to_string()),
                scalar_int64(Some(2)),
            ),
        ]),
        "--LNKID is present in one domain but not present in another domain",
        Sensitivity::Dataset,
    )
    .with_id("CORE-900002")
    .with_output_variables(vec![
        "--LNKID".to_string(),
        "$LNKID_variable_count".to_string(),
    ])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["ALL".to_string()])
            .with_domains_include(vec!["FA".to_string()]),
    )
    .with_operations(vec![RuleOperation::variable_count(
        "$LNKID_variable_count",
        "--LNKID",
    )])
}

/// FA (target, physical name FA) and AE (physical name AEX) entries,
/// both carrying their `LNKID` variable.
fn lnkid_entries<'a>(
    fa_fields: &'a arrow_schema::Schema,
    ae_fields: &'a arrow_schema::Schema,
) -> [DatasetEntry<'a>; 2] {
    [
        DatasetEntry::new("fa")
            .with_name("FA")
            .with_domain("FA")
            .with_class("FINDINGS")
            .with_file_name("fa.xpt")
            .with_schema(fa_fields),
        DatasetEntry::new("ae")
            .with_name("AEX")
            .with_domain("AE")
            .with_class("FINDINGS")
            .with_file_name("aex.xpt")
            .with_schema(ae_fields),
    ]
}

/// A loader returning the given batches; panics for any other id.
fn table_loader<'a>(
    tables: &'a std::collections::HashMap<String, Vec<RecordBatch>>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + 'a {
    move |id| Ok(tables.get(id).cloned())
}

fn fa_table() -> Vec<RecordBatch> {
    table(
        schema(&[
            ("FALNKID", DataType::Utf8, true),
            ("FASEQ", DataType::Int64, true),
        ]),
        vec![
            ("FALNKID", utf8(&[Some("link-value")])),
            ("FASEQ", int64(&[Some(1)])),
        ],
    )
}

#[test]
fn variable_count_counts_out_of_scope_entries() {
    // AE is outside the Scope (FA only) yet still counts: FALNKID and
    // AEXLNKID both declare the variable, so the check passes.
    let fa_fields = schema(&[
        ("FALNKID", DataType::Utf8, true),
        ("FASEQ", DataType::Int64, true),
    ]);
    let ae_fields = schema(&[("AEXLNKID", DataType::Utf8, true)]);
    let entries = lnkid_entries(&fa_fields, &ae_fields);
    let tables = std::collections::HashMap::from([("fa".to_string(), fa_table())]);
    let submission = evaluate_rule_on_submission(
        VARIABLE_COUNT_RULE,
        &entries,
        &Budget::default(),
        table_loader(&tables),
    )
    .unwrap();
    let report = select(submission, "fa");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

#[test]
fn variable_count_fails_below_threshold() {
    // AE declares no LNKID variable — the count is 1, the comparison
    // fails, and the finding carries the column and count outputs.
    let fa_fields = schema(&[
        ("FALNKID", DataType::Utf8, true),
        ("FASEQ", DataType::Int64, true),
    ]);
    let ae_fields = schema(&[("AEXOTHER", DataType::Utf8, true)]);
    let entries = lnkid_entries(&fa_fields, &ae_fields);
    let tables = std::collections::HashMap::from([("fa".to_string(), fa_table())]);
    let submission = evaluate_rule_on_submission(
        VARIABLE_COUNT_RULE,
        &entries,
        &Budget::default(),
        table_loader(&tables),
    )
    .unwrap();
    let report = select(submission, "fa");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    let column: Vec<(String, String)> = finding
        .values()
        .iter()
        .map(|value| (value.name().to_string(), value.value().to_string()))
        .collect();
    assert_eq!(
        column,
        vec![("FALNKID".to_string(), "link-value".to_string())]
    );
    let counts: Vec<(String, OutputValue)> = finding
        .scalar_values()
        .iter()
        .map(|value| {
            (
                value.name().to_string(),
                match value.value() {
                    OutputValue::Int64(number) => OutputValue::Int64(*number),
                    other => panic!("unexpected output value {other:?}"),
                },
            )
        })
        .collect();
    assert_eq!(
        counts,
        vec![("$LNKID_variable_count".to_string(), OutputValue::Int64(1))]
    );
}

#[test]
fn variable_count_missing_schema_is_incomplete_before_load() {
    // AE carries no schema — the count reports incomplete and the
    // FA table is never touched.
    let fa_fields = schema(&[("FALNKID", DataType::Utf8, true)]);
    let entries = [
        DatasetEntry::new("fa")
            .with_name("FA")
            .with_domain("FA")
            .with_class("FINDINGS")
            .with_schema(&fa_fields),
        DatasetEntry::new("ae").with_name("AEX").with_domain("AE"),
    ];
    let calls = Cell::new(0);
    let submission = evaluate_rule_on_submission(
        VARIABLE_COUNT_RULE,
        &entries,
        &Budget::default(),
        forbidden_loader(&calls),
    )
    .unwrap();
    let report = select(submission, "fa");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().unwrap().code,
        "missing_schema".to_string()
    );
    assert_eq!(calls.get(), 0);
}

#[test]
fn variable_count_matches_built() {
    let fa_fields = schema(&[
        ("FALNKID", DataType::Utf8, true),
        ("FASEQ", DataType::Int64, true),
    ]);
    let ae_fields = schema(&[("AEXOTHER", DataType::Utf8, true)]);
    let entries = lnkid_entries(&fa_fields, &ae_fields);
    let tables = std::collections::HashMap::from([("fa".to_string(), fa_table())]);
    let submission = variable_count_rule()
        .evaluate_on_submission(&entries, &Budget::default(), table_loader(&tables))
        .unwrap();
    let report = select(submission, "fa");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    let counts: Vec<(String, i64)> = finding
        .scalar_values()
        .iter()
        .filter_map(|value| match value.value() {
            OutputValue::Int64(number) => Some((value.name().to_string(), *number)),
            _ => None,
        })
        .collect();
    assert_eq!(counts, vec![("$LNKID_variable_count".to_string(), 1)]);
}

#[test]
fn variable_count_and_minus_report_typed_scalar_outputs() {
    let yaml = VARIABLE_COUNT_RULE
        .replace(
            "  Output Variables: [--LNKID, $LNKID_variable_count]",
            "  Output Variables: [$missing, $LNKID_variable_count]",
        )
        .replace(
            "Operations:",
            "Operations:\n- id: $distinct\n  operator: distinct\n  name: FALNKID\n- id: $missing\n  operator: minus\n  name: [EGBLIND, EGCTMON]\n  subtract: $distinct",
        );
    let fa_fields = schema(&[
        ("FALNKID", DataType::Utf8, true),
        ("FASEQ", DataType::Int64, true),
    ]);
    let ae_fields = schema(&[("AEXOTHER", DataType::Utf8, true)]);
    let entries = lnkid_entries(&fa_fields, &ae_fields);
    let batches = table(
        schema(&[
            ("FALNKID", DataType::Utf8, true),
            ("FASEQ", DataType::Int64, true),
        ]),
        vec![
            ("FALNKID", utf8(&[Some("EGBLIND"), Some("link-value")])),
            ("FASEQ", int64(&[Some(1), Some(2)])),
        ],
    );
    let calls = Cell::new(0);
    let submission = evaluate_rule_on_submission(&yaml, &entries, &Budget::default(), |id| {
        calls.set(calls.get() + 1);
        assert_eq!(id, "fa");
        Ok::<_, String>(Some(batches.clone()))
    })
    .unwrap();
    let report = select(submission, "fa");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    assert!(finding.failing_rows().is_empty());
    let values = finding.scalar_values();
    assert_eq!(values.len(), 2);
    assert_eq!(values[0].name(), "$missing");
    let OutputValue::StringList(list) = values[0].value() else {
        panic!("$missing is a string list")
    };
    assert_eq!(list.values(), &["EGCTMON"]);
    assert_eq!(values[0].source_dataset_id(), Some("fa"));
    assert_eq!(values[1].name(), "$LNKID_variable_count");
    assert_eq!(values[1].value(), &OutputValue::Int64(1));
    assert_eq!(values[1].source_dataset_id(), None);
    assert_eq!(calls.get(), 1);
}

fn record_inventory_rule(operations: &str) -> String {
    format!(
        r#"Core:
  Id: INVTEST
  Version: "1"
  Status: Draft
Description: inventory preflight
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Dataset
Scope:
  Classes:
    Include: [ALL]
  Domains:
    Include: [FA]
Operations:
{operations}Outcome:
  Message: inventory preflight
Check:
  all:
    - name: --LNKID
      operator: exists
"#,
        operations = operations
    )
}

fn inventory_entries<'a>(fa_fields: &'a arrow_schema::Schema) -> [DatasetEntry<'a>; 2] {
    [
        DatasetEntry::new("fa")
            .with_name("FA")
            .with_domain("FA")
            .with_class("FINDINGS")
            .with_schema(fa_fields),
        DatasetEntry::new("bad").with_domain("XX"),
    ]
}

fn counting_fa_loader<'a>(
    tables: &'a std::collections::HashMap<String, Vec<RecordBatch>>,
    calls: &'a Cell<usize>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + 'a {
    move |id| {
        calls.set(calls.get() + 1);
        Ok(tables.get(id).cloned())
    }
}

/// Inventory-backed inputs preflight per target before the target table
/// load, while the reference phase still precedes the inventory/schema
/// phase even when the inventory operation is declared first.
#[test]
fn record_data_inventory_preflight_precedes_load_and_follows_reference_phase() {
    let fa_fields = schema(&[
        ("FALNKID", DataType::Utf8, true),
        ("FASEQ", DataType::Int64, true),
    ]);
    let tables = std::collections::HashMap::from([("fa".to_string(), fa_table())]);
    let entries = inventory_entries(&fa_fields);

    let names_only = record_inventory_rule(
        "- id: $names
  operator: dataset_names
",
    );
    let calls = Cell::new(0);
    let submission = evaluate_rule_on_submission(
        &names_only,
        &entries,
        &Budget::default(),
        counting_fa_loader(&tables, &calls),
    )
    .unwrap();
    let report = select(submission, "fa");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("missing_attribute")
    );
    assert_eq!(
        report.diagnostic().and_then(|d| d.path.as_deref()),
        Some("Operations[0]")
    );
    assert_eq!(calls.get(), 0);

    let names_then_reference = record_inventory_rule(
        "- id: $names
  operator: dataset_names
- id: $custom
  operator: domain_is_custom
",
    );
    let calls = Cell::new(0);
    let submission = evaluate_rule_on_submission(
        &names_then_reference,
        &entries,
        &Budget::default(),
        counting_fa_loader(&tables, &calls),
    )
    .unwrap();
    let report = select(submission, "fa");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_library"));
    assert_eq!(
        report.diagnostic().and_then(|d| d.path.as_deref()),
        Some("Operations[1]")
    );
    assert_eq!(calls.get(), 0);
}

/// Inventory and schema input failures form one declaration-ordered
/// phase rather than two kind-ordered passes.
#[test]
fn inventory_schema_operation_inputs_follow_declaration_order() {
    let fa_fields = schema(&[("FALNKID", DataType::Utf8, true)]);
    let tables = std::collections::HashMap::from([("fa".to_string(), fa_table())]);
    let entries = inventory_entries(&fa_fields);
    let count = "- id: $count
  operator: variable_count
  name: STUDYID
";
    let names = "- id: $names
  operator: dataset_names
";
    for (operations, expected) in [
        (format!("{count}{names}"), "missing_schema"),
        (format!("{names}{count}"), "missing_attribute"),
    ] {
        let yaml = record_inventory_rule(&operations);
        let calls = Cell::new(0);
        let submission = evaluate_rule_on_submission(
            &yaml,
            &entries,
            &Budget::default(),
            counting_fa_loader(&tables, &calls),
        )
        .unwrap();
        let report = select(submission, "fa");
        assert_eq!(report.status(), ExecutionStatus::Incomplete);
        assert_eq!(report.diagnostic().map(|d| d.code), Some(expected));
        assert_eq!(
            report.diagnostic().and_then(|d| d.path.as_deref()),
            Some("Operations[0]")
        );
        assert_eq!(calls.get(), 0);
    }
}

// ---------------------------------------------------------------------------
// Record Data: ungrouped set membership under Dataset sensitivity
// ---------------------------------------------------------------------------

/// An ungrouped `is_not_contained_by` over a `study_domains` result
/// selects the same failing rows under Record and Dataset
/// sensitivity — Dataset is reporting granularity, not a separate
/// verdict. Both the YAML and built rules run.
#[test]
fn ungrouped_set_membership_uses_requested_finding_grain() {
    let batches = table(
        schema(&[("RDOMAIN", DataType::Utf8, true)]),
        vec![("RDOMAIN", utf8(&[Some("AE"), Some("ZZ"), Some("YY")]))],
    );
    let entries = [DatasetEntry::new("ae").with_domain("AE")];
    for (sensitivity, label) in [
        (Sensitivity::Record, "Record"),
        (Sensitivity::Dataset, "Dataset"),
    ] {
        let built = Rule::record_data(
            Plan::all([Plan::is_not_contained_by_operation(
                "RDOMAIN", "$domains", false,
            )]),
            "unknown domain",
            sensitivity,
        )
        .with_operations(vec![RuleOperation::study_domains("$domains")]);
        let yaml = format!(
            "Core:\n  Id: TST01\n  Version: \"1\"\n  Status: Draft\n\
             Description: unknown domain\n\
             Executability: Fully Executable\n\
             Authorities:\n  - Organization: CDISC\n\
             Rule Type: Record Data\n\
             Sensitivity: {label}\n\
             Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
             Outcome:\n  Message: unknown domain\n\
             Operations:\n- id: $domains\n  operator: study_domains\n\
             Check:\n  all:\n    - name: RDOMAIN\n      operator: is_not_contained_by\n      value: $domains\n"
        );
        let load = |_: &str| Ok::<_, String>(Some(batches.clone()));
        for result in [
            evaluate_rule_on_submission(&yaml, &entries, &Budget::default(), load).unwrap(),
            built
                .evaluate_on_submission(&entries, &Budget::default(), load)
                .unwrap(),
        ] {
            assert_eq!(
                result.status(),
                ExecutionStatus::Succeeded,
                "{label}: {:?}",
                result.diagnostic()
            );
            let report = &result.reports()[0];
            assert_eq!(report.status(), ExecutionStatus::Succeeded, "{label}");
            assert_eq!(report.outcome(), Some(CheckOutcome::Fail), "{label}");
            match sensitivity {
                Sensitivity::Record => {
                    let rows: Vec<usize> = report
                        .record_findings()
                        .iter()
                        .map(|finding| finding.origin().global_row)
                        .collect();
                    assert_eq!(rows, [1, 2], "{label}");
                    assert!(report.dataset_finding().is_none(), "{label}");
                }
                _ => {
                    assert!(report.record_findings().is_empty(), "{label}");
                    let rows: Vec<usize> = report
                        .dataset_finding()
                        .expect("a dataset finding")
                        .failing_rows()
                        .iter()
                        .map(|row| row.global_row)
                        .collect();
                    assert_eq!(rows, [1, 2], "{label}");
                }
            }
        }
    }
}

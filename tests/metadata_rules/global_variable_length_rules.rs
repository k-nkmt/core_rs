//! `Global Value Check with Variable Metadata` (CORE-900001,
//! verbatim): every scope-eligible dataset's schema fields project
//! into the `(variable_name, variable_data_type, variable_length,
//! variable_max_value_length)` summary; the three adopted
//! `Operations` fold over *all* eligible summaries, and each
//! source's summary rows evaluate against the submission-global
//! `$id` columns. `Sensitivity: Group` reports one group per
//! failed variable — the `Grouping_Variables` key carries the
//! variable name plus the `dataset_name`/`filter_by_dataset`
//! attribution, and contributors are `VariableFinding`s, never
//! physical rows. A missing or schema-mismatched eligible input
//! poisons the global aggregates for every eligible report.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::{DataType, Field, Schema};
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, DatasetKind, ExecutionStatus, NamedOutputValue,
    OutputValue, RuleReport, SubmissionReport, evaluate_rule_on_submission,
};
use std::collections::HashMap;
use std::sync::Arc;

const GLOBAL_LENGTH_RULE: &str =
    include_str!("../fixtures/global_variable_length/global_variable_length.yaml");

/// A nullable `Utf8` field carrying `length` metadata when given.
fn field(name: &str, length: Option<&str>) -> Field {
    let field = Field::new(name, DataType::Utf8, true);
    match length {
        Some(length) => {
            field.with_metadata(HashMap::from([("length".to_string(), length.to_string())]))
        }
        None => field,
    }
}

/// A `(schema, one batch)` pair whose columns are `Utf8` cells per
/// field.
fn sourced(fields: Vec<Field>, columns: Vec<Vec<Option<&str>>>) -> (Arc<Schema>, Vec<RecordBatch>) {
    let schema = Arc::new(Schema::new(fields));
    let arrays = columns.into_iter().map(|cells| utf8(&cells)).collect();
    let batch = RecordBatch::try_new(schema.clone(), arrays).expect("test batch");
    (schema, vec![batch])
}

/// An eligible `Regular` entry.
fn entry<'a>(id: &'a str, name: &'a str, domain: &'a str, schema: &'a Schema) -> DatasetEntry<'a> {
    DatasetEntry::new(id)
        .with_name(name)
        .with_domain(domain)
        .with_kind(DatasetKind::Regular)
        .with_schema(schema)
}

/// A loader keyed by dataset id; a `SUPP--`-excluded entry must
/// never be requested.
fn loader(
    tables: HashMap<&'static str, Vec<RecordBatch>>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> {
    move |id| {
        if id.contains("supp") {
            panic!("a scope-excluded dataset is never loaded");
        }
        Ok(tables.get(id).cloned())
    }
}

/// One report selected by dataset id.
fn report<'a>(submission: &'a SubmissionReport, id: &str) -> &'a RuleReport {
    submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == id)
        .expect("a report for the selected dataset")
}

/// A named output's text cell.
fn text<'a>(outputs: &'a [NamedOutputValue], name: &str) -> &'a str {
    match outputs.iter().find(|output| output.name() == name) {
        Some(output) => match output.value() {
            OutputValue::Text(text) => text,
            other => panic!("expected a text cell for {name}, found {other:?}"),
        },
        None => panic!("no output named {name}"),
    }
}

/// A named output's `Int64` cell — `None` for a null.
fn int(outputs: &[NamedOutputValue], name: &str) -> Option<i64> {
    match outputs.iter().find(|output| output.name() == name) {
        Some(output) => match output.value() {
            OutputValue::Int64(value) => Some(*value),
            OutputValue::Null => None,
            other => panic!("expected an Int64 cell for {name}, found {other:?}"),
        },
        None => panic!("no output named {name}"),
    }
}

/// CORE-900001 verbatim over two eligible `Regular` datasets plus
/// one `SUPP--`-excluded entry whose loader must never run.
///
/// `STUDYID` declares length 3 in SV and 9 in TV (global max 9 /
/// min 3 → the first `any` leaf fails) and measures 4 characters
/// across TV's two batches — a multi-byte cell counts Unicode
/// scalars. `SVZERO` declares `length: "0"` (a real `0`, distinct
/// from absent metadata) and measures 0 → `variable_length != 1`
/// fails. `SVNOLEN` declares no length at all — its null
/// `variable_length` also satisfies `!= 1`, but its `$global_*`
/// outputs stay `Null` where `SVZERO`'s are `Int64(0)` — the
/// `0`/null distinction. `TVLOCAL` declares 1 and measures 0 →
/// `1 != 1` is false → pass.
#[test]
fn global_length_evaluation() {
    let (sv_schema, sv_batches) = sourced(
        vec![
            field("STUDYID", Some("3")),
            field("SVZERO", Some("0")),
            field("SVNOLEN", None),
        ],
        vec![
            vec![Some("S01"), Some("S02")],
            vec![Some(""), Some("")],
            vec![Some(""), Some("")],
        ],
    );
    let tv_schema = Arc::new(Schema::new(vec![
        field("STUDYID", Some("9")),
        field("TVLOCAL", Some("1")),
    ]));
    let tv_batches = vec![
        RecordBatch::try_new(
            tv_schema.clone(),
            vec![utf8(&[Some("S1")]), utf8(&[Some("")])],
        )
        .expect("batch"),
        RecordBatch::try_new(
            tv_schema.clone(),
            // A 4-scalar multi-byte cell folds the measured max to 4.
            vec![utf8(&[Some("SÜXY")]), utf8(&[Some("")])],
        )
        .expect("batch"),
    ];

    let entries = [
        entry("sv-id", "SV", "SV", &sv_schema),
        entry("tv-id", "TV", "TV", &tv_schema),
        DatasetEntry::new("suppae-id")
            .with_name("SUPPAE")
            .with_domain("SUPPAE")
            .with_kind(DatasetKind::Supplemental)
            .with_parent_domain("AE"),
    ];
    let tables = HashMap::from([("sv-id", sv_batches), ("tv-id", tv_batches)]);
    let submission = evaluate_rule_on_submission(
        GLOBAL_LENGTH_RULE,
        &entries,
        &Budget::default(),
        loader(tables.clone()),
    )
    .expect("evaluation");
    assert_eq!(submission.reports().len(), 3);

    let sv = report(&submission, "sv-id");
    assert_eq!(sv.outcome(), Some(CheckOutcome::Fail));
    assert!(sv.diagnostic().is_none());
    let groups = sv.group_findings();
    assert_eq!(groups.len(), 3);

    let studyid = &groups[0];
    assert_eq!(text(studyid.key(), "variable_name"), "STUDYID");
    assert_eq!(text(studyid.key(), "dataset_name"), "SV");
    assert_eq!(text(studyid.key(), "filter_by_dataset"), "sv-id");
    // Schema-projection groups carry no physical rows — only the
    // failed variable.
    assert!(studyid.contributors().is_empty());
    assert_eq!(studyid.variable_contributors().len(), 1);
    let contributor = &studyid.variable_contributors()[0];
    assert_eq!(contributor.variable_name(), "STUDYID");
    assert_eq!(contributor.dataset_id(), "sv-id");
    assert_eq!(contributor.variable_order_number(), 1);
    assert_eq!(text(contributor.values(), "variable_name"), "STUDYID");
    assert_eq!(
        int(contributor.values(), "$max_variable_value_length"),
        Some(4)
    );
    assert_eq!(
        int(contributor.values(), "$global_min_variable_length"),
        Some(3)
    );
    assert_eq!(
        int(contributor.values(), "$global_max_variable_length"),
        Some(9)
    );

    // The declared `0` is a real value in every aggregate, never a
    // null.
    let zero = &groups[1];
    assert_eq!(text(zero.key(), "variable_name"), "SVZERO");
    let contributor = &zero.variable_contributors()[0];
    assert_eq!(contributor.variable_order_number(), 2);
    assert_eq!(
        int(contributor.values(), "$max_variable_value_length"),
        Some(0)
    );
    assert_eq!(
        int(contributor.values(), "$global_min_variable_length"),
        Some(0)
    );
    assert_eq!(
        int(contributor.values(), "$global_max_variable_length"),
        Some(0)
    );

    // `SVNOLEN` registered with an all-null declared length: its
    // `variable_length != 1` leaf holds against the populated
    // literal, and the `$global_*` cells stay `Null` — the declared
    // `0` above is visibly not a null.
    let nul = &groups[2];
    assert_eq!(text(nul.key(), "variable_name"), "SVNOLEN");
    let contributor = &nul.variable_contributors()[0];
    assert_eq!(contributor.variable_order_number(), 3);
    assert_eq!(
        int(contributor.values(), "$max_variable_value_length"),
        Some(0)
    );
    assert_eq!(
        int(contributor.values(), "$global_min_variable_length"),
        None
    );
    assert_eq!(
        int(contributor.values(), "$global_max_variable_length"),
        None
    );

    let tv = report(&submission, "tv-id");
    assert_eq!(tv.outcome(), Some(CheckOutcome::Fail));
    let groups = tv.group_findings();
    assert_eq!(groups.len(), 1);
    assert_eq!(text(groups[0].key(), "variable_name"), "STUDYID");
    assert_eq!(text(groups[0].key(), "dataset_name"), "TV");
    assert_eq!(text(groups[0].key(), "filter_by_dataset"), "tv-id");
    let contributor = &groups[0].variable_contributors()[0];
    assert_eq!(contributor.variable_order_number(), 1);
    assert_eq!(
        int(contributor.values(), "$max_variable_value_length"),
        Some(4)
    );

    let suppae = report(&submission, "suppae-id");
    assert_eq!(suppae.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(suppae.diagnostic().map(|d| d.code), Some("out_of_scope"));

    // The three grouping names are a set — only the declared order
    // orders the projected key columns; the regrouped findings are
    // identical.
    let reordered = GLOBAL_LENGTH_RULE.replacen(
        "Grouping_Variables:\n  - variable_name\n  - dataset_name\n  - filter_by_dataset",
        "Grouping_Variables:\n  - filter_by_dataset\n  - variable_name\n  - dataset_name",
        1,
    );
    assert!(reordered.contains("- filter_by_dataset\n  - variable_name"));
    let submission =
        evaluate_rule_on_submission(&reordered, &entries, &Budget::default(), loader(tables))
            .expect("evaluation");
    assert_eq!(
        submission.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        submission.diagnostic()
    );
    let sv = report(&submission, "sv-id");
    assert_eq!(sv.outcome(), Some(CheckOutcome::Fail));
    let groups = sv.group_findings();
    assert_eq!(groups.len(), 3);
    assert_eq!(
        groups
            .iter()
            .map(|group| text(group.key(), "variable_name"))
            .collect::<Vec<_>>(),
        ["STUDYID", "SVZERO", "SVNOLEN"]
    );
    for group in groups {
        assert_eq!(
            group
                .key()
                .iter()
                .map(|output| output.name())
                .collect::<Vec<_>>(),
            ["filter_by_dataset", "variable_name", "dataset_name"]
        );
    }
    assert_eq!(text(groups[0].key(), "variable_name"), "STUDYID");
    assert_eq!(text(groups[0].key(), "dataset_name"), "SV");
    assert_eq!(text(groups[0].key(), "filter_by_dataset"), "sv-id");
}

/// An aggregate referenced only by `Output Variables` is still
/// registered through the binder projection registry. The hand-built
/// summary batch carries only rowspace/attribution columns, so this
/// pins the output-only keyed projection path.
#[test]
fn output_only_aggregate_projects_through_the_binder() {
    let output_only = GLOBAL_LENGTH_RULE.replacen(
        "    - name: $global_max_variable_length
      operator: not_equal_to
      value: $global_min_variable_length
",
        "",
        1,
    );
    assert!(output_only.contains("$global_max_variable_length"));
    let (sv_schema, sv_batches) =
        sourced(vec![field("STUDYID", Some("3"))], vec![vec![Some("SÜXY")]]);
    let submission = evaluate_rule_on_submission(
        &output_only,
        &[entry("sv-id", "SV", "SV", &sv_schema)],
        &Budget::default(),
        loader(HashMap::from([("sv-id", sv_batches)])),
    )
    .expect("evaluation");

    let sv = report(&submission, "sv-id");
    assert_eq!(sv.status(), ExecutionStatus::Succeeded);
    assert_eq!(sv.outcome(), Some(CheckOutcome::Fail));
    let groups = sv.group_findings();
    assert_eq!(groups.len(), 1);
    let contributor = &groups[0].variable_contributors()[0];
    assert_eq!(
        int(contributor.values(), "$global_min_variable_length"),
        Some(3)
    );
    assert_eq!(
        int(contributor.values(), "$global_max_variable_length"),
        Some(3)
    );
    assert_eq!(
        int(contributor.values(), "$max_variable_value_length"),
        Some(4)
    );
}

/// A missing eligible body poisons the global aggregates: the
/// absent dataset and every other eligible report `Incomplete`.
#[test]
fn missing_input_poisons_every_eligible() {
    let (sv_schema, sv_batches) =
        sourced(vec![field("STUDYID", Some("3"))], vec![vec![Some("S01")]]);
    let (tv_schema, _) = sourced(
        vec![field("STUDYID", Some("9"))],
        vec![vec![Some("S12345678")]],
    );
    let submission = evaluate_rule_on_submission(
        GLOBAL_LENGTH_RULE,
        &[
            entry("sv-id", "SV", "SV", &sv_schema),
            entry("tv-id", "TV", "TV", &tv_schema),
        ],
        &Budget::default(),
        loader(HashMap::from([("sv-id", sv_batches)])),
    )
    .expect("evaluation");

    let tv = report(&submission, "tv-id");
    assert_eq!(tv.status(), ExecutionStatus::Incomplete);
    let diagnostic = tv.diagnostic().expect("diagnostic");
    assert_eq!(diagnostic.code, "missing_input");
    assert_eq!(
        diagnostic.message,
        "the target dataset table was not provided"
    );

    let sv = report(&submission, "sv-id");
    assert_eq!(sv.status(), ExecutionStatus::Incomplete);
    let diagnostic = sv.diagnostic().expect("diagnostic");
    assert_eq!(diagnostic.code, "missing_input");
    assert!(diagnostic.message.contains("tv-id"));
}

/// A typed but zero-row eligible source contributes no summary
/// rows: its declared `length: "100"` stays out of the global
/// aggregates and its own report is a plain `empty_input` skip.
#[test]
fn empty_source_skips_without_contributing() {
    let (sv_schema, sv_batches) =
        sourced(vec![field("STUDYID", Some("3"))], vec![vec![Some("S01")]]);
    let (tv_schema, tv_batches) = sourced(
        vec![field("STUDYID", Some("9"))],
        vec![vec![Some("S12345678")]],
    );
    let empty_schema = Arc::new(Schema::new(vec![field("STUDYID", Some("100"))]));
    let empty_batches =
        vec![RecordBatch::try_new(empty_schema.clone(), vec![utf8(&[])]).expect("batch")];

    let submission = evaluate_rule_on_submission(
        GLOBAL_LENGTH_RULE,
        &[
            entry("sv-id", "SV", "SV", &sv_schema),
            entry("tv-id", "TV", "TV", &tv_schema),
            entry("ex-id", "EX", "EX", &empty_schema),
        ],
        &Budget::default(),
        loader(HashMap::from([
            ("sv-id", sv_batches),
            ("tv-id", tv_batches),
            ("ex-id", empty_batches),
        ])),
    )
    .expect("evaluation");

    let sv = report(&submission, "sv-id");
    assert_eq!(sv.outcome(), Some(CheckOutcome::Fail));
    let groups = sv.group_findings();
    assert_eq!(groups.len(), 1);
    // The zero-row source's `length: "100"` never entered the
    // global maximum.
    let contributor = &groups[0].variable_contributors()[0];
    assert_eq!(
        int(contributor.values(), "$global_max_variable_length"),
        Some(9)
    );

    let ex = report(&submission, "ex-id");
    assert_eq!(ex.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(ex.diagnostic().map(|d| d.code), Some("empty_input"));
}

/// With every entry out of scope no body is ever loaded.
#[test]
fn out_of_scope_entries_never_load() {
    let submission = evaluate_rule_on_submission(
        GLOBAL_LENGTH_RULE,
        &[
            DatasetEntry::new("suppae-id")
                .with_name("SUPPAE")
                .with_domain("SUPPAE")
                .with_kind(DatasetKind::Supplemental)
                .with_parent_domain("AE"),
            DatasetEntry::new("supplb-id")
                .with_name("SUPPLB")
                .with_domain("SUPPLB")
                .with_kind(DatasetKind::Supplemental)
                .with_parent_domain("LB"),
        ],
        &Budget::default(),
        |_| -> Result<Option<Vec<RecordBatch>>, String> {
            panic!("no body is loaded when every entry is out of scope")
        },
    )
    .expect("evaluation");
    assert_eq!(submission.reports().len(), 2);
    for report in submission.reports() {
        assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
        assert_eq!(report.diagnostic().map(|d| d.code), Some("out_of_scope"));
    }
}

/// A one-entry submission is the real inventory. Its single SV
/// schema participates in the global aggregates, the body loads for
/// the measured length, and the consistent declared/maximum lengths
/// pass.
#[test]
fn single_table_submission_joins_the_global_inventory() {
    let (schema, batches) = sourced(vec![field("STUDYID", Some("3"))], vec![vec![Some("S01")]]);
    let submission = evaluate_rule_on_submission(
        GLOBAL_LENGTH_RULE,
        &[entry("sv-id", "SV", "SV", &schema)],
        &Budget::default(),
        loader(HashMap::from([("sv-id", batches)])),
    )
    .expect("evaluation");
    assert_eq!(submission.reports().len(), 1);
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

/// Scope membership is total: `Domains Exclude: SUPP--` never adds
/// a kind-less entry to the exclusion, however supplemental its
/// name and domain look — the entry is eligible like any other, its
/// body loads, and its declared lengths join the global aggregates.
/// `STUDYID` declares 3 in SV against 9 in the kind-less entry, so
/// the cross-dataset mismatch fails both reports.
#[test]
fn kindless_entry_joins_the_global_eligible_set() {
    let (sv_schema, sv_batches) =
        sourced(vec![field("STUDYID", Some("3"))], vec![vec![Some("S01")]]);
    let (unknown_schema, unknown_batches) = sourced(
        vec![field("STUDYID", Some("9"))],
        vec![vec![Some("S12345678")]],
    );
    let submission = evaluate_rule_on_submission(
        GLOBAL_LENGTH_RULE,
        &[
            entry("sv-id", "SV", "SV", &sv_schema),
            // No declared `DatasetKind`: the derived exclusion never
            // matches, however SUPP-shaped the name and domain are.
            DatasetEntry::new("unknown-id")
                .with_name("SUPPAE")
                .with_domain("SUPPAE")
                .with_schema(&unknown_schema),
        ],
        &Budget::default(),
        loader(HashMap::from([
            ("sv-id", sv_batches),
            ("unknown-id", unknown_batches),
        ])),
    )
    .expect("evaluation");

    for report in submission.reports() {
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
    }

    let sv = report(&submission, "sv-id");
    assert_eq!(sv.outcome(), Some(CheckOutcome::Fail));
    let groups = sv.group_findings();
    assert_eq!(groups.len(), 1);
    assert_eq!(text(groups[0].key(), "variable_name"), "STUDYID");
    assert_eq!(text(groups[0].key(), "dataset_name"), "SV");

    // The kind-less entry evaluated like any eligible dataset: its
    // declared length entered the global aggregates both reports
    // read.
    let unknown = report(&submission, "unknown-id");
    assert_eq!(unknown.outcome(), Some(CheckOutcome::Fail));
    let groups = unknown.group_findings();
    assert_eq!(groups.len(), 1);
    assert_eq!(text(groups[0].key(), "dataset_name"), "SUPPAE");
    assert_eq!(text(groups[0].key(), "filter_by_dataset"), "unknown-id");
    let contributor = &groups[0].variable_contributors()[0];
    assert_eq!(
        int(contributor.values(), "$global_min_variable_length"),
        Some(3)
    );
    assert_eq!(
        int(contributor.values(), "$global_max_variable_length"),
        Some(9)
    );
}

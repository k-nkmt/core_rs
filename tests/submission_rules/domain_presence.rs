//! Public `evaluate_rule_on_submission` acceptance tests: the
//! inventory contract and `Domain Presence Check` over the pinned
//! CORE-900001 rule, plus `Record Data` through the same entry point.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, DomainCondition, ExecutionStatus, OutputValue, Rule, Scope,
    evaluate_rule_on_submission,
};
use std::cell::Cell;

/// The pinned synthetic domain-presence fixture.
const MS_MB_PRESENCE_RULE: &str = r#"Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: MS
      operator: exists
    - name: MB
      operator: not_exists
Core:
  Id: SYNTH-SPEC-001
  Status: Draft
  Version: '1'
Description: "Synthetic fixture: flag a submission where the MS dataset is present but the MB dataset is missing."
Executability: Fully Executable
Outcome:
  Message: "MB dataset is missing although the MS dataset is present."
  Output Variables:
    - MS
    - MB
Rule Type: Domain Presence Check
Scope:
  Classes:
    Include:
      - FINDINGS
  Domains:
    Include:
      - MS
Sensitivity: Dataset
"#;

const MESSAGE: &str = "MB dataset is missing although the MS dataset is present.";

/// The in-scope target of the acceptance cases.
fn target() -> DatasetEntry<'static> {
    DatasetEntry::new("ms-id")
        .with_domain("MS")
        .with_class("FINDINGS")
}

/// A loader that counts calls; Domain Presence must never call it.
fn forbidden_loader(
    calls: &Cell<usize>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + '_ {
    move |id| {
        calls.set(calls.get() + 1);
        panic!("Domain Presence must not fetch tables (called for {id})")
    }
}

/// Runs the submission API over `entries` and selects `selected`'s
/// own report; the panic loader proves Domain Presence never fetches
/// tables.
fn eval<'a>(
    yaml: &str,
    selected: DatasetEntry<'_>,
    entries: &'a [DatasetEntry<'a>],
    calls: &'a Cell<usize>,
) -> TestReport {
    TestReport::Selected(select(
        evaluate_rule_on_submission(yaml, entries, &Budget::default(), forbidden_loader(calls))
            .unwrap(),
        selected.id(),
    ))
}

/// The lazy single-dataset path with no inventory — the loader must
/// not run on these paths.
fn eval_no_inventory(yaml: &str, target: DatasetEntry<'_>) -> TestReport {
    evaluate_yaml_loader(
        yaml,
        target.id(),
        target.domain(),
        target.class(),
        &Budget::default(),
        panic_batches,
    )
    .unwrap()
}

/// Scalar output pairs `(name, value, source_dataset_id)` for
/// comparisons.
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
                    OutputValue::UInt64(number) => OutputValue::UInt64(*number),
                    OutputValue::Float64(number) => OutputValue::Float64(*number),
                    OutputValue::Decimal128(coefficient, scale) => {
                        OutputValue::Decimal128(*coefficient, *scale)
                    }
                    OutputValue::Boolean(value) => OutputValue::Boolean(*value),
                    OutputValue::Null => OutputValue::Null,
                    OutputValue::StringList(list) => OutputValue::StringList(list.clone()),
                    OutputValue::Int64List(values) => OutputValue::Int64List(values.clone()),
                    OutputValue::Float64List(values) => OutputValue::Float64List(values.clone()),
                    OutputValue::Decimal128List(values) => {
                        OutputValue::Decimal128List(values.clone())
                    }
                },
                value.source_dataset_id().map(str::to_string),
            )
        })
        .collect()
}

// Case 1: MS only — the condition holds and the finding projects the
// declared output names as scalar values.
#[test]
fn ms_only_fails_with_scalar_outputs() {
    let inventory = [target().with_file_name("ms.xpt")];
    let calls = Cell::new(0);
    let report = eval(MS_MB_PRESENCE_RULE, target(), &inventory, &calls);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.rule_id(), Some("SYNTH-SPEC-001"));
    assert!(report.diagnostic().is_none());
    assert!(report.record_findings().is_empty());
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.dataset_id(), "ms-id");
    assert_eq!(finding.message(), MESSAGE);
    assert!(finding.failing_rows().is_empty());
    assert!(finding.values().is_empty());
    assert_eq!(
        scalars(&report),
        vec![
            (
                "MS".to_string(),
                OutputValue::Text("ms.xpt".to_string()),
                Some("ms-id".to_string()),
            ),
            ("MB".to_string(), OutputValue::Null, None),
        ]
    );
    assert_eq!(calls.get(), 0);
}

// Case 2: MS and MB present — the condition does not hold.
#[test]
fn ms_and_mb_pass_without_tables() {
    let inventory = [
        target().with_file_name("ms.xpt"),
        DatasetEntry::new("mb-id")
            .with_domain("MB")
            .with_file_name("mb.xpt"),
    ];
    let calls = Cell::new(0);
    let report = eval(MS_MB_PRESENCE_RULE, target(), &inventory, &calls);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());
    assert_eq!(calls.get(), 0);
}

// Case 4: a one-entry inventory without file-name identity is incomplete.
#[test]
fn missing_identity_attribute_is_incomplete() {
    let report = eval_no_inventory(MS_MB_PRESENCE_RULE, target());
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.dataset_finding().is_none());
}

// Case 5: output domains that cannot project are incomplete with the
// output's index in the path.
#[test]
fn unresolvable_outputs_are_incomplete() {
    let calls = Cell::new(0);
    // MS listed without a file name.
    let inventory = [DatasetEntry::new("ms-id")
        .with_domain("MS")
        .with_class("FINDINGS")];
    let report = eval(MS_MB_PRESENCE_RULE, target(), &inventory, &calls);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.dataset_finding().is_none());
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(
        diagnostic.path.as_deref(),
        Some("Outcome.Output Variables[0]")
    );

    // Two MS datasets — the output domain is ambiguous.
    let inventory = [
        target().with_file_name("ms.xpt"),
        DatasetEntry::new("ms-2")
            .with_domain("MS")
            .with_file_name("ms2.xpt"),
    ];
    let report = eval(MS_MB_PRESENCE_RULE, target(), &inventory, &calls);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.dataset_finding().is_none());
    assert_eq!(calls.get(), 0);
}

// Case 6: an out-of-scope target skips before needing an inventory.
#[test]
fn out_of_scope_skips_without_inventory() {
    let target = DatasetEntry::new("lb-id")
        .with_domain("LB")
        .with_class("FINDINGS");
    let report = eval_no_inventory(MS_MB_PRESENCE_RULE, target);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

// Case 7: malformed YAML is an error before anything else.
#[test]
fn invalid_yaml_is_error() {
    let report = eval_no_inventory("Check: [", target());
    assert_eq!(report.status(), ExecutionStatus::Error);
}

// Case 8: match names and domains never cross.
#[test]
fn name_and_domain_do_not_cross() {
    let calls = Cell::new(0);

    // `name: "MB"` with no declared domain leaves `not_exists MB`
    // undecidable — the entry could list domain MB.
    let inventory = [
        target().with_file_name("ms.xpt"),
        DatasetEntry::new("other").with_name("MB"),
    ];
    let report = eval(MS_MB_PRESENCE_RULE, target(), &inventory, &calls);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.outcome(), None);
    assert_eq!(report.diagnostic().unwrap().path.as_deref(), Some("Check"));

    // `name: "MB"` on an entry that declares domain LB does not
    // satisfy `not_exists MB` — the finding still reports MB absent.
    let inventory = [
        target().with_file_name("ms.xpt"),
        DatasetEntry::new("other").with_name("MB").with_domain("LB"),
    ];
    let report = eval(MS_MB_PRESENCE_RULE, target(), &inventory, &calls);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(scalars(&report)[1].1, OutputValue::Null);

    // `domain: MB` with an unrelated name does satisfy it.
    let inventory = [
        target().with_file_name("ms.xpt"),
        DatasetEntry::new("mb-id").with_domain("MB").with_name("XX"),
    ];
    let report = eval(MS_MB_PRESENCE_RULE, target(), &inventory, &calls);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert_eq!(calls.get(), 0);
}

// Case 9: inventory order does not change the outcome.
#[test]
fn inventory_order_is_irrelevant() {
    let calls = Cell::new(0);
    for entries in [
        vec![
            target().with_file_name("ms.xpt"),
            DatasetEntry::new("mb-id")
                .with_domain("MB")
                .with_file_name("mb.xpt"),
        ],
        vec![
            DatasetEntry::new("mb-id")
                .with_domain("MB")
                .with_file_name("mb.xpt"),
            target().with_file_name("ms.xpt"),
        ],
    ] {
        let report = eval(MS_MB_PRESENCE_RULE, target(), &entries, &calls);
        assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    }
    // Ambiguous MS in either order: identical incomplete.
    for entries in [
        vec![
            target().with_file_name("ms.xpt"),
            DatasetEntry::new("ms-2")
                .with_domain("MS")
                .with_file_name("ms2.xpt"),
        ],
        vec![
            DatasetEntry::new("ms-2")
                .with_domain("MS")
                .with_file_name("ms2.xpt"),
            target().with_file_name("ms.xpt"),
        ],
    ] {
        let report = eval(MS_MB_PRESENCE_RULE, target(), &entries, &calls);
        assert_eq!(report.status(), ExecutionStatus::Incomplete);
    }
    // Case 1 ordering variations: identical fail and scalars.
    for entries in [
        vec![
            target().with_file_name("ms.xpt"),
            DatasetEntry::new("lb-id").with_domain("LB"),
        ],
        vec![
            DatasetEntry::new("lb-id").with_domain("LB"),
            target().with_file_name("ms.xpt"),
        ],
    ] {
        let report = eval(MS_MB_PRESENCE_RULE, target(), &entries, &calls);
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        assert_eq!(
            scalars(&report)[0],
            (
                "MS".to_string(),
                OutputValue::Text("ms.xpt".to_string()),
                Some("ms-id".to_string())
            )
        );
    }
    assert_eq!(calls.get(), 0);
}

// Case 10: a duplicate ID is a batch-level error; an ambiguous domain
// is a per-entry incomplete — different status and message.
#[test]
fn duplicate_id_differs_from_ambiguous_domain() {
    let calls = Cell::new(0);
    let duplicate = [
        target().with_file_name("ms.xpt"),
        DatasetEntry::new("ms-id").with_domain("LB"),
    ];
    let submission = evaluate_rule_on_submission(
        MS_MB_PRESENCE_RULE,
        &duplicate,
        &Budget::default(),
        forbidden_loader(&calls),
    )
    .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Error);
    assert!(submission.reports().is_empty());
    let duplicate_message = submission.diagnostic().unwrap().message.clone();

    let ambiguous = [
        target().with_file_name("ms.xpt"),
        DatasetEntry::new("ms-2")
            .with_domain("MS")
            .with_file_name("ms2.xpt"),
    ];
    let report = eval(MS_MB_PRESENCE_RULE, target(), &ambiguous, &calls);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let ambiguous_message = report.diagnostic().unwrap().message.clone();
    assert_ne!(duplicate_message, ambiguous_message);
}

// Case 11: each entry carries its own class, domain, and file name.
#[test]
fn attributes_live_on_the_listed_entry() {
    let calls = Cell::new(0);
    // The listed entry supplies everything scope and projection need.
    let listed = [DatasetEntry::new("ms-id")
        .with_domain("MS")
        .with_class("FINDINGS")
        .with_file_name("ms.xpt")];
    let report = eval(MS_MB_PRESENCE_RULE, target(), &listed, &calls);
    assert_eq!(
        scalars(&report)[0],
        (
            "MS".to_string(),
            OutputValue::Text("ms.xpt".to_string()),
            Some("ms-id".to_string())
        )
    );
    assert_eq!(calls.get(), 0);
}

// Case 12: inventory consistency is checked before scope.
#[test]
fn inventory_checked_before_scope() {
    let target = DatasetEntry::new("lb-id")
        .with_domain("LB")
        .with_class("FINDINGS");
    let duplicate = [target, target];
    let calls = Cell::new(0);
    let submission = evaluate_rule_on_submission(
        MS_MB_PRESENCE_RULE,
        &duplicate,
        &Budget::default(),
        forbidden_loader(&calls),
    )
    .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Error);
    assert!(submission.reports().is_empty());
    assert_eq!(calls.get(), 0);
}

/// `Sensitivity: Record` evaluates the same inventory projection as
/// one inventory record — sensitivity is reporting granularity, not a
/// different check. The CORE-900002 upstream negative has row 1 and
/// never loads a real table.
#[test]
fn record_sensitivity_reports_domain_presence() {
    let yaml = MS_MB_PRESENCE_RULE.replace("Sensitivity: Dataset", "Sensitivity: Record");
    let inventory = [target().with_file_name("ms.xpt")];
    let calls = Cell::new(0);
    let report = eval(&yaml, target(), &inventory, &calls);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(report.dataset_finding().is_none());
    let [finding] = report.record_findings() else {
        panic!("expected one inventory record finding")
    };
    assert_eq!(finding.dataset_id(), "ms-id");
    assert_eq!(finding.message(), MESSAGE);
    assert_eq!(finding.origin().global_row, 0);
    assert!(finding.matched_origin().is_none());
    assert_eq!(
        finding
            .values()
            .iter()
            .map(|value| (value.name(), value.value()))
            .collect::<Vec<_>>(),
        [
            ("MS", &OutputValue::Text("ms.xpt".to_string())),
            ("MB", &OutputValue::Null),
        ]
    );
    assert_eq!(calls.get(), 0);
}

/// `Match Datasets` is runtime-unsupported before any load; a
/// comparison leaf and a table-reading operation are unsupported
/// shapes of this projection; an empty `Operations` sequence is a
/// malformed definition.
#[test]
fn unadopted_shapes_are_unsupported() {
    // `Match Datasets` — evaluated through the inventory path: the
    // lazy single-dataset path short-circuits on the missing
    // inventory before reaching the shape check.
    let yaml = MS_MB_PRESENCE_RULE.replace(
        "Check:\n",
        "Match Datasets:\n  - Name: MB\n    Keys: [STUDYID]\nCheck:\n",
    );
    let inventory = [target().with_file_name("ms.xpt")];
    let calls = Cell::new(0);
    let report = eval(&yaml, target(), &inventory, &calls);
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unsupported");
    assert_eq!(diagnostic.path.as_deref(), Some("Match Datasets"));
    assert_eq!(calls.get(), 0);

    // A comparison leaf is not a presence shape: the shared definition
    // validator rejects it before per-target evaluation.
    let yaml = MS_MB_PRESENCE_RULE.replace(
        "    - name: MB\n      operator: not_exists",
        "    - name: MB\n      operator: equal_to\n      value: X",
    );
    let submission = evaluate_rule_on_submission(
        &yaml,
        &inventory,
        &Budget::default(),
        forbidden_loader(&calls),
    )
    .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Unsupported);
    assert!(submission.reports().is_empty());
    let diagnostic = submission.diagnostic().expect("a rejected definition");
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[1]"));

    // An empty `Operations` sequence is a malformed definition.
    let yaml = format!("{MS_MB_PRESENCE_RULE}Operations: []\n");
    let report = eval_no_inventory(&yaml, target());
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().expect("a rejected definition");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations"));

    // A table-reading operation is unsupported on this projection.
    let yaml = MS_MB_PRESENCE_RULE.replace(
        "Check:\n",
        "Operations:\n  - id: $n\n    operator: record_count\nCheck:\n",
    );
    let report = eval(&yaml, target(), &inventory, &calls);
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Operations[0]")
    );
}

/// A `--`-prefixed leaf name cannot name a domain — rejected as a
/// definition problem before any evaluation.
#[test]
fn non_domain_leaf_names_reject_the_definition() {
    let yaml = MS_MB_PRESENCE_RULE.replace(
        "    - name: MB\n      operator: not_exists",
        "    - name: --SEQ\n      operator: not_exists",
    );
    let report = eval_no_inventory(&yaml, target());
    assert_ne!(report.status(), ExecutionStatus::Succeeded);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[1].name"));
}

/// A `--`-prefixed output variable is outside the domain-presence
/// projection — a malformed definition rejected before any load,
/// never a silently nulled column.
#[test]
fn non_domain_output_names_reject_the_definition() {
    let yaml = MS_MB_PRESENCE_RULE.replace("    - MB\n", "    - --SEQ\n");
    let inventory = [target().with_file_name("ms.xpt")];
    let calls = Cell::new(0);
    let submission = evaluate_rule_on_submission(
        &yaml,
        &inventory,
        &Budget::default(),
        forbidden_loader(&calls),
    )
    .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Error);
    assert!(submission.reports().is_empty());
    let diagnostic = submission.diagnostic().expect("a rejected definition");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(calls.get(), 0);
}

/// A malformed sibling key under a presence leaf is still an error.
#[test]
fn malformed_leaf_keys_reject_the_definition() {
    let malformed = MS_MB_PRESENCE_RULE.replace(
        "    - name: MB\n      operator: not_exists",
        "    - name: MB\n      operator: not_exists\n      bogus: 1",
    );
    let report = eval_no_inventory(&malformed, target());
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().expect("a rejected definition");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[1].bogus"));
}

// Case 14: the finding's reservation lives with the report.
#[test]
fn finding_reservation_is_accounted() {
    let inventory = [target().with_file_name("ms.xpt")];
    let calls = Cell::new(0);
    let submission = evaluate_rule_on_submission(
        MS_MB_PRESENCE_RULE,
        &inventory,
        &Budget::new(None, Some(1)),
        forbidden_loader(&calls),
    )
    .unwrap();
    let report = select(submission, "ms-id");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.dataset_finding().is_none());
    drop(report);

    let budget = Budget::new(None, None);
    let submission = evaluate_rule_on_submission(
        MS_MB_PRESENCE_RULE,
        &inventory,
        &budget,
        forbidden_loader(&calls),
    )
    .unwrap();
    let report = select(submission, "ms-id");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(budget.usage().1 > 0);
    drop(report);
    assert_eq!(budget.usage().1, 0);
}

// Case 15: the single-dataset entries report Domain Presence as
// incomplete and never touch the data.
#[test]
fn single_dataset_entries_report_incomplete() {
    let schema = schema(&[("MSORBRES", DataType::Utf8, true)]);
    let table = [batch(
        schema.clone(),
        vec![("MSORBRES", utf8(&[Some("x")]))],
    )];
    let report = evaluate_yaml(
        MS_MB_PRESENCE_RULE,
        "ms-id",
        &table,
        "MS",
        "FINDINGS",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.dataset_finding().is_none());

    let calls = Cell::new(0);
    let report = evaluate_yaml_loader(
        MS_MB_PRESENCE_RULE,
        "ms-id",
        Some("MS"),
        Some("FINDINGS"),
        &Budget::default(),
        || {
            calls.set(calls.get() + 1);
            Ok::<_, std::convert::Infallible>(table.as_slice())
        },
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(calls.get(), 0);
}

// Case 16: a Record Data rule through the datasets entry loads the
// target table once and matches `evaluate_rule`.
#[test]
fn record_data_through_datasets_entry() {
    let yaml = "Core:\n  Id: TESTRULE01\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: value mismatch\n\
         Check:\n  all:\n    - name: IDVAR\n      operator: equal_to\n      value: VISIT\n";
    let schema = schema(&[("IDVAR", DataType::Utf8, true)]);
    let table = vec![batch(
        schema,
        vec![("IDVAR", utf8(&[Some("VISIT"), Some("OTHER")]))],
    )];

    let calls = Cell::new(0);
    let entries = [DatasetEntry::new("ds")];
    let submission = evaluate_rule_on_submission(yaml, &entries, &Budget::default(), |id| {
        calls.set(calls.get() + 1);
        assert_eq!(id, "ds");
        Ok::<_, String>(Some(table.clone()))
    })
    .unwrap();
    assert_eq!(calls.get(), 1);
    let report = select(submission, "ds");
    let reference = evaluate_yaml(yaml, "ds", &table, None, None, &Budget::default());
    assert_eq!(report.status(), reference.status());
    assert_eq!(report.outcome(), reference.outcome());
    assert_eq!(
        report.record_findings().len(),
        reference.record_findings().len()
    );

    // A missing table is incomplete; an empty Vec is an error; the
    // loader's error is returned.
    let submission = evaluate_rule_on_submission(yaml, &entries, &Budget::default(), |_| {
        Ok::<_, String>(None)
    })
    .unwrap();
    assert_eq!(
        submission.reports()[0].status(),
        ExecutionStatus::Incomplete
    );

    let submission = evaluate_rule_on_submission(yaml, &entries, &Budget::default(), |_| {
        Ok::<_, String>(Some(Vec::new()))
    })
    .unwrap();
    assert_eq!(submission.reports()[0].status(), ExecutionStatus::Error);

    let result = evaluate_rule_on_submission(yaml, &entries, &Budget::default(), |_| {
        Err("backend down".to_string())
    });
    match result {
        Err(error) => assert_eq!(error, "backend down"),
        Ok(_) => panic!("the loader's error must be returned"),
    }

    // A scope-excluded target never loads.
    let excluded = yaml.replace(
        "Domains:\n    Include: [ALL]",
        "Domains:\n    Include: [MS]",
    );
    let calls = Cell::new(0);
    let excluded_entries = [DatasetEntry::new("ds").with_domain("LB")];
    let submission = evaluate_rule_on_submission(
        &excluded,
        &excluded_entries,
        &Budget::default(),
        forbidden_loader(&calls),
    )
    .unwrap();
    assert_eq!(submission.reports()[0].outcome(), Some(CheckOutcome::Skip));
    assert_eq!(calls.get(), 0);
}

// Case 14: a definite condition still cannot project an output whose
// domain may hide in an entry without domain metadata.
#[test]
fn undecidable_output_domain_is_incomplete() {
    // `exists MS` alone holds despite the domain-less "x" entry, but
    // the MB output cannot be projected — "x" could carry domain MB.
    let yaml = MS_MB_PRESENCE_RULE.replace("    - name: MB\n      operator: not_exists\n", "");
    let inventory = [target().with_file_name("ms.xpt"), DatasetEntry::new("x")];
    let calls = Cell::new(0);
    let report = eval(&yaml, target(), &inventory, &calls);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.outcome(), None);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Outcome.Output Variables[1]")
    );
    assert_eq!(calls.get(), 0);
}

// ---------------------------------------------------------------------------
// Code-built `DomainCondition` rules
// ---------------------------------------------------------------------------

/// A `DomainCondition` matching CORE-900001's check tree.
fn built_000188() -> Rule {
    Rule::domain_presence(
        DomainCondition::all([
            DomainCondition::exists("MS"),
            DomainCondition::not_exists("MB"),
        ]),
        MESSAGE,
    )
    .with_id("SYNTH-SPEC-001")
    .with_output_variables(vec!["MS".to_string(), "MB".to_string()])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["FINDINGS".to_string()])
            .with_domains_include(vec!["MS".to_string()]),
    )
}

/// The code-built CORE-900001 reports identically to the YAML
/// document, scalars included, and never touches the loader.
#[test]
fn code_built_matches_yaml() {
    let inventory = [target().with_file_name("ms.xpt")];
    let calls = Cell::new(0);
    let yaml = eval(MS_MB_PRESENCE_RULE, target(), &inventory, &calls);
    let built = select(
        built_000188()
            .evaluate_on_submission(&inventory, &Budget::default(), forbidden_loader(&calls))
            .unwrap(),
        "ms-id",
    );
    assert_eq!(built.status(), yaml.status());
    assert_eq!(built.outcome(), yaml.outcome());
    assert_eq!(built.rule_id(), yaml.rule_id());
    assert_eq!(
        built.dataset_finding().unwrap().message(),
        yaml.dataset_finding().unwrap().message()
    );
    assert_eq!(scalars(&built), scalars(&yaml));
    assert_eq!(calls.get(), 0);
}

/// The undecidable-`not_exists` and output-domain rules are the same
/// as the YAML path: an entry without domain metadata leaves the
/// condition incomplete, a domain-named one decides it.
#[test]
fn code_built_name_and_domain_do_not_cross() {
    let calls = Cell::new(0);
    let inventory = [
        target().with_file_name("ms.xpt"),
        DatasetEntry::new("other").with_name("MB"),
    ];
    let report = select(
        built_000188()
            .evaluate_on_submission(&inventory, &Budget::default(), forbidden_loader(&calls))
            .unwrap(),
        "ms-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().path.as_deref(), Some("Check"));

    let inventory = [
        target().with_file_name("ms.xpt"),
        DatasetEntry::new("mb-id").with_domain("MB").with_name("XX"),
    ];
    let report = select(
        built_000188()
            .evaluate_on_submission(&inventory, &Budget::default(), forbidden_loader(&calls))
            .unwrap(),
        "ms-id",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert_eq!(calls.get(), 0);
}

/// Validation mirrors the YAML document: a bare leaf root, an empty
/// group, and a noncanonical leaf name are errors before any load;
/// `--`/`$` leaf names are recognized-but-unsupported.
#[test]
fn code_built_definition_shapes() {
    let calls = Cell::new(0);
    let entries = [target().with_file_name("ms.xpt")];
    let eval_built = |rule: Rule| {
        rule.evaluate_on_submission(&entries, &Budget::default(), forbidden_loader(&calls))
            .unwrap()
    };
    for (condition, path) in [
        (DomainCondition::exists("MS"), "Check"),
        (DomainCondition::all([]), "Check"),
        (
            DomainCondition::all([DomainCondition::exists("bad name")]),
            "Check.all[0].name",
        ),
    ] {
        let submission = eval_built(Rule::domain_presence(condition, "m"));
        assert_eq!(submission.status(), ExecutionStatus::Error);
        assert_eq!(submission.diagnostic().unwrap().path.as_deref(), Some(path));
    }
    for condition in [
        DomainCondition::all([DomainCondition::exists("--MB")]),
        DomainCondition::all([DomainCondition::exists("$MB")]),
    ] {
        let submission = eval_built(Rule::domain_presence(condition, "m"));
        assert_eq!(submission.status(), ExecutionStatus::Unsupported);
        let diagnostic = submission.diagnostic().unwrap();
        assert_eq!(diagnostic.code, "unsupported_definition");
        assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0].name"));
    }
    assert_eq!(calls.get(), 0);
}

/// A shared subtree validates and holds once: one `exists MS` node
/// doubles as both children of every nested `all` group — 31 nested
/// groups and, with one more outer group, exactly the depth limit are
/// accepted, and the condition holds.
#[test]
fn code_built_dag_and_depth_limit() {
    let calls = Cell::new(0);
    let inventory = [target().with_file_name("ms.xpt")];
    let mut node = DomainCondition::exists("MS");
    for _ in 0..31 {
        node = DomainCondition::all([node.clone(), node]);
    }
    for condition in [node.clone(), DomainCondition::all([node])] {
        let report = select(
            Rule::domain_presence(condition, "m")
                .evaluate_on_submission(&inventory, &Budget::default(), forbidden_loader(&calls))
                .unwrap(),
            "ms-id",
        );
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    }
    assert_eq!(calls.get(), 0);
}

/// A 25k-deep `not` chain rejects at the depth limit and then drops
/// without recursive destruction, even on a 256 KiB stack.
#[test]
fn rejected_deep_condition_drops_iteratively() {
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let mut condition = DomainCondition::exists("MS");
            for _ in 0..25_000 {
                condition = DomainCondition::not(condition);
            }
            let rule = Rule::domain_presence(DomainCondition::all([condition]), "m");
            let calls = Cell::new(0);
            let entries = [target().with_file_name("ms.xpt")];
            let submission = rule
                .evaluate_on_submission(&entries, &Budget::default(), forbidden_loader(&calls))
                .unwrap();
            assert_eq!(submission.status(), ExecutionStatus::Error);
            assert!(submission.reports().is_empty());
        })
        .expect("spawn")
        .join()
        .expect("the rejected deep condition drops without a stack overflow");
}

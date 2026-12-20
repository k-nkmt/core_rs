//! `Scope.Use Case` applicability: the selector constrains only a
//! declared TIG `ScopeContext`, against the pinned per-substandard
//! domain lists — the default non-TIG context ignores it.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, ExecutionStatus, Plan, ReferenceData, Rule, Scope,
    ScopeContext, Sensitivity, SubmissionReport, TigSubstandard,
    evaluate_rule_on_submission_with_references,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// A Record Data rule checking `FLAG equal_to 1`; `scope` is a raw
/// YAML fragment.
fn rule(scope: &str) -> String {
    format!(
        "Core:\n  Id: USECASE01\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         {scope}\
         Outcome:\n  Message: flag set\n\
         Check:\n  all:\n    - name: FLAG\n      operator: equal_to\n      value: 1\n"
    )
}

/// `Classes`/`Domains` admit everything; `use_cases` is the raw
/// `Use Case` value under `key`.
fn scope_all(key: &str, use_cases: &str) -> String {
    format!(
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  {key}: {use_cases}\n"
    )
}

fn flag_table() -> Vec<RecordBatch> {
    table(
        schema(&[("FLAG", DataType::Int64, true)]),
        vec![("FLAG", int64(&[Some(0), Some(1)]))],
    )
}

type Tables = HashMap<String, Vec<RecordBatch>>;

/// Evaluates `yaml` over `entries` under `context`, recording loader
/// calls; each entry's table is a fresh `FLAG` table.
fn eval(
    yaml: &str,
    entries: &[DatasetEntry<'_>],
    context: ScopeContext,
) -> (SubmissionReport, Vec<String>) {
    let tables: Tables = entries
        .iter()
        .map(|entry| (entry.id().to_string(), flag_table()))
        .collect();
    let calls = RefCell::new(Vec::new());
    let references = ReferenceData::new().with_scope_context(context);
    let report = evaluate_rule_on_submission_with_references(
        yaml,
        entries,
        &references,
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(tables.get(id).cloned())
        },
    )
    .unwrap_or_else(|never| match never {});
    (report, calls.into_inner())
}

fn tig(substandard: TigSubstandard) -> ScopeContext {
    ScopeContext::tig(Some(substandard))
}

fn diagnostic_path(report: &core_rs::RuleReport) -> Option<&str> {
    report.diagnostic().and_then(|d| d.path.as_deref())
}

/// The default non-TIG context ignores `Use Case` entirely: a valid
/// `INDH` selector still evaluates a dataset carrying no domain.
#[test]
fn use_case_ignored_without_tig_context() {
    let yaml = rule(&scope_all("Use Case", "INDH"));
    let batches = flag_table();
    let report = evaluate_yaml(&yaml, "ds-test", &batches, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 1);
}

/// A TIG SDTM context applies `INDH` to the pinned domain list only:
/// IE evaluates, ES is out of scope, and a missing domain belongs to
/// no use-case list — the same skip a genuine nonmember reaches —
/// all before any table load.
#[test]
fn tig_sdtm_indh_selects_domains() {
    let yaml = rule(&scope_all("Use Case", "INDH"));
    let entries = [
        DatasetEntry::new("ie").with_domain("IE"),
        DatasetEntry::new("es").with_domain("ES"),
        DatasetEntry::new("nodomain"),
    ];
    let (report, calls) = eval(&yaml, &entries, tig(TigSubstandard::Sdtm));

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let [ie, es, nodomain] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(ie.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(ie.record_findings().len(), 1);
    assert_eq!(es.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(diagnostic_path(es), Some("Scope.Use Case"));
    assert_eq!(nodomain.status(), ExecutionStatus::Succeeded);
    assert_eq!(nodomain.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(nodomain.diagnostic().unwrap().code, "out_of_scope");
    assert_eq!(diagnostic_path(nodomain), Some("Scope.Use Case"));
    // The loader ran for the applicable IE entry only.
    assert_eq!(calls, ["ie"]);
}

/// A missing class is itself a definite class exclusion — a named
/// class never matches it — and the `Classes` diagnostic is built
/// before the `Use Case` question: ES, which the use case would
/// reject as well, reports `Scope.Classes`.
#[test]
fn class_exclusion_precedes_use_case() {
    let yaml = rule(
        "Scope:\n  Classes:\n    Include: [FINDINGS]\n  Domains:\n    Include: [ALL]\n  Use Case: INDH\n",
    );
    let entries = [DatasetEntry::new("es").with_domain("ES")];
    let (report, calls) = eval(&yaml, &entries, tig(TigSubstandard::Sdtm));

    let [es] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(es.status(), ExecutionStatus::Succeeded);
    assert_eq!(es.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(es.diagnostic().unwrap().code, "out_of_scope");
    assert_eq!(diagnostic_path(es), Some("Scope.Classes"));
    assert!(calls.is_empty());
}

/// Multiple tokens union: `INDH, PROD` applies to IE (INDH) and ES
/// (PROD) alike — here through the `Use_Case` alias with
/// comma-separated values and whitespace.
#[test]
fn use_case_union_and_alias() {
    let yaml = rule(&scope_all("Use_Case", " INDH , PROD "));
    let entries = [
        DatasetEntry::new("ie").with_domain("IE"),
        DatasetEntry::new("es").with_domain("ES"),
        DatasetEntry::new("mb").with_domain("MB"),
    ];
    let (report, calls) = eval(&yaml, &entries, tig(TigSubstandard::Sdtm));

    let [ie, es, mb] = report.reports() else {
        panic!("one report per entry");
    };
    for entry in [ie, es] {
        assert_eq!(entry.outcome(), Some(CheckOutcome::Fail));
    }
    assert_eq!(mb.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(diagnostic_path(mb), Some("Scope.Use Case"));
    assert_eq!(calls, ["ie", "es"]);
}

/// ADaM `ANALYSIS` applies to every `AD`-prefixed domain — and only
/// `ANALYSIS`: the same domain under `INDH` is out of scope.
#[test]
fn tig_adam_analysis_prefix() {
    let entries = [
        DatasetEntry::new("adae").with_domain("ADAE"),
        DatasetEntry::new("ae").with_domain("AE"),
    ];
    let (report, calls) = eval(
        &rule(&scope_all("Use Case", "ANALYSIS")),
        &entries,
        tig(TigSubstandard::Adam),
    );
    let [adae, ae] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(adae.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(ae.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(calls, ["adae"]);

    let (report, calls) = eval(
        &rule(&scope_all("Use Case", "INDH")),
        &entries[..1],
        tig(TigSubstandard::Adam),
    );
    let [adae] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(adae.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(calls, Vec::<String>::new());
}

/// `NONCLIN` applies under a SEND context.
#[test]
fn tig_send_nonclin() {
    let entries = [DatasetEntry::new("bw").with_domain("BW")];
    let (report, calls) = eval(
        &rule(&scope_all("Use Case", "NONCLIN")),
        &entries,
        tig(TigSubstandard::Send),
    );
    let [bw] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(bw.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(calls, ["bw"]);
}

/// A declared TIG context without a substandard cannot decide `Use
/// Case` applicability — `incomplete`, no load.
#[test]
fn tig_without_substandard_is_incomplete() {
    let entries = [DatasetEntry::new("ie").with_domain("IE")];
    let (report, calls) = eval(
        &rule(&scope_all("Use Case", "INDH")),
        &entries,
        ScopeContext::tig(None),
    );
    let [ie] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(ie.status(), ExecutionStatus::Incomplete);
    assert_eq!(ie.diagnostic().unwrap().code, "missing_scope_attribute");
    assert_eq!(diagnostic_path(ie), Some("Scope.Use Case"));
    assert!(calls.is_empty());
}

/// Unknown or blank `Use Case` tokens and duplicate key spellings
/// are definition errors; no table ever loads.
#[test]
fn use_case_definition_errors() {
    let entries = [DatasetEntry::new("ie").with_domain("IE")];
    for scope in [
        scope_all("Use Case", "UNKNOWN"),
        scope_all("Use Case", "\"INDH,\""),
        scope_all("Use Case", "\" \""),
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Use Case: INDH\n  Use_Case: PROD\n".to_string(),
    ] {
        let (report, calls) = eval(&rule(&scope), &entries, tig(TigSubstandard::Sdtm));
        assert_eq!(report.status(), ExecutionStatus::Error, "scope:\n{scope}");
        assert!(report.reports().is_empty());
        assert!(calls.is_empty(), "scope:\n{scope}");
    }
}

/// A code-built `Scope` validates `use_cases` with the same rules
/// and joins the same verdict path.
#[test]
fn built_scope_use_cases() {
    let built = |use_cases: &[&str]| {
        Rule::record_data(
            Plan::all([Plan::equal_to(
                Column::Name("FLAG".to_string()),
                scalar_int64(Some(1)),
            )]),
            "flag set",
            Sensitivity::Record,
        )
        .with_scope(
            Scope::default().with_use_cases(use_cases.iter().map(|s| s.to_string()).collect()),
        )
    };

    let entries = [
        DatasetEntry::new("ie").with_domain("IE"),
        DatasetEntry::new("es").with_domain("ES"),
    ];
    let tables: Tables = HashMap::from([
        ("ie".to_string(), flag_table()),
        ("es".to_string(), flag_table()),
    ]);
    let calls = RefCell::new(Vec::new());
    let references =
        ReferenceData::new().with_scope_context(ScopeContext::tig(Some(TigSubstandard::Sdtm)));
    let report = built(&["INDH"])
        .evaluate_on_submission_with_references(&entries, &references, &Budget::default(), |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(tables.get(id).cloned())
        })
        .unwrap_or_else(|never| match never {});
    let [ie, es] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(ie.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(es.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(diagnostic_path(es), Some("Scope.Use Case"));
    assert_eq!(calls.into_inner(), ["ie"]);

    // An invalid token is a definition error; an empty list is too.
    for use_cases in [["UNKNOWN"].as_slice(), [].as_slice()] {
        let report = built(use_cases)
            .evaluate_on_submission_with_references(
                &entries,
                &references,
                &Budget::default(),
                |_: &str| -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> {
                    panic!("a rejected definition never loads a table")
                },
            )
            .unwrap_or_else(|never| match never {});
        assert_eq!(
            report.status(),
            ExecutionStatus::Error,
            "use_cases: {use_cases:?}"
        );
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some("Scope.Use Case")
        );
    }
}

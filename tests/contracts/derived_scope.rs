//! Derived `Scope.Domains` selectors (`SUPP--`, `AP--`,
//! `SPLIT DATASETS`, `AP SPLIT DATASETS`), the
//! `include_split_datasets` flag, and the `context_domain`
//! resolution used by `Use Case` — every
//! selector reads the declared `DatasetKind`, never the name.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, DatasetKind, ExecutionStatus, MetadataInputError,
    Plan, ReferenceData, Rule, Scope, ScopeContext, Sensitivity, SubmissionReport, TigSubstandard,
    evaluate_rule_on_submission_with_references,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// A Record Data rule checking `FLAG equal_to 1`; `domains` is the
/// raw YAML fragment under `Scope.Domains` (`Classes` admits all).
fn rule(domains: &str) -> String {
    format!(
        "Core:\n  Id: DERIVED01\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:{domains}\
         Outcome:\n  Message: flag set\n\
         Check:\n  all:\n    - name: FLAG\n      operator: equal_to\n      value: 1\n"
    )
}

fn flag_table() -> Vec<RecordBatch> {
    table(
        schema(&[("FLAG", DataType::Int64, true)]),
        vec![("FLAG", int64(&[Some(0), Some(1)]))],
    )
}

type Tables = HashMap<String, Vec<RecordBatch>>;

/// Evaluates `yaml` over `entries`, recording loader calls; each
/// entry's table is a fresh `FLAG` table.
fn eval(yaml: &str, entries: &[DatasetEntry<'_>]) -> (SubmissionReport, Vec<String>) {
    let tables: Tables = entries
        .iter()
        .map(|entry| (entry.id().to_string(), flag_table()))
        .collect();
    let calls = RefCell::new(Vec::new());
    let report = evaluate_rule_on_submission_with_references(
        yaml,
        entries,
        &ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(tables.get(id).cloned())
        },
    )
    .unwrap_or_else(|never| match never {});
    (report, calls.into_inner())
}

fn outcome(report: &core_rs::RuleReport) -> Option<CheckOutcome> {
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    report.outcome()
}

/// `SUPP--` matches the declared `Supplemental` kind only — an
/// ordinary dataset named `SUPPAE` is out of scope, a supplemental
/// dataset with an arbitrary name applies, and an entry without a
/// kind simply never matches: out of scope, no load.
#[test]
fn supp_selector_matches_kind_not_name() {
    let yaml = rule("\n    Include: [SUPP--]\n");
    let entries = [
        DatasetEntry::new("named")
            .with_domain("SUPPAE")
            .with_name("SUPPAE")
            .with_kind(DatasetKind::Regular),
        DatasetEntry::new("supp")
            .with_name("WHATEVER")
            .with_kind(DatasetKind::Supplemental),
        DatasetEntry::new("nokind"),
    ];
    let (report, calls) = eval(&yaml, &entries);

    let [named, supp, nokind] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(named), Some(CheckOutcome::Skip));
    assert_eq!(outcome(supp), Some(CheckOutcome::Fail));
    assert_eq!(supp.record_findings().len(), 1);
    assert_eq!(outcome(nokind), Some(CheckOutcome::Skip));
    let diagnostic = nokind.diagnostic().expect("out-of-scope diagnostic");
    assert_eq!(diagnostic.code, "out_of_scope");
    assert_eq!(diagnostic.path.as_deref(), Some("Scope.Domains"));
    assert_eq!(calls, ["supp"]);
}

/// `AP--` selects `AssociatedPersons` only; `AP SPLIT DATASETS`
/// selects `AssociatedPersonsSplit`; `SPLIT DATASETS` selects
/// `Split` — an AP split does not satisfy the plain split selector.
#[test]
fn ap_and_split_selectors_are_exact() {
    let entries = [
        DatasetEntry::new("ap").with_kind(DatasetKind::AssociatedPersons),
        DatasetEntry::new("split").with_kind(DatasetKind::Split),
        DatasetEntry::new("apsplit").with_kind(DatasetKind::AssociatedPersonsSplit),
    ];

    let (report, _) = eval(&rule("\n    Include: [AP--]\n"), &entries);
    let [ap, split, apsplit] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ap), Some(CheckOutcome::Fail));
    assert_eq!(outcome(split), Some(CheckOutcome::Skip));
    assert_eq!(outcome(apsplit), Some(CheckOutcome::Skip));

    let (report, _) = eval(&rule("\n    Include: [SPLIT DATASETS]\n"), &entries);
    let [ap, split, apsplit] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ap), Some(CheckOutcome::Skip));
    assert_eq!(outcome(split), Some(CheckOutcome::Fail));
    assert_eq!(outcome(apsplit), Some(CheckOutcome::Skip));

    let (report, _) = eval(&rule("\n    Include: [AP SPLIT DATASETS]\n"), &entries);
    let [ap, split, apsplit] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ap), Some(CheckOutcome::Skip));
    assert_eq!(outcome(split), Some(CheckOutcome::Skip));
    assert_eq!(outcome(apsplit), Some(CheckOutcome::Fail));
}

/// Derived and exact items union inside `Include`, and `Exclude`
/// still wins over `Include`. The excluded entry declares both a
/// domain and a kind — neither item matches it.
#[test]
fn mixed_derived_and_exact_selectors() {
    let entries = [
        DatasetEntry::new("ae")
            .with_domain("AE")
            .with_kind(DatasetKind::Regular),
        DatasetEntry::new("supp")
            .with_domain("SUPPAE")
            .with_kind(DatasetKind::Supplemental),
        DatasetEntry::new("dm")
            .with_domain("DM")
            .with_kind(DatasetKind::Regular),
    ];

    let (report, calls) = eval(&rule("\n    Include: [AE, SUPP--]\n"), &entries);
    let [ae, supp, dm] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Fail));
    assert_eq!(outcome(supp), Some(CheckOutcome::Fail));
    assert_eq!(outcome(dm), Some(CheckOutcome::Skip));
    assert_eq!(calls, ["ae", "supp"]);

    // `Exclude` wins: SUPP-- is both included and excluded.
    let (report, calls) = eval(
        &rule("\n    Include: [AE, SUPP--]\n    Exclude: [SUPP--]\n"),
        &entries,
    );
    let [ae, supp, _] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Fail));
    assert_eq!(outcome(supp), Some(CheckOutcome::Skip));
    assert_eq!(calls, ["ae"]);
}

/// `include_split_datasets: true` with no `Include` selects split
/// datasets only; with an `Include` it widens it by OR. A declared
/// empty `Include` under the flag is legal and still split-only.
#[test]
fn include_split_flag_widens_and_selects_splits() {
    let entries = [
        DatasetEntry::new("ae")
            .with_domain("AE")
            .with_kind(DatasetKind::Regular),
        DatasetEntry::new("split").with_kind(DatasetKind::Split),
        DatasetEntry::new("apsplit").with_kind(DatasetKind::AssociatedPersonsSplit),
        DatasetEntry::new("supp")
            .with_domain("XX")
            .with_kind(DatasetKind::Supplemental),
    ];

    // Flag alone: only the two splits apply.
    let (report, calls) = eval(&rule("\n    include_split_datasets: true\n"), &entries);
    let [ae, split, apsplit, supp] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Skip));
    assert_eq!(outcome(split), Some(CheckOutcome::Fail));
    assert_eq!(outcome(apsplit), Some(CheckOutcome::Fail));
    assert_eq!(outcome(supp), Some(CheckOutcome::Skip));
    assert_eq!(calls, ["split", "apsplit"]);

    // Explicit empty Include under the flag is the same.
    let (report, _) = eval(
        &rule("\n    Include: []\n    include_split_datasets: true\n"),
        &entries,
    );
    let [ae, split, apsplit, _] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Skip));
    assert_eq!(outcome(split), Some(CheckOutcome::Fail));
    assert_eq!(outcome(apsplit), Some(CheckOutcome::Fail));

    // Flag widens a plain exact Include.
    let (report, calls) = eval(
        &rule("\n    Include: [AE]\n    include_split_datasets: true\n"),
        &entries,
    );
    let [ae, split, apsplit, supp] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Fail));
    assert_eq!(outcome(split), Some(CheckOutcome::Fail));
    assert_eq!(outcome(apsplit), Some(CheckOutcome::Fail));
    assert_eq!(outcome(supp), Some(CheckOutcome::Skip));
    assert_eq!(calls, ["ae", "split", "apsplit"]);
}

/// `include_split_datasets: false` excludes declared splits even
/// under `Include: [ALL]`; an entry without a kind is no split the
/// flag could reject, so it evaluates like any other entry.
#[test]
fn include_split_false_excludes() {
    let entries = [
        DatasetEntry::new("ae")
            .with_domain("AE")
            .with_kind(DatasetKind::Regular),
        DatasetEntry::new("split").with_kind(DatasetKind::Split),
        DatasetEntry::new("supp").with_kind(DatasetKind::Supplemental),
        DatasetEntry::new("nokind"),
    ];
    let (report, calls) = eval(
        &rule("\n    Include: [ALL]\n    include_split_datasets: false\n"),
        &entries,
    );
    let [ae, split, supp, nokind] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Fail));
    assert_eq!(outcome(split), Some(CheckOutcome::Skip));
    assert_eq!(outcome(supp), Some(CheckOutcome::Fail));
    assert_eq!(outcome(nokind), Some(CheckOutcome::Fail));
    assert_eq!(nokind.record_findings().len(), 1);
    assert_eq!(calls, ["ae", "supp", "nokind"]);
}

/// A code-built `Scope` carries the flag the same way.
#[test]
fn built_scope_include_split() {
    let built = |flag: Option<bool>| {
        let mut scope = Scope::default().with_classes_include(vec!["ALL".to_string()]);
        if let Some(flag) = flag {
            scope = scope.with_include_split_datasets(flag);
        }
        Rule::record_data(
            Plan::all([Plan::equal_to(
                Column::Name("FLAG".to_string()),
                scalar_int64(Some(1)),
            )]),
            "flag set",
            Sensitivity::Record,
        )
        .with_scope(scope)
    };

    let entries = [
        DatasetEntry::new("ae")
            .with_domain("AE")
            .with_kind(DatasetKind::Regular),
        DatasetEntry::new("split").with_kind(DatasetKind::Split),
    ];
    let tables: Tables = HashMap::from([
        ("ae".to_string(), flag_table()),
        ("split".to_string(), flag_table()),
    ]);

    let report = built(Some(true))
        .evaluate_on_submission_with_references(
            &entries,
            &ReferenceData::new(),
            &Budget::default(),
            |id| Ok::<_, std::convert::Infallible>(tables.get(id).cloned()),
        )
        .unwrap_or_else(|never| match never {});
    let [ae, split] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Skip));
    assert_eq!(outcome(split), Some(CheckOutcome::Fail));

    let report = built(Some(false))
        .evaluate_on_submission_with_references(
            &entries,
            &ReferenceData::new(),
            &Budget::default(),
            |id| Ok::<_, std::convert::Infallible>(tables.get(id).cloned()),
        )
        .unwrap_or_else(|never| match never {});
    let [ae, split] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Fail));
    assert_eq!(outcome(split), Some(CheckOutcome::Skip));
}

/// `Use Case` resolves the context domain: a derived dataset is
/// filtered on its `parent_domain`, not its own `domain` attribute.
#[test]
fn use_case_resolves_parent_domain() {
    let yaml = format!(
        "Core:\n  Id: DERIVED02\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Use Case: INDH\n\
         Outcome:\n  Message: flag set\n\
         Check:\n  all:\n    - name: FLAG\n      operator: equal_to\n      value: 1\n"
    );
    let entries = [
        // SUPPAE reports the AE parent's INDH use case.
        DatasetEntry::new("suppae")
            .with_domain("SUPPAE")
            .with_kind(DatasetKind::Supplemental)
            .with_parent_domain("AE"),
        // SUPPMB derives from MB — out of scope for INDH even
        // though its own domain attribute is SUPP-prefixed.
        DatasetEntry::new("suppmb")
            .with_domain("SUPPMB")
            .with_kind(DatasetKind::Supplemental)
            .with_parent_domain("MB"),
        // A declared derived kind without a parent belongs to no
        // use-case domain list — out of scope, never loaded.
        DatasetEntry::new("orphan").with_kind(DatasetKind::Supplemental),
    ];
    let tables: Tables = entries
        .iter()
        .map(|entry| (entry.id().to_string(), flag_table()))
        .collect();
    let calls = RefCell::new(Vec::new());
    let references =
        ReferenceData::new().with_scope_context(ScopeContext::tig(Some(TigSubstandard::Sdtm)));
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &entries,
        &references,
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(tables.get(id).cloned())
        },
    )
    .unwrap_or_else(|never| match never {});

    let [suppae, suppmb, orphan] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(suppae.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(suppae.record_findings().len(), 1);
    assert_eq!(suppmb.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(orphan.status(), ExecutionStatus::Succeeded);
    assert_eq!(orphan.outcome(), Some(CheckOutcome::Skip));
    let diagnostic = orphan.diagnostic().expect("out-of-scope diagnostic");
    assert_eq!(diagnostic.code, "out_of_scope");
    assert_eq!(diagnostic.path.as_deref(), Some("Scope.Use Case"));
    assert_eq!(calls.into_inner(), ["suppae"]);
}

/// Only submitted domain codes count, regardless of parent metadata.
#[test]
fn study_domains_uses_declared_domains() {
    let entries = [
        DatasetEntry::new("ae").with_domain("AE"),
        DatasetEntry::new("supplb")
            .with_domain("SUPPLB")
            .with_kind(DatasetKind::Supplemental)
            .with_parent_domain("LB"),
        DatasetEntry::new("ae1")
            .with_domain("AE")
            .with_kind(DatasetKind::Split),
    ];
    let result = core_rs::operations::study_domains(&entries, &Budget::default()).unwrap();
    assert_eq!(
        result.values(),
        &["AE".to_string(), "SUPPLB".to_string()][..]
    );

    let missing = [DatasetEntry::new("splitdm")
        .with_kind(DatasetKind::Split)
        .with_parent_domain("DM")];
    assert_eq!(
        core_rs::operations::study_domains(&missing, &Budget::default()),
        Err(MetadataInputError::MissingDomain)
    );
}

/// Plain entries need no kind attribute: `ALL` admits, exact names
/// match `domain`, an absent `Domains` selector filters nothing —
/// and an exact name never matches a missing domain, so the
/// attribute-less entry is simply out of scope.
#[test]
fn plain_entries_scope_membership() {
    let entries = [
        DatasetEntry::new("ae").with_domain("AE"),
        DatasetEntry::new("dm").with_domain("DM"),
        DatasetEntry::new("plain"),
    ];

    let (report, calls) = eval(&rule("\n    Include: [ALL]\n"), &entries);
    assert!(
        report
            .reports()
            .iter()
            .all(|r| r.outcome() == Some(CheckOutcome::Fail))
    );
    assert_eq!(calls, ["ae", "dm", "plain"]);

    let (report, calls) = eval(&rule("\n    Include: [AE]\n"), &entries);
    let [ae, dm, plain] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Fail));
    assert_eq!(outcome(dm), Some(CheckOutcome::Skip));
    // An exact selector never matches a missing domain: a definite
    // exclusion, diagnosed like any domain mismatch.
    assert_eq!(outcome(plain), Some(CheckOutcome::Skip));
    let diagnostic = plain.diagnostic().expect("out-of-scope diagnostic");
    assert_eq!(diagnostic.code, "out_of_scope");
    assert_eq!(diagnostic.path.as_deref(), Some("Scope.Domains"));
    assert_eq!(calls, ["ae"]);
}

/// A non-plain flag value is a definition error, `SQ--` is the
/// supplemental-domain alias resolved from the declared kind, and
/// `Domain Presence Check against Define XML` rejects the split flag.
#[test]
fn derived_scope_definition_errors() {
    let entries = [DatasetEntry::new("ae").with_domain("AE")];

    for domains in [
        "\n    include_split_datasets: \"true\"\n",
        "\n    include_split_datasets: yes\n",
        "\n    Exclude: []\n    include_split_datasets: true\n",
    ] {
        let (report, calls) = eval(&rule(domains), &entries);
        assert_eq!(report.status(), ExecutionStatus::Error, "domains:{domains}");
        assert!(report.reports().is_empty());
        assert!(calls.is_empty());
    }

    // `SQ--` is an alias of `SUPP--`: without a declared kind the
    // alias never matches and the target is out of scope, a declared
    // supplemental dataset is in scope, and a declared
    // non-supplemental dataset is out of scope.
    let sq_entries = [
        DatasetEntry::new("sq-nokind").with_domain("AE"),
        DatasetEntry::new("sq-supp")
            .with_domain("QS")
            .with_kind(DatasetKind::Supplemental),
        DatasetEntry::new("sq-regular")
            .with_domain("AE")
            .with_kind(DatasetKind::Regular),
    ];
    let (report, calls) = eval(&rule("\n    Include: [SQ--]\n"), &sq_entries);
    let [nokind, supplemental, regular] = report.reports() else {
        panic!("one report per SQ-- entry");
    };
    assert_eq!(outcome(nokind), Some(CheckOutcome::Skip));
    let diagnostic = nokind.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "out_of_scope");
    assert_eq!(diagnostic.path.as_deref(), Some("Scope.Domains"));
    assert_eq!(outcome(supplemental), Some(CheckOutcome::Fail));
    assert_eq!(supplemental.record_findings().len(), 1);
    assert_eq!(outcome(regular), Some(CheckOutcome::Skip));
    let diagnostic = regular.diagnostic().expect("out-of-scope diagnostic");
    assert_eq!(diagnostic.code, "out_of_scope");
    assert_eq!(diagnostic.path.as_deref(), Some("Scope.Domains"));
    assert_eq!(calls, ["sq-supp"]);

    // Empty Include without the flag is still a definition error.
    let (report, _) = eval(&rule("\n    Include: []\n"), &entries);
    assert_eq!(report.status(), ExecutionStatus::Error);

    // Domain Presence Define is all-scope only — the flag is
    // rejected with the rule's other narrow selectors.
    let presence = format!(
        "Core: {{Id: TEST, Version: \"1\", Status: Draft}}\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Domain Presence Check against Define XML\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n    include_split_datasets: true\n\
         Outcome:\n  Message: domains\n\
         Check:\n  all:\n    - name: dataset\n      operator: equal_to\n      value: AE\n"
    );
    let (report, calls) = eval(&presence, &entries);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.reports().is_empty());
    assert!(calls.is_empty());
}

/// A single-dataset `evaluate_rule` path carries no derived
/// attributes — a derived selector never matches, so the dataset is
/// out of scope and its table never loads.
#[test]
fn single_dataset_entry_without_kind_is_out_of_scope() {
    let yaml = rule("\n    Include: [SUPP--]\n");
    let batches = flag_table();
    let report = evaluate_yaml(&yaml, "ds-test", &batches, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "out_of_scope");
    assert_eq!(diagnostic.path.as_deref(), Some("Scope.Domains"));
}

/// A Record Data rule with an arbitrary raw `Scope` body.
fn rule_with_scope(scope: &str) -> String {
    format!(
        "Core:\n  Id: DERIVED02\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n{scope}\
         Outcome:\n  Message: flag set\n\
         Check:\n  all:\n    - name: FLAG\n      operator: equal_to\n      value: 1\n"
    )
}

/// `Subclasses` matches the declared `subclass` metadata exactly:
/// a named `Include` selects only entries declaring the subclass
/// — a missing subclass is out of scope with the
/// `Scope.Subclasses` diagnostic — `Exclude` passes missing
/// metadata, and exclusion wins over inclusion.
#[test]
fn subclasses_selectors_match_declared_metadata() {
    let entries = [
        DatasetEntry::new("ae")
            .with_domain("AE")
            .with_subclass("ADVERSE EVENT"),
        DatasetEntry::new("tte")
            .with_domain("TT")
            .with_subclass("TIME-TO-EVENT"),
        DatasetEntry::new("plain").with_domain("LB"),
    ];

    let yaml = rule_with_scope(
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Subclasses:\n    Include:\n      - ADVERSE EVENT\n",
    );
    let (report, calls) = eval(&yaml, &entries);
    let [ae, tte, plain] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Fail));
    assert_eq!(outcome(tte), Some(CheckOutcome::Skip));
    assert_eq!(outcome(plain), Some(CheckOutcome::Skip));
    let diagnostic = plain.diagnostic().expect("out-of-scope diagnostic");
    assert_eq!(diagnostic.code, "out_of_scope");
    assert_eq!(diagnostic.path.as_deref(), Some("Scope.Subclasses"));
    assert_eq!(calls, ["ae"]);

    // `ALL` still applies when the attribute is missing.
    let yaml = rule_with_scope(
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Subclasses:\n    Include:\n      - ALL\n",
    );
    let (report, _) = eval(&yaml, &entries);
    assert!(
        report
            .reports()
            .iter()
            .all(|report| report.outcome() == Some(CheckOutcome::Fail))
    );

    // `Exclude` passes missing metadata; exclusion wins over `Include`.
    let yaml = rule_with_scope(
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Subclasses:\n    Include:\n      - ALL\n    Exclude:\n      - ADVERSE EVENT\n",
    );
    let (report, _) = eval(&yaml, &entries);
    let [ae, tte, plain] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Skip));
    assert_eq!(
        ae.diagnostic().unwrap().path.as_deref(),
        Some("Scope.Subclasses")
    );
    assert_eq!(outcome(tte), Some(CheckOutcome::Fail));
    assert_eq!(outcome(plain), Some(CheckOutcome::Fail));
}

/// `Data Structures` matches the declared `data_structure`
/// metadata exactly, as a primary selector without `Classes`.
#[test]
fn data_structures_primary_selector_without_classes() {
    let yaml = rule_with_scope(
        "  Data Structures:\n    Include:\n      - SUBJECT LEVEL ANALYSIS DATASET\n",
    );
    let entries = [
        DatasetEntry::new("adsl")
            .with_domain("ADSL")
            .with_data_structure("SUBJECT LEVEL ANALYSIS DATASET"),
        DatasetEntry::new("adae")
            .with_domain("ADAE")
            .with_data_structure("OCCURRENCE DATA STRUCTURE"),
        DatasetEntry::new("plain").with_domain("ADCM"),
    ];
    let (report, calls) = eval(&yaml, &entries);
    let [adsl, adae, plain] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(adsl), Some(CheckOutcome::Fail));
    assert_eq!(outcome(adae), Some(CheckOutcome::Skip));
    assert_eq!(
        adae.diagnostic().unwrap().path.as_deref(),
        Some("Scope.Data Structures")
    );
    assert_eq!(outcome(plain), Some(CheckOutcome::Skip));
    assert_eq!(
        plain.diagnostic().unwrap().path.as_deref(),
        Some("Scope.Data Structures")
    );
    assert_eq!(calls, ["adsl"]);

    // Exclusion wins over inclusion.
    let yaml = rule_with_scope(
        "  Data Structures:\n    Include:\n      - ALL\n    Exclude:\n      - OCCURRENCE DATA STRUCTURE\n",
    );
    let (report, _) = eval(&yaml, &entries);
    let [adsl, adae, plain] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(adsl), Some(CheckOutcome::Fail));
    assert_eq!(outcome(adae), Some(CheckOutcome::Skip));
    assert_eq!(outcome(plain), Some(CheckOutcome::Fail));
}

/// The ADaM `Data Structures` + `Domains` combination — no
/// `Classes` — narrows by both selectors.
#[test]
fn data_structures_combines_with_domains() {
    let yaml = rule_with_scope(
        "  Data Structures:\n    Include:\n      - ALL\n  Domains:\n    Include:\n      - ADSL\n",
    );
    let entries = [
        DatasetEntry::new("adsl")
            .with_domain("ADSL")
            .with_data_structure("SUBJECT LEVEL ANALYSIS DATASET"),
        DatasetEntry::new("adae")
            .with_domain("ADAE")
            .with_data_structure("OCCURRENCE DATA STRUCTURE"),
    ];
    let (report, calls) = eval(&yaml, &entries);
    let [adsl, adae] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(adsl), Some(CheckOutcome::Fail));
    assert_eq!(outcome(adae), Some(CheckOutcome::Skip));
    assert_eq!(
        adae.diagnostic().unwrap().path.as_deref(),
        Some("Scope.Domains")
    );
    assert_eq!(calls, ["adsl"]);
}

/// `Datasets` plain entries match the declared `name` — falling
/// back to `domain` — while the derived tokens match the declared
/// kind; exclusion wins.
#[test]
fn datasets_selector_names_and_derived_tokens() {
    let entries = [
        DatasetEntry::new("ae").with_domain("AE").with_name("AE"),
        DatasetEntry::new("renamed")
            .with_domain("QS")
            .with_name("CUST")
            .with_kind(DatasetKind::Regular),
        DatasetEntry::new("domainonly").with_domain("LB"),
        DatasetEntry::new("supp")
            .with_name("WHATEVER")
            .with_kind(DatasetKind::Supplemental),
    ];

    let yaml = rule_with_scope(
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Datasets:\n    Include:\n      - AE\n      - CUST\n      - LB\n",
    );
    let (report, _) = eval(&yaml, &entries);
    let [ae, renamed, domainonly, supp] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Fail));
    assert_eq!(outcome(renamed), Some(CheckOutcome::Fail));
    // `name` wins over `domain` when both are declared.
    assert_eq!(outcome(domainonly), Some(CheckOutcome::Fail));
    assert_eq!(outcome(supp), Some(CheckOutcome::Skip));
    assert_eq!(
        supp.diagnostic().unwrap().path.as_deref(),
        Some("Scope.Datasets")
    );

    // The derived tokens match the declared kind — `SQ--` aliases
    // `SUPP--` — and exclusion wins over inclusion.
    let yaml = rule_with_scope(
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Datasets:\n    Include:\n      - SQ--\n",
    );
    let (report, _) = eval(&yaml, &entries);
    let [ae, renamed, domainonly, supp] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Skip));
    assert_eq!(outcome(renamed), Some(CheckOutcome::Skip));
    assert_eq!(outcome(domainonly), Some(CheckOutcome::Skip));
    assert_eq!(outcome(supp), Some(CheckOutcome::Fail));

    let yaml = rule_with_scope(
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Datasets:\n    Include:\n      - ALL\n    Exclude:\n      - SUPP--\n",
    );
    let (report, _) = eval(&yaml, &entries);
    let [ae, _, _, supp] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Fail));
    assert_eq!(outcome(supp), Some(CheckOutcome::Skip));
}

/// `Dataset or Domain or Item Group` matches the declared `name`,
/// `domain`, or `item_group_oid`; its split flag mirrors `Domains`.
#[test]
fn dataset_or_domain_selector_matches_name_domain_and_item_group() {
    let entries = [
        DatasetEntry::new("ae").with_domain("AE").with_name("AE"),
        DatasetEntry::new("ig")
            .with_domain("QS")
            .with_item_group_oid("IGQS"),
        DatasetEntry::new("split")
            .with_domain("LB")
            .with_name("LBSPLIT")
            .with_kind(DatasetKind::Split),
        DatasetEntry::new("plain").with_domain("CM"),
    ];
    let yaml = rule_with_scope(
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Dataset or Domain or Item Group:\n    Include:\n      - AE\n      - IGQS\n",
    );
    let (report, _) = eval(&yaml, &entries);
    let [ae, ig, split, plain] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Fail));
    assert_eq!(outcome(ig), Some(CheckOutcome::Fail));
    assert_eq!(outcome(split), Some(CheckOutcome::Skip));
    assert_eq!(outcome(plain), Some(CheckOutcome::Skip));
    assert_eq!(
        plain.diagnostic().unwrap().path.as_deref(),
        Some("Scope.Dataset or Domain or Item Group")
    );

    // `include_split_datasets: true` widens the inclusion by
    // declared splits.
    let yaml = rule_with_scope(
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Dataset or Domain or Item Group:\n    Include:\n      - AE\n    include_split_datasets: true\n",
    );
    let (report, _) = eval(&yaml, &entries);
    let [ae, ig, split, plain] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Fail));
    assert_eq!(outcome(ig), Some(CheckOutcome::Skip));
    assert_eq!(outcome(split), Some(CheckOutcome::Fail));
    assert_eq!(outcome(plain), Some(CheckOutcome::Skip));

    // `include_split_datasets: false` excludes declared splits that
    // a named entry would otherwise select.
    let yaml = rule_with_scope(
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Dataset or Domain or Item Group:\n    Include:\n      - LB\n    include_split_datasets: false\n",
    );
    let (report, _) = eval(&yaml, &entries);
    let [_, _, split, _] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(split), Some(CheckOutcome::Skip));

    // Exclusion wins over inclusion.
    let yaml = rule_with_scope(
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Dataset or Domain or Item Group:\n    Include:\n      - ALL\n    Exclude:\n      - AE\n",
    );
    let (report, _) = eval(&yaml, &entries);
    let [ae, ig, _, plain] = report.reports() else {
        panic!("one report per entry");
    };
    assert_eq!(outcome(ae), Some(CheckOutcome::Skip));
    assert_eq!(outcome(ig), Some(CheckOutcome::Fail));
    assert_eq!(outcome(plain), Some(CheckOutcome::Fail));
}

/// Invalid selector entries are definition errors: unknown
/// subclass or data structure names, empty lists, and `ALL` mixed
/// with another entry.
#[test]
fn adjunct_scope_definition_errors() {
    let entries = [DatasetEntry::new("ae").with_domain("AE")];
    for scope in [
        // Unknown subclass name.
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Subclasses:\n    Include:\n      - NOT A SUBCLASS\n",
        // Unknown data structure name.
        "  Data Structures:\n    Include:\n      - NOT A STRUCTURE\n",
        // Empty subclass list.
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Subclasses:\n    Include: []\n",
        // Empty data structure list.
        "  Data Structures:\n    Exclude: []\n",
        // ALL mixed with another subclass entry.
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Subclasses:\n    Include:\n      - ALL\n      - ADVERSE EVENT\n",
        // ALL mixed with another data structure entry.
        "  Data Structures:\n    Include:\n      - ALL\n      - SUBJECT LEVEL ANALYSIS DATASET\n",
        // Unknown dataset-domain entry.
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Datasets:\n    Include:\n      - NOT A DOMAIN!\n",
        // Classes combined with Data Structures is invalid.
        "  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Data Structures:\n    Include:\n      - ALL\n",
        // Classes without Domains is invalid.
        "  Classes:\n    Include: [ALL]\n  Subclasses:\n    Include:\n      - ADVERSE EVENT\n",
        // Unknown selector key.
        "  Data Structures:\n    Include:\n      - ALL\n    include_split_datasets: true\n",
    ] {
        let (report, calls) = eval(&rule_with_scope(scope), &entries);
        assert_eq!(report.status(), ExecutionStatus::Error, "scope: {scope}");
        assert!(report.reports().is_empty());
        assert!(calls.is_empty());
    }
}

/// The ADaM `CORE-000560` shape — `Domain Presence Check` scoped
/// by `Data Structures` + `Domains` without `Classes`: a dataset
/// declaring the subject-level analysis structure satisfies the
/// `ADSL` presence requirement, while an occurrence-only inventory
/// reports the missing dataset.
#[test]
fn adam_data_structures_domain_presence() {
    let yaml = "Core:\n  Id: CORE-000560\n  Version: \"1\"\n  Status: Draft\n\
Description: a test rule\n\
Executability: Fully Executable\n\
Authorities:\n  - Organization: CDISC\n\
Rule Type: Domain Presence Check\n\
Sensitivity: Dataset\n\
Scope:\n  Data Structures:\n    Include:\n      - ALL\n  Domains:\n    Include:\n      - ALL\n\
Outcome:\n  Message: Dataset ADSL does not exist\n\
Check:\n  all:\n    - name: ADSL\n      operator: not_exists\n";

    // ADSL present with the subject-level structure — no finding.
    let entries = [DatasetEntry::new("adsl-id")
        .with_domain("ADSL")
        .with_file_name("adsl.xpt")
        .with_data_structure("SUBJECT LEVEL ANALYSIS DATASET")];
    let (report, _) = eval(yaml, &entries);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert!(
        report
            .reports()
            .iter()
            .all(|report| report.dataset_finding().is_none()),
        "no finding when ADSL is present"
    );

    // ADAE only — the finding reports the missing ADSL.
    let entries = [DatasetEntry::new("adae-id")
        .with_domain("ADAE")
        .with_file_name("adae.xpt")
        .with_data_structure("OCCURRENCE DATA STRUCTURE")];
    let (report, _) = eval(yaml, &entries);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let finding = report
        .reports()
        .iter()
        .find_map(|report| report.dataset_finding())
        .expect("a dataset finding when ADSL is absent");
    assert_eq!(finding.message(), "Dataset ADSL does not exist");
}

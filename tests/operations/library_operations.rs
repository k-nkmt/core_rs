//! The standalone CDISC Library operations over a small real-shaped
//! SDTMIG/model pair: domain scalars, class-filtered domain lists,
//! expected/required selection with the missing-`core` fallback,
//! model column ordering, the `role` filter, and the label scan —
//! plus the reservation lifecycle and the missing-model contract.

use crate::common::{
    batch, evaluate_yaml_entry_with_references, evaluate_yaml_with_references, schema, utf8,
};
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, EvaluationError, ExecutionStatus, LibraryMetadata,
    OutputValue, ReferenceData, operations,
};

/// A small real-shaped SDTMIG: EC under Events with variables
/// declared out of ordinal order (`ECROUTE` Exp, `ECSEQ` Perm,
/// `STUDYID` Req) and DM under Special-Purpose whose `DMROUTE`
/// repeats ECROUTE's label for a distinct name.
const IG_JSON: &str = r#"{
    "version": "3.2",
    "_links": {
        "self": {"href": "/mdr/sdtmig/3-2"},
        "model": {"href": "/mdr/sdtm/2-0"}
    },
    "classes": [
        {
            "name": "Events",
            "ordinal": "1",
            "datasets": [
                {
                    "name": "EC",
                    "ordinal": "3",
                    "label": "EC as collected",
                    "datasetVariables": [
                        {
                            "name": "ECROUTE",
                            "ordinal": "5",
                            "label": "Route of Administration",
                            "simpleDatatype": "Char",
                            "role": "Variable Qualifier",
                            "core": "Exp"
                        },
                        {
                            "name": "ECSEQ",
                            "ordinal": "4",
                            "label": "Sequence Number",
                            "simpleDatatype": "Num",
                            "role": "Record Qualifier",
                            "core": "Perm"
                        },
                        {
                            "name": "STUDYID",
                            "ordinal": "1",
                            "label": "Study Identifier",
                            "simpleDatatype": "Char",
                            "role": "Identifier",
                            "core": "Req"
                        }
                    ]
                }
            ]
        },
        {
            "name": "Special-Purpose",
            "ordinal": "2",
            "datasets": [
                {
                    "name": "DM",
                    "ordinal": "1",
                    "label": "Demographics",
                    "datasetVariables": [
                        {
                            "name": "DMROUTE",
                            "ordinal": "2",
                            "label": "Route of Administration",
                            "simpleDatatype": "Char",
                            "role": "Variable Qualifier"
                        },
                        {
                            "name": "UNLABELLED",
                            "ordinal": "3",
                            "simpleDatatype": "Char"
                        }
                    ]
                }
            ]
        }
    ]
}"#;

/// The linked model: `GENERAL OBSERVATIONS` carries the two
/// Identifiers and one Timing variable, Events carries the required
/// `--SEQ` and a core-less `--DECOD`, and a model-only ZZ domain
/// exercises the same-domain model record's first position.
const MODEL_JSON: &str = r#"{
    "version": "2.0",
    "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
    "classes": [
        {
            "name": "General Observations",
            "ordinal": "1",
            "classVariables": [
                {"name": "STUDYID", "ordinal": "1", "role": "Identifier", "simpleDatatype": "Char"},
                {"name": "USUBJID", "ordinal": "2", "role": "Identifier", "simpleDatatype": "Char"},
                {"name": "--DTC", "ordinal": "4", "role": "Timing", "simpleDatatype": "Char"}
            ]
        },
        {
            "name": "Events",
            "ordinal": "2",
            "classVariables": [
                {"name": "--SEQ", "ordinal": "1", "role": "Record Qualifier", "simpleDatatype": "Num", "core": "Req"},
                {"name": "--DECOD", "ordinal": "2", "role": "Variable Qualifier", "simpleDatatype": "Char"}
            ],
            "datasets": [
                {
                    "name": "ZZ",
                    "ordinal": "9",
                    "datasetVariables": [
                        {"name": "ZZONLY", "ordinal": "1", "role": "Identifier", "core": "Perm"}
                    ]
                }
            ]
        }
    ]
}"#;

fn library() -> LibraryMetadata {
    LibraryMetadata::from_json(
        "sdtmig",
        "3-2",
        IG_JSON,
        Some(MODEL_JSON),
        &Budget::default(),
    )
    .expect("the fixture parses")
}

fn library_without_model() -> LibraryMetadata {
    LibraryMetadata::from_json("sdtmig", "3-2", IG_JSON, None, &Budget::default())
        .expect("the fixture parses")
}

fn names(list: &core_rs::operations::StringList) -> Vec<&str> {
    list.values().iter().map(String::as_str).collect()
}

/// `domain_is_custom`/`domain_label` read the IG only — a
/// model-only domain still counts as custom.
#[test]
fn domain_scalars() {
    let library = library();
    assert!(!operations::domain_is_custom(&library, "EC"));
    assert!(!operations::domain_is_custom(&library, "dm"));
    assert!(operations::domain_is_custom(&library, "XY"));
    // ZZ exists only in the model — custom from the IG's view.
    assert!(operations::domain_is_custom(&library, "ZZ"));

    assert_eq!(
        operations::domain_label(&library, "EC"),
        Some("EC as collected")
    );
    assert_eq!(
        operations::domain_label(&library, "DM"),
        Some("Demographics")
    );
    assert_eq!(operations::domain_label(&library, "XY"), None);
}

/// IG domains in ordinal order, filtered by the canonical class
/// alias — an unknown class yields an empty list.
#[test]
fn standard_domains_by_class() {
    let library = library();
    let budget = Budget::default();
    assert_eq!(
        names(&operations::standard_domains(&library, None, &budget).unwrap()),
        ["DM", "EC"]
    );
    assert_eq!(
        names(&operations::standard_domains(&library, Some("Events"), &budget).unwrap()),
        ["EC"]
    );
    // The `Special-Purpose` alias canonicalizes case-insensitively.
    assert_eq!(
        names(&operations::standard_domains(&library, Some("SPECIAL PURPOSE"), &budget).unwrap()),
        ["DM"]
    );
    assert_eq!(
        names(&operations::standard_domains(&library, Some("No Such Class"), &budget).unwrap()),
        [] as [&str; 0]
    );
}

/// `get_column_order_from_library` merges an observational domain's
/// model order with IG metadata/extras; non-observational and
/// model-less domains fall back to the IG ordinal order, and an
/// unknown domain is empty.
#[test]
fn column_order_merges_model_order_and_falls_back_to_ig() {
    let library = library();
    let budget = Budget::default();
    assert_eq!(
        names(&operations::get_column_order_from_library(&library, "EC", &budget).unwrap()),
        ["STUDYID", "USUBJID", "ECSEQ", "ECDECOD", "ECROUTE", "ECDTC"]
    );
    assert_eq!(
        names(&operations::get_column_order_from_library(&library, "DM", &budget).unwrap()),
        ["DMROUTE", "UNLABELLED"]
    );
    assert_eq!(
        names(&operations::get_column_order_from_library(&library, "XY", &budget).unwrap()),
        [] as [&str; 0]
    );

    // `--` names in the IG expand against the uppercase domain.
    let ig = r#"{
        "version": "3.2",
        "_links": {"self": {"href": "/mdr/sdtmig/3-2"}},
        "classes": [
            {
                "name": "Findings",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "FT",
                        "ordinal": "1",
                        "datasetVariables": [
                            {"name": "--TESTCD", "ordinal": "2"},
                            {"name": "STUDYID", "ordinal": "1"}
                        ]
                    }
                ]
            }
        ]
    }"#;
    let library = LibraryMetadata::from_json("sdtmig", "3.2", ig, None, &budget).unwrap();
    assert_eq!(
        names(&operations::get_column_order_from_library(&library, "ft", &budget).unwrap()),
        ["STUDYID", "FTTESTCD"]
    );
}

/// `expected` selects `core="Exp"` only; `required` selects
/// `core="Req"` plus the missing-`core` model defaults — the IG's
/// `Perm` ECSEQ shadows the model's required `--SEQ`, and the IG's
/// STUDYID suppresses the model's same-named default.
#[test]
fn expected_and_required_variables() {
    let library = library();
    let budget = Budget::default();
    assert_eq!(
        names(&operations::expected_variables(&library, "EC", None, &budget).unwrap()),
        ["ECROUTE"]
    );
    assert_eq!(
        names(&operations::required_variables(&library, "EC", Some("Events"), &budget).unwrap()),
        ["STUDYID", "USUBJID"]
    );

    // A custom domain resolves through the selected observational
    // class: the defaults plus the expanded `--SEQ`.
    assert_eq!(
        names(&operations::required_variables(&library, "XY", Some("Events"), &budget).unwrap()),
        ["STUDYID", "USUBJID", "XYSEQ"]
    );
    assert_eq!(
        names(&operations::expected_variables(&library, "XY", Some("Events"), &budget).unwrap()),
        [] as [&str; 0]
    );

    // A custom domain with a model but no eligible class yields
    // empty — distinct from a missing model.
    assert_eq!(
        names(&operations::required_variables(&library, "QQ", None, &budget).unwrap()),
        [] as [&str; 0]
    );
}

/// `permissible_variables` selects explicit `core="Perm"` values and
/// missing-core variables in the same IG-first then model-candidate
/// order as the other core lists.
/// A same-named IG variable shadows the model candidate even when the
/// IG variable is not selected, a duplicate model spelling contributes
/// only once, `--` names expand, and a missing `core` uses the CDISC
/// default of permissible.
#[test]
fn permissible_variables_selection_order_and_shadowing() {
    let ig = r#"{
        "version": "3.2",
        "_links": {
            "self": {"href": "/mdr/sdtmig/3-2"},
            "model": {"href": "/mdr/sdtm/2-0"}
        },
        "classes": [
            {
                "name": "Events",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "EV",
                        "ordinal": "1",
                        "datasetVariables": [
                            {"name": "STUDYID", "ordinal": "1", "core": "Req"},
                            {"name": "EVLOCAL", "ordinal": "2", "core": "Perm"},
                            {"name": "EVSHARED", "ordinal": "3", "core": "Exp"},
                            {"name": "EVDUP", "ordinal": "4", "core": "Perm"}
                        ]
                    }
                ]
            }
        ]
    }"#;
    let model = r#"{
        "version": "2.0",
        "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
        "classes": [
            {
                "name": "General Observations",
                "ordinal": "1",
                "classVariables": [
                    {"name": "STUDYID", "ordinal": "1", "role": "Identifier"},
                    {"name": "USUBJID", "ordinal": "2", "role": "Identifier"}
                ]
            },
            {
                "name": "Events",
                "ordinal": "2",
                "classVariables": [
                    {"name": "--SHARED", "ordinal": "1"},
                    {"name": "--DUP", "ordinal": "2"},
                    {"name": "--EXTRA", "ordinal": "3"},
                    {"name": "--NOCORE", "ordinal": "4"}
                ]
            }
        ]
    }"#;
    let budget = Budget::default();
    let library = LibraryMetadata::from_json("sdtmig", "3-2", ig, Some(model), &budget).unwrap();

    assert_eq!(
        names(&operations::permissible_variables(&library, "EV", None, &budget).unwrap()),
        ["EVLOCAL", "EVDUP", "USUBJID", "EVEXTRA", "EVNOCORE"]
    );
    assert_eq!(
        names(&operations::permissible_variables(&library, "XY", Some("Events"), &budget).unwrap()),
        [
            "STUDYID", "USUBJID", "XYSHARED", "XYDUP", "XYEXTRA", "XYNOCORE",
        ]
    );

    // A custom domain with a model but no observational class yields
    // an empty list rather than inventing model variables.
    assert_eq!(
        names(&operations::permissible_variables(&library, "QQ", None, &budget).unwrap()),
        [] as [&str; 0]
    );
}

/// The model order is `GENERAL OBSERVATIONS` Identifiers, the
/// selected class's expanded variables, then Timing roles; a
/// same-domain model record leads. `get_parent_model_column_order`
/// delegates with the parent named directly.
#[test]
fn model_column_order() {
    let library = library();
    let budget = Budget::default();
    let expected = ["STUDYID", "USUBJID", "ECSEQ", "ECDECOD", "ECDTC"];
    // The IG domain's own class selects Events even without an
    // explicit `dataset_class`.
    assert_eq!(
        names(&operations::get_model_column_order(&library, "EC", None, &budget).unwrap()),
        expected
    );
    assert_eq!(
        names(
            &operations::get_model_column_order(&library, "EC", Some("Events"), &budget).unwrap()
        ),
        expected
    );
    assert_eq!(
        names(
            &operations::get_parent_model_column_order(&library, "EC", Some("Events"), &budget)
                .unwrap()
        ),
        expected
    );

    // A non-observational class with no model domain record is
    // empty — the class fallback never invents variables.
    assert_eq!(
        names(&operations::get_model_column_order(&library, "DM", None, &budget).unwrap()),
        [] as [&str; 0]
    );

    // The model-only ZZ domain leads with its own record, then its
    // declared class's supplements — no `dataset_class` needed.
    assert_eq!(
        names(&operations::get_model_column_order(&library, "ZZ", None, &budget).unwrap()),
        ["ZZONLY", "STUDYID", "USUBJID", "ZZSEQ", "ZZDECOD", "ZZDTC"]
    );
}

/// `get_model_filtered_variables` matches `role` exactly — the only
/// adopted key — and rejects anything else.
#[test]
fn model_filtered_variables() {
    let library = library();
    let budget = Budget::default();
    assert_eq!(
        names(
            &operations::get_model_filtered_variables(
                &library,
                "EC",
                Some("Events"),
                "role",
                "Timing",
                &budget
            )
            .unwrap()
        ),
        ["ECDTC"]
    );
    // Exact match — case differs, so nothing survives the filter.
    assert_eq!(
        names(
            &operations::get_model_filtered_variables(
                &library,
                "EC",
                Some("Events"),
                "role",
                "timing",
                &budget
            )
            .unwrap()
        ),
        [] as [&str; 0]
    );
    assert!(matches!(
        operations::get_model_filtered_variables(
            &library,
            "EC",
            Some("Events"),
            "core",
            "Req",
            &budget
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}

/// The label scan traverses every IG domain in ordinal order and
/// repeats matches — `Route of Administration` labels two distinct
/// variables, a missing label never matches, and `role`/`name` are
/// the only adopted attributes.
#[test]
fn label_referenced_metadata() {
    let library = library();
    let budget = Budget::default();
    assert_eq!(
        names(
            &operations::label_referenced_variable_metadata(
                &library,
                "Route of Administration",
                "role",
                &budget
            )
            .unwrap()
        ),
        ["Variable Qualifier", "Variable Qualifier"]
    );
    // Domains in ordinal order — DM before EC.
    assert_eq!(
        names(
            &operations::label_referenced_variable_metadata(
                &library,
                "Route of Administration",
                "name",
                &budget
            )
            .unwrap()
        ),
        ["DMROUTE", "ECROUTE"]
    );
    // Exact match and missing labels do not participate.
    assert_eq!(
        names(
            &operations::label_referenced_variable_metadata(
                &library,
                "route of administration",
                "name",
                &budget
            )
            .unwrap()
        ),
        [] as [&str; 0]
    );
    assert!(matches!(
        operations::label_referenced_variable_metadata(&library, "x", "label", &budget),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}

/// Without a loaded model the model-reading operations raise
/// `MissingReference`; `expected`/`required` still work for an
/// IG-known domain but cannot answer a custom one.
#[test]
fn missing_model_contract() {
    let library = library_without_model();
    let budget = Budget::default();
    for error in [
        operations::get_model_column_order(&library, "EC", Some("Events"), &budget).unwrap_err(),
        operations::get_parent_model_column_order(&library, "EC", Some("Events"), &budget)
            .unwrap_err(),
        operations::get_model_filtered_variables(
            &library,
            "EC",
            Some("Events"),
            "role",
            "Timing",
            &budget,
        )
        .unwrap_err(),
        operations::expected_variables(&library, "XY", Some("Events"), &budget).unwrap_err(),
        operations::required_variables(&library, "XY", Some("Events"), &budget).unwrap_err(),
        operations::permissible_variables(&library, "XY", Some("Events"), &budget).unwrap_err(),
    ] {
        assert!(
            matches!(error, EvaluationError::MissingReference { .. }),
            "{error:?}"
        );
    }

    // The IG domain alone answers `expected`/`required` — the
    // model's defaults simply have nothing to add.
    assert_eq!(
        names(&operations::expected_variables(&library, "EC", None, &budget).unwrap()),
        ["ECROUTE"]
    );
    assert_eq!(
        names(&operations::required_variables(&library, "EC", None, &budget).unwrap()),
        ["STUDYID"]
    );
    assert_eq!(
        names(&operations::permissible_variables(&library, "EC", None, &budget).unwrap()),
        ["ECSEQ"]
    );
}

/// The returned `StringList` owns the result reservation: working
/// scratch is already released when the call returns, and the
/// result bytes release when the list drops.
#[test]
fn result_reservation_releases_on_drop() {
    let library = library();
    let budget = Budget::new(None, None);
    assert_eq!(budget.usage(), (0, 0));
    let list = operations::standard_domains(&library, None, &budget).unwrap();
    let (working, result) = budget.usage();
    assert_eq!(working, 0);
    assert!(result > 0);
    drop(list);
    assert_eq!(budget.usage(), (0, 0));
}

/// A zero-limit budget fails every reservation without leaking —
/// usage returns to zero after each rejected call.
#[test]
fn zero_limit_failures_do_not_leak() {
    let library = library();
    let no_working = Budget::new(Some(0), None);
    assert!(matches!(
        operations::get_column_order_from_library(&library, "EC", &no_working),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(no_working.usage(), (0, 0));
    assert!(matches!(
        operations::get_model_column_order(&library, "EC", Some("Events"), &no_working),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(no_working.usage(), (0, 0));

    let no_result = Budget::new(None, Some(0));
    assert!(matches!(
        operations::standard_domains(&library, None, &no_result),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(no_result.usage(), (0, 0));
}

/// A `Findings About` selection interleaves with `Findings`: the
/// Findings `--TEST` split keeps `FATEST` first, the selection's own
/// variables sit between the Findings segments, and a same-named
/// Findings About variable overrides the Findings one — position and
/// attributes both.
const FINDINGS_ABOUT_MODEL_JSON: &str = r#"{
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
                {"name": "--TEST", "ordinal": "1", "role": "Topic"},
                {"name": "--END", "ordinal": "2", "role": "Identifier"}
            ]
        },
        {
            "name": "Findings About",
            "ordinal": "3",
            "classVariables": [
                {"name": "--FOCUS", "ordinal": "1", "role": "Topic"},
                {"name": "--END", "ordinal": "2", "role": "Timing"}
            ]
        }
    ]
}"#;

fn findings_about_library() -> LibraryMetadata {
    LibraryMetadata::from_json(
        "sdtmig",
        "3-2",
        IG_JSON,
        Some(FINDINGS_ABOUT_MODEL_JSON),
        &Budget::default(),
    )
    .expect("the fixture parses")
}

/// The custom FA domain resolves `Findings About` against the
/// Findings sequence: `FATEST, FAFOCUS, FAEND` between the
/// `GENERAL OBSERVATIONS` Identifiers and Timing tail.
#[test]
fn findings_about_interleaves_with_findings() {
    let library = findings_about_library();
    let budget = Budget::default();
    let order = operations::get_model_column_order(&library, "FA", Some("Findings About"), &budget)
        .unwrap();
    assert_eq!(
        names(&order),
        ["STUDYID", "USUBJID", "FATEST", "FAFOCUS", "FAEND", "FADTC"]
    );

    // The Findings About `--END` overrides the Findings one —
    // `Timing` selects it and the GO Timing variable.
    let timing = operations::get_model_filtered_variables(
        &library,
        "FA",
        Some("Findings About"),
        "role",
        "Timing",
        &budget,
    )
    .unwrap();
    assert_eq!(names(&timing), ["FAEND", "FADTC"]);
}

/// `get_library_class_domains` uses exact class text and IG ordinal
/// order; unlike `standard_domains`, no case or alias normalization
/// applies. `related_domain_is_custom` is the same custom-domain read
/// over an explicitly related parent domain.
#[test]
fn class_domains_exact_matching_and_related_domain_custom_flag() {
    let library = library();
    let budget = Budget::default();
    assert_eq!(
        names(&operations::get_library_class_domains(&library, None, &budget).unwrap()),
        ["DM", "EC"]
    );
    assert_eq!(
        names(&operations::get_library_class_domains(&library, Some("Events"), &budget).unwrap()),
        ["EC"]
    );
    assert!(
        operations::get_library_class_domains(&library, Some("EVENTS"), &budget)
            .unwrap()
            .values()
            .is_empty()
    );
    assert_eq!(
        names(
            &operations::get_library_class_domains(&library, Some("Special-Purpose"), &budget)
                .unwrap()
        ),
        ["DM"]
    );
    assert!(
        operations::get_library_class_domains(&library, Some("SPECIAL PURPOSE"), &budget)
            .unwrap()
            .values()
            .is_empty()
    );
    assert!(!operations::related_domain_is_custom(&library, "EC"));
    assert!(operations::related_domain_is_custom(&library, "XX"));
}

/// YAML `related_domain_is_custom` reads the entry's explicit parent
/// domain; a missing parent is the shared missing-attribute input
/// insufficiency rather than a false custom flag.
#[test]
fn related_domain_is_custom_rule_reads_explicit_parent_domain() {
    let yaml = r#"Core:
  Id: TESTRELATEDCUSTOM
  Version: "1"
  Status: Draft
Description: related custom domain
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: custom parent domain
Operations:
  - id: $related_custom
    operator: related_domain_is_custom
Check:
  all:
    - name: $related_custom
      operator: equal_to
      value: true
"#;
    let submitted = schema(&[("V", DataType::Utf8, true)]);
    let batches = vec![batch(submitted.clone(), vec![("V", utf8(&[Some("x")]))])];
    let references = ReferenceData::new().with_library(library());
    let evaluate = |parent: Option<&str>| {
        let entry = DatasetEntry::new("suppxx.xpt")
            .with_domain("SUPPXX")
            .with_schema(batches[0].schema_ref().as_ref());
        let entry = match parent {
            Some(parent) => entry.with_parent_domain(parent),
            None => entry,
        };
        evaluate_yaml_entry_with_references(yaml, entry, &batches, &references, &Budget::default())
    };
    let custom = evaluate(Some("XX"));
    assert_eq!(custom.status(), ExecutionStatus::Succeeded);
    assert_eq!(custom.outcome(), Some(CheckOutcome::Fail));
    let standard = evaluate(Some("EC"));
    assert_eq!(standard.outcome(), Some(CheckOutcome::Pass));
    let missing = evaluate(None);
    assert_eq!(missing.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        missing
            .diagnostic()
            .map(|diagnostic| diagnostic.code.as_ref()),
        Some("missing_attribute")
    );
}

/// YAML `get_library_class_domains` evaluates as an ordinary Library
/// text-list producer and preserves its exact class filter in output.
#[test]
fn library_class_domains_rule_output_uses_exact_class_filter() {
    let yaml = r#"Core:
  Id: TESTCLASSDOMAINS
  Version: "1"
  Status: Draft
Description: library class domains
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [EC]}
Outcome:
  Message: fail
  Output Variables: [$class_domains]
Operations:
  - id: $class_domains
    operator: get_library_class_domains
    domain_class: Events
Check:
  all:
    - name: V
      operator: equal_to
      value: bad
      value_is_literal: true
"#;
    let submitted = schema(&[("V", DataType::Utf8, true)]);
    let batches = vec![batch(submitted, vec![("V", utf8(&[Some("bad")]))])];
    let report = evaluate_yaml_with_references(
        yaml,
        "ec.xpt",
        &batches,
        "EC",
        "Events",
        &ReferenceData::new().with_library(library()),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let finding = &report.record_findings()[0];
    let OutputValue::StringList(domains) = &finding.values()[0].value() else {
        panic!("class domains output must be a string list")
    };
    assert_eq!(domains.values(), &["EC".to_string()]);
}

/// `variable_names` reads only the IG, in domain then variable order;
/// model-only `ZZONLY` is absent.
#[test]
fn variable_names_follow_ig_order_and_exclude_model_variables() {
    let library = library();
    let budget = Budget::default();
    assert_eq!(
        names(&operations::variable_names(&library, &budget).unwrap()),
        ["DMROUTE", "UNLABELLED", "STUDYID", "ECSEQ", "ECROUTE"]
    );
}

/// `--` names in `variable_names` expand against their own IG domain,
/// and repeated expanded names keep only their first occurrence.
#[test]
fn variable_names_expand_prefixed_names_and_deduplicate() {
    let expanded_ig = IG_JSON.replace("\"name\": \"UNLABELLED\"", "\"name\": \"--LBL\"");
    let library = LibraryMetadata::from_json(
        "sdtmig",
        "3-2",
        &expanded_ig,
        Some(MODEL_JSON),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(
        names(&operations::variable_names(&library, &Budget::default()).unwrap()),
        ["DMROUTE", "DMLBL", "STUDYID", "ECSEQ", "ECROUTE"]
    );

    let duplicate_ig = IG_JSON.replace("\"name\": \"UNLABELLED\"", "\"name\": \"ECROUTE\"");
    let library = LibraryMetadata::from_json(
        "sdtmig",
        "3-2",
        &duplicate_ig,
        Some(MODEL_JSON),
        &Budget::default(),
    )
    .unwrap();
    let values = operations::variable_names(&library, &Budget::default()).unwrap();
    assert_eq!(names(&values), ["DMROUTE", "ECROUTE", "STUDYID", "ECSEQ"]);
}

/// Dataset filtering matches `role` exactly, expands model `--` names,
/// intersects with the submitted schema, and keeps Library rather than
/// schema order.
#[test]
fn dataset_filtered_variables_intersect_schema_in_library_order() {
    let library = library();
    let budget = Budget::default();
    let submitted = schema(&[
        ("ECDTC", DataType::Utf8, true),
        ("ECDECOD", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("STUDYID", DataType::Utf8, true),
        ("ECROUTE", DataType::Utf8, true),
    ]);
    let qualifiers = operations::get_dataset_filtered_variables(
        &library,
        "EC",
        Some("Events"),
        &submitted,
        "role",
        "Variable Qualifier",
        &budget,
    )
    .unwrap();
    assert_eq!(names(&qualifiers), ["ECROUTE", "ECDECOD"]);

    let identifiers = operations::get_dataset_filtered_variables(
        &library,
        "EC",
        Some("Events"),
        &submitted,
        "role",
        "Identifier",
        &budget,
    )
    .unwrap();
    assert_eq!(names(&identifiers), ["STUDYID", "USUBJID"]);

    let timing = operations::get_dataset_filtered_variables(
        &library,
        "EC",
        Some("Events"),
        &submitted,
        "role",
        "Timing",
        &budget,
    )
    .unwrap();
    assert_eq!(names(&timing), ["ECDTC"]);
}

/// An IG variable shadows a same-named model variable even when their
/// roles differ: model `--ROUTE` expands to ECROUTE but cannot win the
/// Timing filter because IG ECROUTE is a Variable Qualifier.
#[test]
fn dataset_filtered_variables_ig_shadowing_decides_the_role() {
    let shadow_model = MODEL_JSON
        .replace("--DECOD", "--ROUTE")
        .replace("\"role\": \"Variable Qualifier\"", "\"role\": \"Timing\"");
    let library = LibraryMetadata::from_json(
        "sdtmig",
        "3-2",
        IG_JSON,
        Some(&shadow_model),
        &Budget::default(),
    )
    .unwrap();
    let submitted = schema(&[
        ("ECROUTE", DataType::Utf8, true),
        ("ECDTC", DataType::Utf8, true),
    ]);
    let timing = operations::get_dataset_filtered_variables(
        &library,
        "EC",
        Some("Events"),
        &submitted,
        "role",
        "Timing",
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(names(&timing), ["ECDTC"]);
}

/// Class matching is ASCII case-insensitive for the observational
/// class names, so `FINDINGS` and `Findings` select the same model
/// candidates for a custom domain.
#[test]
fn dataset_filtered_variables_findings_class_is_case_insensitive() {
    let library = library();
    let budget = Budget::default();
    let submitted = schema(&[("XYDTC", DataType::Utf8, true)]);
    for class in ["FINDINGS", "Findings"] {
        let timing = operations::get_dataset_filtered_variables(
            &library,
            "XY",
            Some(class),
            &submitted,
            "role",
            "Timing",
            &budget,
        )
        .unwrap();
        assert_eq!(names(&timing), ["XYDTC"]);
    }
}

/// A role no candidate carries produces a valid empty list.
#[test]
fn dataset_filtered_variables_empty_result_is_valid() {
    let submitted = schema(&[("ECDTC", DataType::Utf8, true)]);
    let values = operations::get_dataset_filtered_variables(
        &library(),
        "EC",
        Some("Events"),
        &submitted,
        "role",
        "No Such Role",
        &Budget::default(),
    )
    .unwrap();
    assert!(values.values().is_empty());
}

/// A rule using either new Library list without the Library reference
/// reports the shared missing-library input insufficiency.
#[test]
fn variable_list_operations_missing_library_report_missing_reference() {
    let yaml = r#"Core:
  Id: TESTLIBVARS
  Version: "1"
  Status: Draft
Description: missing library
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [EC]}
Outcome:
  Message: not in library list
Operations:
  - id: $all_variables
    operator: variable_names
  - id: $timing_variables
    operator: get_dataset_filtered_variables
    key_name: role
    key_value: Timing
Check:
  any:
    - name: V
      operator: is_not_contained_by
      value: $all_variables
    - name: T
      operator: is_not_contained_by
      value: $timing_variables
"#;
    let submitted = schema(&[("V", DataType::Utf8, true), ("T", DataType::Utf8, true)]);
    let batches = vec![batch(
        submitted,
        vec![
            ("V", utf8(&[Some("ECROUTE")])),
            ("T", utf8(&[Some("ECDTC")])),
        ],
    )];
    let report = evaluate_yaml_with_references(
        yaml,
        "ec.xpt",
        &batches,
        "EC",
        "Events",
        &ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report
            .diagnostic()
            .map(|diagnostic| diagnostic.code.as_ref()),
        Some("missing_library")
    );
}

/// YAML `variable_names` and `get_dataset_filtered_variables` both feed
/// ordinary collection membership leaves in a Record Data rule.
#[test]
fn rule_collection_checks_consume_both_variable_lists() {
    let yaml = r#"Core:
  Id: TESTLIBVARS
  Version: "1"
  Status: Draft
Description: library variable lists
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes:
    Include: [ALL]
  Domains:
    Include: [EC]
Outcome:
  Message: not in library list
  Output Variables: [$all_variables, $timing_variables]
Operations:
  - id: $all_variables
    operator: variable_names
  - id: $timing_variables
    operator: get_dataset_filtered_variables
    key_name: role
    key_value: Timing
Check:
  any:
    - name: V
      operator: is_not_contained_by
      value: $all_variables
    - name: T
      operator: is_not_contained_by
      value: $timing_variables
"#;
    let submitted = schema(&[
        ("V", DataType::Utf8, true),
        ("T", DataType::Utf8, true),
        ("ECDTC", DataType::Utf8, true),
    ]);
    let batches = vec![batch(
        submitted,
        vec![
            (
                "V",
                utf8(&[Some("ECROUTE"), Some("ZZONLY"), Some("ECROUTE")]),
            ),
            ("T", utf8(&[Some("ECDTC"), Some("ECDTC"), Some("STUDYID")])),
            ("ECDTC", utf8(&[Some("x"), Some("x"), Some("x")])),
        ],
    )];
    let references = ReferenceData::new().with_library(library());
    let report = evaluate_yaml_with_references(
        yaml,
        "ec.xpt",
        &batches,
        "EC",
        "Events",
        &references,
        &Budget::default(),
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![1, 2]);
}
